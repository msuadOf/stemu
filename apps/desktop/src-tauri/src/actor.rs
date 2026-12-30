//! 每个会话的权威市场状态由一个 actor 独占（ADR-0005 §5）。
//!
//! 市场节拍和推进由共享 runner 决定；LibOS 等待控制命令或市场唤醒。
//! actor 只交接已冻结的输出，独立投递任务负责 Tauri IPC 编码与发送。
//! Player 与 NPC 共用 ingress，控制命令用邮箱与 oneshot 传递结果。
//! 本地模式的 Player 意图仍路由给 AccountId(0)。

use engine::session::authority::{self, Authority as DesktopPacing, AuthorityPort};
use std::sync::{Arc, RwLock};
#[cfg(test)]
use std::time::Duration;

use engine::session::checkpoint::{ArchiveAuthority, CheckpointKey, ReceiptOutcome};
#[cfg(test)]
use engine::session::protocol::EngineUpdate;
use engine::session::protocol::{
    CivilUpdate, PausePreferences, ProtocolSession, TickBatch, TickFrame,
};
use engine::session::runner::{DrivePort, Permit, WakePlan};
pub use engine::session::runner::{SpeedMetrics, BASE_TICK_MS};
#[cfg(test)]
use engine::{calendar::CivilDate, Intent};
use engine::{AccountId, SaveSlot, SessionError};
use libos::native_async::{self, WaitPlan, Wake};
use libos::native_async::{mpsc, oneshot};
use native_store::{archive_lane::ArchiveLane, ArchiveWriter, NativeDatabase, StoreError};

use crate::HostEventSink;

mod delivery;
mod failure;
mod handles;
mod manager;
mod messages;
mod restore;

use delivery::{AckRoute, Delivery, Packet};
pub use failure::HostFailure;
use manager::load_selected_archive;
pub use manager::{DesktopSessionInitError, SessionManager};
use messages::{require_generation, SessionCommand};
pub use messages::{
    BaselineError, BaselineRequestError, CompanyProposalResponse, CompanyReadHostError,
    CompanyReadResponse, CompanyWriteHostError, CompanyWriteHostFailure, ConfirmationQuery,
    GenerationResponse, HistoryQuery, ReportCorrectionResponse, RestoreResult,
    RightsSubscriptionResponse, SendCommandError,
};

#[cfg(test)]
mod archive_tests;
#[cfg(all(test, feature = "host-parity"))]
mod authority_trace_tests;
#[cfg(test)]
mod correction_recovery_tests;
#[cfg(test)]
mod fatal_tests;
#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
use engine::session::authority::PacingStatus;

/// 一个 session 的对外句柄：命令发送端（克隆廉价）。
/// `SessionManager` 持 `Arc<SessionHandles>`，Tauri command 经 manager 取克隆与 actor 通信。
/// 原始命令发送端不可由外部访问，命令必须通过受控方法提交。
/// ```compile_fail,E0616
/// fn bypass(handles: &stock_market_game_lib::actor::SessionHandles) {
///     let _ = handles.cmd_tx.clone();
/// }
/// ```
#[derive(Clone)]
pub struct SessionHandles {
    shutdown_result: Arc<std::sync::Mutex<Option<Result<(), String>>>>,
    cmd_tx: mpsc::UnboundedSender<SessionCommand>,
    ingress: Arc<RwLock<(u64, engine::SharedSessionIngress)>>,
    ack_route: AckRoute,
}

#[cfg(test)]
#[derive(Default)]
struct StepFailureCapture {
    saved: Option<serde_json::Value>,
    origin: Option<engine::RuntimeMirrorOrigin>,
    business: Option<engine::session::StateHash>,
    frames: Vec<Arc<engine::session::protocol::TickFrame>>,
}

/// actor 独占 `ProtocolSession`；IPC 不在市场执行任务中运行。
struct SessionActor<S: HostEventSink> {
    shutdown_result: Arc<std::sync::Mutex<Option<Result<(), String>>>>,
    #[cfg(feature = "host-parity")]
    contract_catalog_failure: bool,
    ingress: Arc<RwLock<(u64, engine::SharedSessionIngress)>>,
    #[cfg(test)]
    injected_step_failure: Option<(
        usize,
        engine::session::StepFatal,
        Arc<std::sync::Mutex<StepFailureCapture>>,
    )>,
    pacing: DesktopPacing,
    game: ProtocolSession,
    cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
    session_id: Arc<str>,
    /// IPC 独立发送，actor 只向公共观察流交接。
    delivery: Delivery<S>,
    /// 每次成功读档都会更换；前端据此拒绝晚到的旧时间线 IPC。
    timeline_id: Arc<str>,
    generation: u64,
    pause_preferences: PausePreferences,
    archive: Option<(ArchiveWriter, NativeDatabase)>,
    archive_lane: Option<ArchiveLane>,
    archive_order: ArchiveAuthority,
    archive_epoch: u64,
}

#[cfg(test)]
struct ActorHarness {
    sink: crate::MemoryEventSink,
    actor: SessionActor<crate::MemoryEventSink>,
    cmd_tx: mpsc::UnboundedSender<SessionCommand>,
    events_rx: Option<mpsc::UnboundedReceiver<String>>,
    failures_rx: Option<mpsc::UnboundedReceiver<String>>,
}

#[cfg(test)]
impl ActorHarness {
    fn new_protocol_actor(
        game: ProtocolSession,
        fastest: bool,
        pause_preferences: PausePreferences,
        session_id: &str,
        timeline_id: &str,
    ) -> Self {
        let sink = crate::MemoryEventSink::new();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let shutdown_result = Arc::new(std::sync::Mutex::new(None));
        let actor = SessionActor {
            shutdown_result: Arc::clone(&shutdown_result),
            #[cfg(feature = "host-parity")]
            contract_catalog_failure: false,
            ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
            injected_step_failure: None,
            pacing: {
                let mut pacing = DesktopPacing::new(1, game.tick(), native_async::now());
                pacing.set_running(true, game.tick(), native_async::now());
                if fastest {
                    pacing
                        .apply_speed(f64::INFINITY, game.tick(), native_async::now())
                        .unwrap();
                }
                pacing
            },
            game,
            cmd_rx,
            session_id: Arc::from(session_id),
            delivery: Delivery::inline_test(sink.clone(), session_id, timeline_id),
            timeline_id: Arc::from(timeline_id),
            generation: 1,
            pause_preferences,
            archive: None,
            archive_lane: None,
            archive_order: ArchiveAuthority::new(1, 1),
            archive_epoch: 1,
        };
        Self {
            sink,
            actor,
            cmd_tx,
            events_rx: None,
            failures_rx: None,
        }
    }

    fn attach_archive(&mut self, database: &NativeDatabase) {
        let writer = ArchiveWriter::activate(database.clone(), "current").unwrap();
        self.actor.archive_lane = Some(SessionManager::archive_lane(&self.cmd_tx));
        self.actor.archive = Some((writer, database.clone()));
    }

    async fn flush_archive(&mut self) -> Result<(), String> {
        self.actor
            .archive_lane
            .as_ref()
            .ok_or("归档 lane 缺失")?
            .execute(|| Ok(()))
            .await
            .map_err(|error| error.to_string())?;
        while let Ok(command) = self.actor.cmd_rx.try_recv() {
            if !matches!(&command, SessionCommand::ArchiveWriteCompleted { .. }) {
                return Err("归档 barrier 出现非收据命令".into());
            }
            self.actor.handle_command(command).await;
        }
        Ok(())
    }

    fn subscribe_engine_events(&mut self) -> &mut mpsc::UnboundedReceiver<String> {
        if self.events_rx.is_none() {
            self.events_rx = Some(self.subscribe(crate::ENGINE_EVENT_NAME));
        }
        self.events_rx
            .as_mut()
            .expect("engine-event 订阅必须已建立")
    }

    fn subscribe_failures(&mut self) -> &mut mpsc::UnboundedReceiver<String> {
        if self.failures_rx.is_none() {
            self.failures_rx = Some(self.subscribe(crate::ENGINE_FAILURE_NAME));
        }
        self.failures_rx
            .as_mut()
            .expect("engine-failure 订阅必须已建立")
    }

    fn subscribe(&self, event_name: &str) -> mpsc::UnboundedReceiver<String> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.sink.listen(event_name, move |payload| {
            sender.send(payload).unwrap();
        });
        receiver
    }
}

impl<S: HostEventSink> SessionActor<S> {
    fn step_game(&mut self) -> Result<Arc<TickFrame>, engine::session::StepFatal> {
        #[cfg(test)]
        let capture = if let Some((remaining, error, capture)) = &mut self.injected_step_failure {
            if *remaining == 0 {
                let mut observed = capture.lock().unwrap();
                observed.saved =
                    Some(serde_json::to_value(self.game.game().save().unwrap()).unwrap());
                observed.origin = Some(self.game.runtime_mirror_origin());
                observed.business = Some(self.game.business_state_hash().unwrap());
                return Err(error.clone());
            }
            *remaining -= 1;
            Some(Arc::clone(capture))
        } else {
            None
        };
        let result = self.game.step_frame();
        #[cfg(test)]
        if let (Some(capture), Ok(frame)) = (capture, &result) {
            capture.lock().unwrap().frames.push(frame.clone());
        }
        result
    }
    /// 调度和业务推进只服从共享 runner；LibOS 只等待命令或 deadline。
    async fn run(mut self) {
        loop {
            let plan = match self.pacing.cadence.wake_plan() {
                _ if self.archive_backpressured() => WaitPlan::Idle,
                WakePlan::Idle => WaitPlan::Idle,
                WakePlan::At(deadline) => WaitPlan::At(deadline),
                WakePlan::Immediate => WaitPlan::Yield,
            };
            match native_async::wait(&mut self.cmd_rx, plan).await {
                Some(Wake::Command(command)) => {
                    let shutdown = matches!(command, SessionCommand::Shutdown { .. });
                    self.handle_command(command).await;
                    if shutdown {
                        break;
                    }
                }
                Some(Wake::Deadline) => {
                    if let Some(permit) = self.pacing.cadence.begin_turn(native_async::now()) {
                        self.drive_cycle(permit);
                    }
                }
                None => break,
            }
        }
        self.finish_archive_lane().await;
        if let Err(error) = self.delivery.finish().await {
            eprintln!("{error}");
        }
    }

    async fn finish_archive_lane(&mut self) {
        if self.archive_lane.is_some() {
            if let Err(error) = self.shutdown_authority().await {
                self.stop_after_host_failure(HostFailure::archive(&error));
            }
        }
    }

    fn stage_day_end(&mut self, update: &CivilUpdate) -> Result<(), Box<HostFailure>> {
        let Some((writer, _)) = self.archive.as_ref() else {
            self.game.discard_pending_save_candidates();
            return Ok(());
        };
        let lane = self.archive_lane.as_ref();
        self.archive_order
            .stage(&self.game, update, |captured| {
                lane.ok_or_else(|| "会话没有初始化存档任务".to_owned())?
                    .stage(writer.clone(), captured)
                    .map_err(|error| error.to_string())
            })
            .map_err(|error| Box::new(HostFailure::archive(&error)))
    }

    fn finish_archive_write(&mut self, key: CheckpointKey, result: Result<(), String>) {
        if let ReceiptOutcome::Failed { key, message } = self.archive_order.complete(key, result) {
            let mut failure = HostFailure::archive(&message);
            failure.with_archive_key(key);
            self.stop_after_host_failure(failure);
        }
    }

    fn queue_quick_archive_read(
        &self,
    ) -> Result<oneshot::Receiver<Result<Option<SaveSlot>, StoreError>>, StoreError> {
        let (_, database) = self
            .archive
            .as_ref()
            .ok_or_else(|| StoreError::Invalid("桌面存档数据库未初始化".into()))?;
        let lane = self
            .archive_lane
            .as_ref()
            .ok_or_else(|| StoreError::Invalid("桌面归档任务未初始化".into()))?;
        let database = database.clone();
        lane.try_execute(move || load_selected_archive(&database))
    }

    fn drive_cycle(&mut self, permit: Permit) {
        let preferences = self.pause_preferences;
        if let Some(failure) = authority::drive(self, permit, preferences) {
            self.stop_after_host_failure(failure);
        }
    }

    // 测试显式提供受控 permit，不另有一份调度算法。
    #[cfg(test)]
    fn run_cycle(&mut self, limit: usize) {
        self.drive_cycle(Permit::for_explicit_limit(limit));
    }

    #[cfg(test)]
    async fn tick_and_emit(&mut self) {
        self.drive_cycle(Permit::single_step());
    }

    #[cfg(test)]
    async fn run_fastest_batch(&mut self) {
        if let Some(permit) = self.pacing.cadence.begin_turn(native_async::now()) {
            self.drive_cycle(permit);
        }
    }

    fn require_company_write(&self, generation: u64) -> Result<(), CompanyWriteHostError> {
        require_generation(generation, self.generation)
            .and_then(|_| {
                self.pacing
                    .require_control(self.archive_order.blocked_reason())
            })
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })
    }

    fn finish_company_write<T>(
        &mut self,
        result: Result<T, CompanyWriteHostError>,
    ) -> Result<T, CompanyWriteHostError> {
        // generation 拒绝先于领域命令，也不能因当前 Session 已 poison 而改写其结果。
        if matches!(&result, Err(CompanyWriteHostError::Session { .. })) {
            return result;
        }
        let fatal = self
            .game
            .require_healthy()
            .err()
            .or_else(|| match result.as_ref().err() {
                Some(CompanyWriteHostError::Command(error)) => error.step_fatal().cloned(),
                _ => None,
            });
        if let Some(fatal) = fatal {
            if let Err(error) = &result {
                eprintln!(
                    "[session {}] 公司写命令触发引擎致命错误：{error:?}",
                    self.session_id
                );
            }
            self.stop_after_step_failure(fatal.clone());
            return Err(CompanyWriteHostError::Fatal(fatal));
        }
        result
    }

    /// 处理单条命令。
    async fn shutdown_authority(&mut self) -> Result<(), String> {
        let ingress = self.pacing.begin_shutdown(&self.game, native_async::now());
        let drained = if let Some(lane) = self.archive_lane.take() {
            match native_async::timeout(authority::SHUTDOWN_DRAIN_TIMEOUT, lane.finish()).await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => Err("归档关闭超时；仍在途的写入结果未知，不能报告已耐久".into()),
            }
        } else {
            Ok(())
        };
        self.cmd_rx.close();
        while let Ok(command) = self.cmd_rx.try_recv() {
            if let SessionCommand::ArchiveWriteCompleted { key, result } = command {
                self.finish_archive_write(key, result);
            }
        }
        let receipts = self.archive_order.ensure_drained();
        authority::finish_shutdown(ingress, drained, receipts)
    }

    /// 只有归档和实际观察通道都已收尾，才记录可供幂等清理使用的关闭结果。
    async fn shutdown_complete(&mut self) -> Result<(), String> {
        let result = self.shutdown_authority().await;
        if let Err(error) = &result {
            self.stop_after_host_failure(HostFailure::archive(error));
        }
        let result = match (result, self.delivery.finish().await) {
            (Ok(()), delivery) => delivery,
            (Err(archive), Ok(())) => Err(archive),
            (Err(archive), Err(delivery)) => Err(format!("{archive}；{delivery}")),
        };
        match self.shutdown_result.lock() {
            Ok(mut saved) => {
                *saved = Some(result.clone());
            }
            Err(_) => return Err(format!("关闭结果锁已中毒；原关闭结果：{result:?}")),
        }
        result
    }

    #[cfg(test)]
    fn pacing_status(&mut self) -> PacingStatus {
        self.pacing.pacing_status(
            self.game.tick(),
            self.pause_preferences,
            native_async::now(),
        )
    }

    async fn handle_command(&mut self, cmd: SessionCommand) {
        // LibOS 仅在邮箱关闭且排空后结束；关闭前已接收的命令仍须处理。
        match cmd {
            #[cfg(feature = "host-parity")]
            SessionCommand::ContractStep {
                generation,
                id,
                checkpoint,
                reply,
            } => {
                let result = self.contract_step(generation, &id, checkpoint).await;
                let _ = reply.send(result);
            }
            #[cfg(feature = "host-parity")]
            SessionCommand::ContractSnapshot {
                generation,
                id,
                reply,
            } => {
                let result = self.contract_snapshot(generation, &id).await;
                let _ = reply.send(result);
            }
            SessionCommand::SubscribeRightsOffering {
                generation,
                event_id,
                requested_shares,
                reply,
            } => {
                let result = self
                    .require_company_write(generation)
                    .and_then(|_| {
                        self.game
                            .require_healthy()
                            .map_err(CompanyWriteHostError::Fatal)
                    })
                    .and_then(|_| {
                        self.game
                            .subscribe_rights_offering(AccountId(0), &event_id, requested_shares)
                            .map(|receipt| RightsSubscriptionResponse {
                                generation: self.generation.to_string(),
                                receipt,
                            })
                            .map_err(CompanyWriteHostError::Command)
                    });
                let result = self.finish_company_write(result);
                let _ = reply.send(result);
            }
            SessionCommand::ProposePlayerCompanyAction {
                generation,
                proposal,
                reply,
            } => {
                let result = self.require_company_write(generation).and_then(|_| {
                    self.game
                        .propose_player_company_action(AccountId(0), proposal)
                        .map(|receipt| CompanyProposalResponse {
                            generation: self.generation.to_string(),
                            receipt,
                        })
                        .map_err(|error| CompanyWriteHostError::Command(error.into()))
                });
                let result = self.finish_company_write(result);
                let _ = reply.send(result);
            }
            SessionCommand::EnqueueReportCorrection {
                generation,
                request,
                reply,
            } => {
                let result = self.require_company_write(generation).and_then(|_| {
                    let operation_id = request.operation_id.clone();
                    let epoch = self.game.game().report_correction_epoch();
                    self.game
                        .enqueue_report_correction(&epoch, request)
                        .map(|_| ReportCorrectionResponse {
                            generation: self.generation.to_string(),
                            operation_id,
                        })
                        .map_err(|error| CompanyWriteHostError::Command(error.into()))
                });
                let result = self.finish_company_write(result);
                let _ = reply.send(result);
            }
            SessionCommand::CancelReportCorrection {
                generation,
                operation_id,
                reply,
            } => {
                let result = self.require_company_write(generation).and_then(|_| {
                    let epoch = self.game.game().report_correction_epoch();
                    self.game
                        .cancel_report_correction(&epoch, &operation_id)
                        .map(|_| ReportCorrectionResponse {
                            generation: self.generation.to_string(),
                            operation_id,
                        })
                        .map_err(|error| CompanyWriteHostError::Command(error.into()))
                });
                let result = self.finish_company_write(result);
                let _ = reply.send(result);
            }
            SessionCommand::CompanyRead {
                generation,
                query,
                reply,
            } => {
                let result = require_generation(generation, self.generation)
                    .map_err(|error| CompanyReadHostError::Session {
                        message: error.to_string(),
                    })
                    .and_then(|_| {
                        let owner = AccountId(0);
                        self.game
                            .company_read_query(owner, query)
                            .map(|value| CompanyReadResponse {
                                generation: self.generation.to_string(),
                                owner,
                                value,
                            })
                            .map_err(CompanyReadHostError::Query)
                    });
                let _ = reply.send(result);
            }
            SessionCommand::Snapshot { reply } => {
                let _ = reply.send(self.game.snapshot());
            }
            SessionCommand::PlayerWorkingOrders { generation, reply } => {
                let result = GenerationResponse::read(generation, self.generation, || {
                    serde_json::to_value(self.game.player_working_orders()).map_err(|_| {
                        // 1312：玩家在途委托序列化失败。
                        SessionError::InvalidSave(engine::error::ValidationFault::bare(1312))
                    })
                });
                let _ = reply.send(result);
            }
            SessionCommand::HostHistoryQuery {
                generation,
                query,
                reply,
            } => {
                let result = self.read_history(generation, query);
                let _ = reply.send(result);
            }
            SessionCommand::StockHistory {
                generation,
                code,
                reply,
            } => {
                let result = GenerationResponse::read(generation, self.generation, || {
                    self.game.query_stock_history(AccountId(0), &code)
                });
                let _ = reply.send(result);
            }
            SessionCommand::InitialAllocation { generation, reply } => {
                let result = GenerationResponse::read(generation, self.generation, || {
                    self.game.initial_allocation()
                });
                let _ = reply.send(result);
            }
            SessionCommand::MarketMonitor { generation, reply } => {
                let result = GenerationResponse::read(generation, self.generation, || {
                    self.game.market_monitor()
                });
                let _ = reply.send(result);
            }
            SessionCommand::QueryBaseline { generation, reply } => {
                let result = require_generation(generation, self.generation)
                    .map_err(BaselineError::Session)
                    .and_then(|_| {
                        self.baseline_candidate("query_baseline", "desktop.actor.query_baseline")
                    });
                let _ = reply.send(result);
            }
            SessionCommand::ResumeObserver {
                generation,
                lease,
                ordinal,
                reply,
            } => {
                if generation != self.generation {
                    let _ = reply.send(Err("STALE_SESSION_GENERATION".into()));
                } else {
                    self.delivery.resume_after(lease, ordinal, reply);
                }
            }
            SessionCommand::RuntimeSnapshot { reply } => {
                let _ = reply.send(self.game.runtime_snapshot());
            }
            SessionCommand::CivilDate { generation, reply } => {
                let _ = reply.send(GenerationResponse::read(
                    generation,
                    self.generation,
                    || Ok(self.game.civil_date()),
                ));
            }
            SessionCommand::PublicReports {
                generation,
                query,
                reply,
            } => {
                let _ = reply.send(GenerationResponse::read(
                    generation,
                    self.generation,
                    || self.game.query_public_reports(&query),
                ));
            }
            SessionCommand::PublicReportById {
                generation,
                id,
                reply,
            } => {
                let _ = reply.send(GenerationResponse::read(
                    generation,
                    self.generation,
                    || self.game.public_report_by_id(id),
                ));
            }
            SessionCommand::NpcDecisionDiagnostics {
                generation,
                account,
                reply,
            } => {
                let _ = reply.send(GenerationResponse::read(
                    generation,
                    self.generation,
                    || Ok(self.game.npc_decision_diagnostics(account)),
                ));
            }
            SessionCommand::SpeedMetrics { reply } => {
                let metrics = self
                    .pacing
                    .refresh_metrics(self.game.tick(), native_async::now());
                let _ = reply.send(metrics);
            }
            #[cfg(test)]
            SessionCommand::PacingStatus { reply } => {
                let _ = reply.send(self.pacing_status());
            }
            #[cfg(test)]
            SessionCommand::CompleteAndAdvanceCivilDay { generation, reply } => {
                let result = if generation != self.generation {
                    Err(SessionError::InvalidSave(
                        engine::error::ValidationFault::bare(1290),
                    ))
                } else {
                    let pause = self.pause_preferences;
                    let outcome = authority::complete_and_advance_civil_day(self, pause);
                    if let Some(failure) = outcome.failure {
                        self.stop_after_host_failure(failure);
                    }
                    outcome.result
                };
                let _ = reply.send(result);
            }
            SessionCommand::Save {
                generation,
                candidate,
                reply,
            } => {
                let result = require_generation(generation, self.generation).and_then(|_| {
                    if let Some(key) = candidate.as_ref() {
                        self.game.save_candidate(key)
                    } else {
                        self.game.save()
                    }
                });
                let _ = reply.send(result);
            }
            SessionCommand::Restore {
                generation,
                slot,
                reply,
            } => match self.restore(generation, slot).await {
                Ok(restored) => {
                    let _ = reply.send(Ok(restored));
                }
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            },
            #[cfg(feature = "host-parity")]
            SessionCommand::AdvanceCivilDay { generation, reply } => {
                let result = if generation != self.generation {
                    Err(SessionError::InvalidSave(
                        engine::error::ValidationFault::bare(1290),
                    ))
                } else {
                    let pause = self.pause_preferences;
                    let outcome = authority::manual_civil(self, pause);
                    if let Some(failure) = outcome.failure {
                        self.stop_after_host_failure(failure);
                    }
                    outcome.result
                };
                let _ = reply.send(result);
            }
            #[cfg(feature = "host-parity")]
            SessionCommand::Step { generation, reply } => {
                let result = if generation != self.generation {
                    Err(SessionError::InvalidSave(
                        engine::error::ValidationFault::bare(1290),
                    ))
                } else {
                    let outcome = authority::manual_tick(self);
                    if let Some(failure) = outcome.failure {
                        self.stop_after_host_failure(failure);
                    }
                    outcome.result
                };
                let _ = reply.send(result);
            }
            SessionCommand::SetSpeed { speed, reply } => {
                let result = self.apply_speed(speed);
                let _ = reply.send(result);
            }
            SessionCommand::SetRunning { running, reply } => {
                let result = self.pacing.control_running(
                    running,
                    self.game.tick(),
                    native_async::now(),
                    self.archive_order.blocked_reason(),
                );
                let _ = reply.send(result);
            }
            SessionCommand::SetPausePreferences { preferences, reply } => {
                let result = self.pacing.control_pause(preferences).map(|preferences| {
                    self.pause_preferences = preferences;
                });
                let _ = reply.send(result);
            }
            SessionCommand::ArchiveWriteCompleted { key, result } => {
                self.finish_archive_write(key, result);
            }
            SessionCommand::ReadQuickArchive { reply } => match self.queue_quick_archive_read() {
                Ok(result) => {
                    native_async::spawn(async move {
                        let result = result.await.unwrap_or_else(|_| {
                            Err(StoreError::Invalid("归档任务没有返回读档结果".into()))
                        });
                        let _ = reply.send(result);
                    });
                }
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            },
            SessionCommand::Shutdown { reply } => {
                let result = self.shutdown_complete().await;
                let _ = reply.send(result);
            }
        }
    }

    /// 应用新倍速：固定倍率使用精确 Duration；Fastest 切到 CPU 时间片 tight-loop。
    fn apply_speed(&mut self, speed: f64) -> Result<(), SessionError> {
        self.pacing.control_speed(
            speed,
            self.game.tick(),
            native_async::now(),
            self.archive_order.blocked_reason(),
        )
    }

    /// 先验证世代，再按本机账户读取。行情查询有读取记录，过期请求不能触及新局。
    fn read_history(
        &mut self,
        generation: u64,
        query: HistoryQuery,
    ) -> Result<GenerationResponse<serde_json::Value>, String> {
        if generation != self.generation {
            return Err("STALE_SESSION_GENERATION".into());
        }
        self.game.require_healthy().map_err(|e| e.to_string())?;
        let value = query.execute(&mut self.game, AccountId(0))?;
        Ok(GenerationResponse {
            generation: generation.to_string(),
            value,
        })
    }
}

impl<S: HostEventSink> DrivePort for SessionActor<S> {
    type Error = Box<HostFailure>;

    fn session(&self) -> &ProtocolSession {
        &self.game
    }

    fn session_mut(&mut self) -> &mut ProtocolSession {
        &mut self.game
    }

    fn archive_backpressured(&self) -> bool {
        self.archive_order.backpressured()
    }
    fn command_pending(&self) -> bool {
        self.cmd_rx.is_closed() || !self.cmd_rx.is_empty()
    }

    fn step_frame(&mut self) -> Result<Arc<TickFrame>, engine::session::StepFatal> {
        self.step_game()
    }

    fn stage_tick_batch(&mut self, batch: TickBatch) -> Result<(), Self::Error> {
        self.delivery.stage(Packet::Tick(Box::new(batch)));
        Ok(())
    }

    fn stage_civil(
        &mut self,
        update: CivilUpdate,
        _barrier_paused: bool,
    ) -> Result<(), Self::Error> {
        let archive = self.stage_day_end(&update);
        self.delivery.stage(Packet::Civil(Box::new(update)));
        archive
    }

    fn now(&self) -> libos::clock::Instant {
        native_async::now()
    }

    #[cfg(test)]
    fn enforce_budget(&self) -> bool {
        self.injected_step_failure.is_none()
    }
}

impl<S: HostEventSink> AuthorityPort for SessionActor<S> {
    fn authority(&mut self) -> &mut DesktopPacing {
        &mut self.pacing
    }
    fn archive_blocked(&self) -> bool {
        self.archive_order.is_blocked()
    }
}

#[cfg(feature = "host-parity")]
mod authority_contract;

#[cfg(feature = "host-parity")]
pub fn authority_contract_capabilities() -> serde_json::Value {
    authority_contract::capabilities()
}

#[cfg(test)]
mod tests;
