//! 每个会话的权威市场状态由一个 actor 独占（ADR-0005 §5）。
//!
//! 市场节拍和推进由共享 runner 决定；LibOS 等待控制命令或市场唤醒。
//! actor 只交接已冻结的输出，独立投递任务负责原生交付或传输编码。
//! Player 与 NPC 共用 ingress，控制命令用邮箱与 oneshot 传递结果。
//! 本地模式的 Player 意图仍路由给 AccountId(0)。

use engine::session::authority::{self, Authority as DesktopPacing, AuthorityPort};
#[cfg(test)]
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
#[cfg(test)]
use std::time::Duration;

use engine::session::checkpoint::{ArchiveAuthority, CheckpointKey, ReceiptOutcome};
#[cfg(any(test, feature = "host-parity"))]
use engine::session::protocol::EngineUpdate;
use engine::session::protocol::{
    CivilUpdate, PausePreferences, PlayerWorkingOrder, ProtocolSession, TickBatch, TickFrame,
};
#[cfg(test)]
use engine::session::runner::fixed_tick_duration as fixed_tick_interval;
use engine::session::runner::{BatchError, CommittedFrames, DrivePort, Permit, WakePlan};
pub use engine::session::runner::{SpeedMetrics, BASE_TICK_MS};
use engine::{
    calendar::CivilDate,
    company::{PublicReportPage, PublicReportQuery, PublicReportSummary},
    session::{HistoricalStockData, PersonalTradeHistoryPage, PersonalTradeHistoryRequest},
    AccountId, EtfMarketView, Intent, SaveSlot, SessionError, SessionSetup, Snapshot,
    StabilizationFundView,
};
use libos::native_async::{self, WaitPlan, Wake};
use libos::native_async::{mpsc, oneshot, Mutex as AsyncMutex};
use native_store::{
    archive_lane::ArchiveLane, ArchiveSelection, ArchiveWriter, NativeDatabase, StoreError,
};
use serde::Serialize;

use crate::HostEventSink;
pub(crate) mod delivery;
use delivery::{AckRoute, Delivery, Packet, SessionOutput};
mod failure;
pub use failure::HostFailure;
#[cfg(all(test, feature = "host-parity"))]
mod authority_trace_tests;
#[cfg(test)]
mod correction_recovery_tests;
#[cfg(test)]
mod fatal_tests;
#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
const UI_PUBLISH_INTERVAL: Duration = Duration::from_millis(16);

/// 权威节拍器的当前运行态、日界暂停偏好与实时测速快照。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PacingStatus {
    pub running: bool,
    pub pause_preferences: PausePreferences,
    pub speed_metrics: SpeedMetrics,
}

/// 原生客户端同一次读取的公开市场状态。用 tick 和 seq 与已接纳的行情对齐。
#[derive(Debug, PartialEq)]
pub struct MarketStatus {
    pub tick: u64,
    pub seq: u64,
    pub day: u32,
    pub day_start_tick: u64,
    pub pacing: PacingStatus,
    pub etf_market: Option<EtfMarketView>,
    pub stabilization_fund: Option<StabilizationFundView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreResult {
    pub snapshot: Snapshot,
    pub working_orders: Vec<PlayerWorkingOrder>,
    /// 仅本地席位的近期交割，按 receipt_id 降序。传输客户端继续按需查询历史。
    #[serde(skip)]
    pub recent_trades: Vec<engine::session::protocol::NativeTrade>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intraday: Vec<engine::session::protocol::TickFrame>,
    pub publication_ordinal: String,
    pub observer_lease: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_checkpoint: Option<engine::session::protocol::SaveCandidateKey>,
    pub stock_catalog: Vec<engine::session::StockIdentityEntry>,
    pub company_catalog: Vec<engine::session::CompanyCatalogEntry>,
    pub civil_date: CivilDate,
    pub timeline_id: String,
    pub generation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<HostFailure>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmationQuery {
    #[serde(deserialize_with = "required_cursor")]
    before_receipt: Option<String>,
}

fn required_cursor<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    <Option<String> as serde::Deserialize>::deserialize(deserializer)
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum HistoryQuery {
    MarketHistory(engine::session::MarketHistoryRequest),
    CurrentMinuteHistory(engine::session::CurrentMinuteHistoryRequest),
    PersonalTradeHistory(PersonalTradeHistoryRequest),
    PersonalTradeConfirmations(ConfirmationQuery),
}

#[derive(Debug, Clone, Serialize)]
pub struct GenerationResponse<T> {
    pub generation: String,
    pub value: T,
}

#[derive(Debug, Serialize)]
pub struct CompanyReadResponse {
    pub generation: String,
    pub owner: AccountId,
    pub value: engine::session::protocol::CompanyReadResult,
}

#[derive(Debug)]
pub enum CompanyReadHostError {
    Session { message: String },
    Query(engine::session::protocol::CompanyReadError),
}

fn diagnostic_generation_response(
    requested_generation: u64,
    current_generation: u64,
    read: impl FnOnce() -> engine::NpcDecisionDiagnostics,
) -> Result<GenerationResponse<engine::NpcDecisionDiagnostics>, SessionError> {
    if requested_generation != current_generation {
        // 1310：世代过期；ctx[0]=请求世代，ctx[1]=当前世代。
        return Err(SessionError::InvalidSave(
            engine::error::ValidationFault::new(
                1310,
                vec![requested_generation, current_generation],
            ),
        ));
    }
    Ok(GenerationResponse {
        generation: requested_generation.to_string(),
        value: read(),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum CompanyWriteHostError {
    #[error("公司写命令宿主失败：{message}")]
    Session { message: String },
    #[error("{0}")]
    Command(#[from] engine::session::protocol::CompanyWriteError),
    #[error("公司写命令已触发引擎致命错误：{0}")]
    Fatal(#[source] engine::session::StepFatal),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum CompanyWriteHostFailure {
    Command(engine::session::protocol::CompanyWriteFailure),
    Fatal(HostFailure),
    Session { message: String },
}

impl CompanyWriteHostError {
    pub fn public_failure(&self) -> CompanyWriteHostFailure {
        match self {
            Self::Session { message } => CompanyWriteHostFailure::Session {
                message: message.clone(),
            },
            Self::Command(error) => CompanyWriteHostFailure::Command(error.public_failure()),
            Self::Fatal(fatal) => CompanyWriteHostFailure::Fatal(HostFailure::step(fatal.clone())),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RightsSubscriptionResponse {
    pub generation: String,
    pub receipt: engine::session::RightsSubscriptionReceipt,
}

#[derive(Debug, Serialize)]
pub struct CompanyProposalResponse {
    pub generation: String,
    pub receipt: engine::session::PlayerCompanyCommandReceipt,
}

#[derive(Debug, Serialize)]
pub struct ReportCorrectionResponse {
    pub generation: String,
    pub operation_id: String,
}

/// 发给 actor 的命令；控制回执表示 actor 已应用，不只是进入 mpsc。
///
/// `reply` 用 `Result` 而非裸值：engine 失败（`SessionError`）显式上抛，绝不静默吞（铁律二）。
#[derive(Debug)]
pub enum SessionCommand {
    #[cfg(feature = "host-parity")]
    ContractStep {
        generation: u64,
        id: String,
        checkpoint: Option<serde_json::Value>,
        reply: oneshot::Sender<Result<serde_json::Value, String>>,
    },
    #[cfg(feature = "host-parity")]
    ContractSnapshot {
        generation: u64,
        id: String,
        reply: oneshot::Sender<Result<serde_json::Value, String>>,
    },
    SubscribeRightsOffering {
        generation: u64,
        event_id: String,
        requested_shares: u64,
        reply: oneshot::Sender<Result<RightsSubscriptionResponse, CompanyWriteHostError>>,
    },
    ProposePlayerCompanyAction {
        generation: u64,
        proposal: engine::session::PlayerCompanyProposal,
        reply: oneshot::Sender<Result<CompanyProposalResponse, CompanyWriteHostError>>,
    },
    EnqueueReportCorrection {
        generation: u64,
        request: engine::session::CompanyReportCorrection,
        reply: oneshot::Sender<Result<ReportCorrectionResponse, CompanyWriteHostError>>,
    },
    CancelReportCorrection {
        generation: u64,
        operation_id: String,
        reply: oneshot::Sender<Result<ReportCorrectionResponse, CompanyWriteHostError>>,
    },
    CompanyRead {
        generation: u64,
        query: engine::session::protocol::CompanyReadQuery,
        reply: oneshot::Sender<Result<CompanyReadResponse, CompanyReadHostError>>,
    },
    /// 入队玩家意图（当前固定玩家 0）。Ok=已入队，Err=engine 拒绝。
    Enqueue {
        player_id: AccountId,
        intent: Intent,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    /// 取完整快照。
    Snapshot { reply: oneshot::Sender<Snapshot> },
    PlayerWorkingOrders {
        generation: u64,
        reply: oneshot::Sender<Result<GenerationResponse<serde_json::Value>, SessionError>>,
    },
    HostHistoryQuery {
        generation: u64,
        query: HistoryQuery,
        reply: oneshot::Sender<Result<GenerationResponse<serde_json::Value>, String>>,
    },
    PersonalTradeHistory {
        generation: u64,
        request: PersonalTradeHistoryRequest,
        reply: oneshot::Sender<Result<GenerationResponse<PersonalTradeHistoryPage>, String>>,
    },
    StockHistory {
        generation: u64,
        code: engine::StockId,
        reply: oneshot::Sender<Result<GenerationResponse<HistoricalStockData>, SessionError>>,
    },
    InitialAllocation {
        generation: u64,
        reply: oneshot::Sender<
            Result<GenerationResponse<engine::session::InitialAllocation>, SessionError>,
        >,
    },
    MarketMonitor {
        generation: u64,
        reply: oneshot::Sender<
            Result<GenerationResponse<engine::session::MarketMonitorSnapshot>, SessionError>,
        >,
    },
    QueryBaseline {
        generation: u64,
        reply: oneshot::Sender<Result<RestoreResult, BaselineError>>,
    },
    ResumeObserver {
        generation: u64,
        timeline_id: Option<Arc<str>>,
        lease: u64,
        ordinal: u64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// 取不含 360 日历史的轻量运行快照，供高倍率跨日同步。
    RuntimeSnapshot { reply: oneshot::Sender<Snapshot> },
    MarketStatus {
        generation: u64,
        reply: oneshot::Sender<Result<MarketStatus, SendCommandError>>,
    },
    CivilDate {
        generation: u64,
        reply: oneshot::Sender<Result<GenerationResponse<CivilDate>, SessionError>>,
    },
    PublicReports {
        generation: u64,
        query: PublicReportQuery,
        reply: oneshot::Sender<Result<GenerationResponse<PublicReportPage>, SessionError>>,
    },
    PublicReportById {
        generation: u64,
        id: String,
        reply: oneshot::Sender<Result<GenerationResponse<PublicReportSummary>, SessionError>>,
    },
    NpcDecisionDiagnostics {
        generation: u64,
        account: AccountId,
        reply: oneshot::Sender<
            Result<GenerationResponse<engine::NpcDecisionDiagnostics>, SessionError>,
        >,
    },
    /// 读取设定速度与最近完成的实际 tick/现实秒采样。
    SpeedMetrics {
        reply: oneshot::Sender<SpeedMetrics>,
    },
    /// 读取权威节拍器的运行态、日界暂停偏好与实时测速采样。
    PacingStatus {
        reply: oneshot::Sender<PacingStatus>,
    },
    /// 原子暂停、跑完当前自然日剩余时段并提交日界推进至下一自然日。
    CompleteAndAdvanceCivilDay {
        generation: u64,
        reply: oneshot::Sender<Result<CivilUpdate, SessionError>>,
    },
    /// 动态挂牌一只新股（IPO）：若当前处于盘中则先完成当日并推进至次日开盘前空盘边界，
    /// 原子更新会话与观察流 `timeline_id` 后返回最新 `RestoreResult` 围栏基线。
    ListStock {
        generation: u64,
        spec: engine::session::StockSpec,
        initial_holders: Vec<(engine::AccountId, u64)>,
        reply: oneshot::Sender<Result<RestoreResult, BaselineError>>,
    },
    /// 生成可持久化存档。actor 独占会话，因此读取与 step 严格串行。
    Save {
        generation: u64,
        candidate: Option<engine::session::protocol::SaveCandidateKey>,
        reply: oneshot::Sender<Result<SaveSlot, SessionError>>,
    },
    /// 原子恢复存档：只有完整校验和重建成功后才替换当前会话。
    Restore {
        generation: u64,
        slot: Box<SaveSlot>,
        reply: oneshot::Sender<Result<RestoreResult, BaselineError>>,
    },
    #[cfg(feature = "host-parity")]
    AdvanceCivilDay {
        generation: u64,
        reply: oneshot::Sender<Result<CivilUpdate, SessionError>>,
    },
    StepOnce {
        generation: u64,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    #[cfg(feature = "host-parity")]
    Step {
        generation: u64,
        reply: oneshot::Sender<Result<EngineUpdate, SessionError>>,
    },
    /// 改变步进倍速（仅调整 interval，不触发立即 step）。
    SetSpeed {
        speed: f64,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    /// 暂停或恢复步进，保留会话状态与事件订阅。
    SetRunning {
        running: bool,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    SetPausePreferences {
        preferences: PausePreferences,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    ArchiveWriteCompleted {
        key: CheckpointKey,
        result: Result<(), String>,
    },
    ReadQuickArchive {
        reply: oneshot::Sender<Result<Option<SaveSlot>, StoreError>>,
    },
    /// 永久结束 actor；用于页面卸载/应用退出释放资源。
    Shutdown {
        reply: oneshot::Sender<Result<(), String>>,
    },
}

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

impl SessionHandles {
    #[cfg(feature = "host-parity")]
    pub async fn authority_contract_step(
        &self,
        generation: u64,
        id: String,
        checkpoint: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ContractStep {
                generation,
                id,
                checkpoint,
                reply,
            })
            .map_err(|e| e.to_string())?;
        result.await.map_err(|e| e.to_string())?
    }
    #[cfg(feature = "host-parity")]
    pub async fn authority_contract_snapshot(
        &self,
        generation: u64,
        id: String,
    ) -> Result<serde_json::Value, String> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ContractSnapshot {
                generation,
                id,
                reply,
            })
            .map_err(|e| e.to_string())?;
        result.await.map_err(|e| e.to_string())?
    }
    pub async fn subscribe_rights_offering(
        &self,
        generation: u64,
        event_id: String,
        requested_shares: u64,
    ) -> Result<RightsSubscriptionResponse, CompanyWriteHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::SubscribeRightsOffering {
                generation,
                event_id,
                requested_shares,
                reply,
            })
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?
    }

    pub async fn propose_player_company_action(
        &self,
        generation: u64,
        proposal: engine::session::PlayerCompanyProposal,
    ) -> Result<CompanyProposalResponse, CompanyWriteHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ProposePlayerCompanyAction {
                generation,
                proposal,
                reply,
            })
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?
    }

    pub async fn enqueue_report_correction(
        &self,
        generation: u64,
        request: engine::session::CompanyReportCorrection,
    ) -> Result<ReportCorrectionResponse, CompanyWriteHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::EnqueueReportCorrection {
                generation,
                request,
                reply,
            })
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?
    }

    pub async fn cancel_report_correction(
        &self,
        generation: u64,
        operation_id: String,
    ) -> Result<ReportCorrectionResponse, CompanyWriteHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::CancelReportCorrection {
                generation,
                operation_id,
                reply,
            })
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?
    }

    pub async fn company_read_query(
        &self,
        generation: u64,
        query: engine::session::protocol::CompanyReadQuery,
    ) -> Result<CompanyReadResponse, CompanyReadHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::CompanyRead {
                generation,
                query,
                reply,
            })
            .map_err(|error| CompanyReadHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyReadHostError::Session {
                message: error.to_string(),
            })?
    }
    /// 便捷：入队玩家意图（固定 `AccountId(0)`），立即登记到共享 ingress。
    pub async fn enqueue(&self, generation: u64, intent: Intent) -> Result<(), SendCommandError> {
        self.enqueue_as(generation, AccountId(0), intent).await
    }

    /// 入队指定玩家意图（联机多账户预留，当前由 player 0 调用）。
    pub async fn enqueue_as(
        &self,
        generation: u64,
        player_id: AccountId,
        intent: Intent,
    ) -> Result<(), SendCommandError> {
        if self.cmd_tx.is_closed() {
            return Err(SendCommandError::ActorGone);
        }
        let ingress = self.ingress.read().map_err(|error| {
            SendCommandError::Rejected(format!("session ingress lifecycle lock poisoned: {error}"))
        })?;
        if generation != ingress.0 {
            return Err(SendCommandError::Rejected(format!(
                "stale session generation {generation}; current generation is {}",
                ingress.0
            )));
        }
        ingress
            .1
            .enqueue_player_intent(player_id, intent)
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    /// 取完整快照。actor 关闭 → `ActorGone`（绝不静默返回空快照）。
    pub async fn snapshot(&self) -> Result<Snapshot, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::Snapshot { reply: tx })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await.map_err(|_| SendCommandError::ActorGone)
    }

    pub async fn player_working_orders(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<serde_json::Value>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::PlayerWorkingOrders {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn host_history_query(
        &self,
        generation: u64,
        query: HistoryQuery,
    ) -> Result<GenerationResponse<serde_json::Value>, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::HostHistoryQuery {
                generation,
                query,
                reply: tx,
            })
            .map_err(|_| "actor 已关闭".to_owned())?;
        rx.await.map_err(|_| "actor 已关闭".to_owned())?
    }

    /// 读取本机玩家的交割单，直接移交查询页。翻页时沿用首批的 as_of_receipt。
    pub async fn query_personal_trade_history(
        &self,
        generation: u64,
        request: PersonalTradeHistoryRequest,
    ) -> Result<GenerationResponse<PersonalTradeHistoryPage>, SendCommandError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::PersonalTradeHistory {
                generation,
                request,
                reply,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        received
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(SendCommandError::Rejected)
    }

    pub async fn query_stock_history(
        &self,
        generation: u64,
        code: engine::StockId,
    ) -> Result<GenerationResponse<HistoricalStockData>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::StockHistory {
                generation,
                code,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn initial_allocation(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<engine::session::InitialAllocation>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::InitialAllocation {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn market_monitor(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<engine::session::MarketMonitorSnapshot>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::MarketMonitor {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn query_baseline(
        &self,
        generation: u64,
    ) -> Result<RestoreResult, BaselineRequestError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::QueryBaseline {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(BaselineRequestError::Baseline)
    }

    pub async fn acknowledge_observer(
        &self,
        generation: u64,
        lease: u64,
        ordinal: u64,
    ) -> Result<(), String> {
        self.ack_route.acknowledge(generation, lease, ordinal).await
    }

    pub async fn set_observer_held(
        &self,
        generation: u64,
        lease: u64,
        held: bool,
    ) -> Result<(), String> {
        self.ack_route.set_held(generation, lease, held).await
    }

    pub async fn resume_observer(
        &self,
        generation: u64,
        lease: u64,
        ordinal: u64,
    ) -> Result<(), String> {
        self.resume_on_timeline(generation, None, lease, ordinal)
            .await
    }

    pub(crate) async fn resume_on_timeline(
        &self,
        generation: u64,
        timeline_id: Option<Arc<str>>,
        lease: u64,
        ordinal: u64,
    ) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ResumeObserver {
                generation,
                timeline_id,
                lease,
                ordinal,
                reply: tx,
            })
            .map_err(|_| "OBSERVER_CLOSED: 市场会话已关闭".to_owned())?;
        rx.await
            .map_err(|_| "OBSERVER_CLOSED: 观察流已关闭".to_owned())?
    }

    /// 取轻量运行快照，避免跨日反复复制全部历史 K 线。
    pub async fn runtime_snapshot(&self) -> Result<Snapshot, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::RuntimeSnapshot { reply: tx })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await.map_err(|_| SendCommandError::ActorGone)
    }

    /// 在同一个 actor 命令内读取时钟、节拍及基金状态，不推进市场或确认观察事件。
    pub async fn market_status(&self, generation: u64) -> Result<MarketStatus, SendCommandError> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::MarketStatus { generation, reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        result.await.map_err(|_| SendCommandError::ActorGone)?
    }

    pub async fn civil_date(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<CivilDate>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::CivilDate {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn public_reports(
        &self,
        generation: u64,
        query: PublicReportQuery,
    ) -> Result<GenerationResponse<PublicReportPage>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::PublicReports {
                generation,
                query,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn public_report_by_id(
        &self,
        generation: u64,
        id: String,
    ) -> Result<GenerationResponse<PublicReportSummary>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::PublicReportById {
                generation,
                id,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn npc_decision_diagnostics(
        &self,
        generation: u64,
        account: AccountId,
    ) -> Result<GenerationResponse<engine::NpcDecisionDiagnostics>, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::NpcDecisionDiagnostics {
                generation,
                account,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn speed_metrics(&self) -> Result<SpeedMetrics, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::SpeedMetrics { reply: tx })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await.map_err(|_| SendCommandError::ActorGone)
    }

    /// 读取权威节拍器的当前运行态、日界暂停偏好与实时测速采样。
    pub async fn pacing_status(&self) -> Result<PacingStatus, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::PacingStatus { reply: tx })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await.map_err(|_| SendCommandError::ActorGone)
    }

    /// 原子暂停、跑完当前自然日剩余时段并提交日界推进至下一自然日。
    pub async fn complete_and_advance_civil_day(
        &self,
        generation: u64,
    ) -> Result<CivilUpdate, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::CompleteAndAdvanceCivilDay {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    /// 动态挂牌新股（IPO）并拉取带新 `stock_catalog` 与围栏游标的 `RestoreResult` 基线。
    pub async fn list_stock(
        &self,
        generation: u64,
        spec: engine::session::StockSpec,
        initial_holders: Vec<(engine::AccountId, u64)>,
    ) -> Result<RestoreResult, BaselineRequestError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ListStock {
                generation,
                spec,
                initial_holders,
                reply: tx,
            })
            .map_err(|_| BaselineRequestError::Command(SendCommandError::ActorGone))?;
        rx.await
            .map_err(|_| BaselineRequestError::Command(SendCommandError::ActorGone))?
            .map_err(BaselineRequestError::Baseline)
    }

    /// Captures only the latest completed day when no key is supplied, or the exact
    /// completed-day candidate named by a CivilUpdate key; it never synthesizes a save.
    pub async fn save(
        &self,
        generation: u64,
        candidate: Option<engine::session::protocol::SaveCandidateKey>,
    ) -> Result<SaveSlot, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::Save {
                generation,
                candidate,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(failure::save_error_message(error)))
    }

    pub async fn read_quick_archive(&self) -> Result<Option<SaveSlot>, SendCommandError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ReadQuickArchive { reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        received
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn restore(
        &self,
        generation: u64,
        slot: SaveSlot,
    ) -> Result<RestoreResult, BaselineRequestError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::Restore {
                generation,
                slot: Box::new(slot),
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(BaselineRequestError::Baseline)
    }

    #[cfg(feature = "host-parity")]
    pub async fn advance_civil_day(
        &self,
        generation: u64,
    ) -> Result<CivilUpdate, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::AdvanceCivilDay {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    /// 暂停时提交一拍。命令回执只表示操作结果，市场事实由观察流按序交付。
    pub async fn step_once(&self, generation: u64) -> Result<(), SendCommandError> {
        let (reply, result) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::StepOnce { generation, reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        result
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    #[cfg(feature = "host-parity")]
    pub async fn step(&self, generation: u64) -> Result<EngineUpdate, SendCommandError> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::Step {
                generation,
                reply: tx,
            })
            .map_err(|_| SendCommandError::ActorGone)?;
        rx.await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    /// 改变倍速并等待 actor 应用；actor 已关闭则 `ActorGone`。
    pub async fn set_speed(&self, speed: f64) -> Result<(), SendCommandError> {
        let (reply, applied) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::SetSpeed { speed, reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        applied
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn set_running(&self, running: bool) -> Result<(), SendCommandError> {
        let (reply, applied) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::SetRunning { running, reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        applied
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    pub async fn shutdown(&self) -> Result<(), SendCommandError> {
        let confirmed = || {
            self.shutdown_result
                .lock()
                .map(|result| result.clone())
                .map_err(|_| SendCommandError::Rejected("关闭结果锁已中毒".into()))
        };
        if let Some(result) = confirmed()? {
            return result.map_err(SendCommandError::Rejected);
        }
        let (reply, applied) = oneshot::channel();
        if self
            .cmd_tx
            .send(SessionCommand::Shutdown { reply })
            .is_err()
        {
            return confirmed()?
                .ok_or(SendCommandError::ActorGone)?
                .map_err(SendCommandError::Rejected);
        }
        applied
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(SendCommandError::Rejected)
    }

    pub async fn set_pause_preferences(
        &self,
        preferences: PausePreferences,
    ) -> Result<(), SendCommandError> {
        let (reply, applied) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::SetPausePreferences { preferences, reply })
            .map_err(|_| SendCommandError::ActorGone)?;
        applied
            .await
            .map_err(|_| SendCommandError::ActorGone)?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }
}

/// 命令投递失败（actor 已退出 / engine 拒绝意图）。显式可见，不静默吞。
#[derive(Debug, thiserror::Error)]
pub enum BaselineError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("无法切换桌面存档时间线：{0}")]
    Archive(#[from] StoreError),
    #[error("公开公司身份目录构造失败")]
    Catalog(#[from] engine::session::CompanyCatalogViewError),
    #[error("新时间线已提交，但基线交付失败")]
    Committed {
        failure: Box<HostFailure>,
        replacement: engine::session::replacement::CommitReceipt,
        timeline_id: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum BaselineRequestError {
    #[error(transparent)]
    Command(#[from] SendCommandError),
    #[error(transparent)]
    Baseline(#[from] BaselineError),
}

#[derive(Debug, thiserror::Error)]
pub enum SendCommandError {
    /// actor task 已退出（session 被 drop 或 panic）。
    #[error("会话不存在或已退出（命令通道关闭）")]
    ActorGone,
    /// engine 拒绝意图（如未知玩家；单玩家正常路径不应触发，但显式上抛）。
    #[error("引擎拒绝指令：{0}")]
    Rejected(String),
}

/// Session 注册表：`DashMap<session_id, Arc<SessionHandles>>` 不便引入（桌面端无 dashmap 依赖），
/// 这里用 `tokio::sync::Mutex<HashMap>` 替代——写少（仅 create），读多但无热路径竞争，足够。
#[derive(Clone)]
pub struct SessionManager {
    sessions: Arc<AsyncMutex<std::collections::HashMap<String, Arc<SessionHandles>>>>,
    archive_database: Arc<std::sync::OnceLock<NativeDatabase>>,
    base_ms: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopSessionInitError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("无法启动桌面存档：{0}")]
    Archive(#[from] StoreError),
}

fn load_selected_archive(database: &NativeDatabase) -> Result<Option<SaveSlot>, StoreError> {
    match database.selection()? {
        ArchiveSelection::Selected(slot) => database
            .load(&slot)?
            .map(Some)
            .ok_or_else(|| StoreError::Invalid(format!("桌面当前存档槽 {slot} 不存在"))),
        ArchiveSelection::Uninitialized | ArchiveSelection::Cleared => Ok(None),
    }
}

impl SessionManager {
    /// 默认基准（`BASE_TICK_MS`）。
    pub fn default_base() -> Self {
        Self {
            sessions: Arc::new(AsyncMutex::new(std::collections::HashMap::new())),
            archive_database: Arc::new(std::sync::OnceLock::new()),
            base_ms: BASE_TICK_MS,
        }
    }

    pub fn initialize_archive(&self, database: NativeDatabase) -> Result<(), StoreError> {
        self.archive_database
            .set(database)
            .map_err(|_| StoreError::Invalid("桌面存档数据库重复初始化".into()))
    }

    async fn with_startup_archive<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&NativeDatabase) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let database = self
            .archive_database
            .get()
            .cloned()
            .ok_or_else(|| StoreError::Invalid("桌面存档数据库未初始化".into()))?;
        native_async::spawn_blocking(move || operation(&database))
            .await
            .map_err(|error| StoreError::Invalid(format!("启动存档任务异常退出：{error}")))?
    }

    pub async fn read_startup_archive(&self) -> Result<Option<SaveSlot>, StoreError> {
        self.with_startup_archive(load_selected_archive).await
    }

    pub async fn has_startup_archive(&self) -> Result<bool, StoreError> {
        self.with_startup_archive(|database| {
            Ok(matches!(
                database.selection()?,
                ArchiveSelection::Selected(_)
            ))
        })
        .await
    }

    pub async fn delete_startup_archive(&self) -> Result<(), StoreError> {
        self.with_startup_archive(|database| {
            if let ArchiveSelection::Selected(slot) = database.selection()? {
                database.delete(&slot)?;
            }
            Ok(())
        })
        .await
    }

    /// 创建新 session：构造 `GameSession` → 建 mpsc → spawn actor task → 注册。
    ///
    /// 失败显式返回 `SessionError`（构造非法参数），绝不静默吞（铁律二）。
    /// `sink` 传入供 actor 投递观察流事件给宿主。
    pub async fn new_session<S: HostEventSink>(
        &self,
        setup: SessionSetup,
        seed: u64,
        sink: S,
    ) -> Result<String, DesktopSessionInitError> {
        self.start_session(ProtocolSession::new(setup, seed)?, sink)
            .await
    }

    /// 新建与独立开档共用同一个宿主启动流程，市场校验先于归档写入租约切换。
    pub(crate) async fn start_session<S: SessionOutput>(
        &self,
        game: ProtocolSession,
        sink: S,
    ) -> Result<String, DesktopSessionInitError> {
        let archive = if let Some(database) = self.archive_database.get().cloned() {
            // writer 租约的互斥可能被上个会话的事务持有，不阻塞 Tokio executor。
            let writer_db = database.clone();
            let writer =
                native_async::spawn_blocking(move || ArchiveWriter::activate(writer_db, "current"))
                    .await
                    .map_err(|error| {
                        StoreError::Invalid(format!("桌面存档租约任务异常退出：{error}"))
                    })??;
            Some((writer, database))
        } else {
            None
        };
        let session_id = uuid::Uuid::new_v4().to_string();

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let shutdown_result = Arc::new(std::sync::Mutex::new(None));
        let ingress = Arc::new(RwLock::new((1, game.shared_ingress())));
        let ack_route = AckRoute::default();
        let archive_lane = archive.as_ref().map(|_| {
            let completion = cmd_tx.downgrade();
            ArchiveLane::spawn(move |key, result| {
                if let Err(error) = &result {
                    eprintln!(
                        "桌面异步日终归档失败 gen={} seq={}: {error}",
                        key.generation, key.seq
                    );
                }
                if let Some(completion) = completion.upgrade() {
                    let _ = completion.send(SessionCommand::ArchiveWriteCompleted { key, result });
                }
            })
        });
        let handles = Arc::new(SessionHandles {
            shutdown_result: Arc::clone(&shutdown_result),
            cmd_tx,
            ingress: Arc::clone(&ingress),
            ack_route: ack_route.clone(),
        });

        // 异步锁：Tauri command 在 Tokio runtime 内调用，禁止 blocking_lock 导致 panic。
        self.sessions
            .lock()
            .await
            .insert(session_id.clone(), handles.clone());

        let session_id_shared: Arc<str> = Arc::from(session_id.as_str());
        let actor = SessionActor {
            shutdown_result: Arc::clone(&shutdown_result),
            #[cfg(feature = "host-parity")]
            contract_catalog_failure: false,
            ingress,
            #[cfg(test)]
            injected_step_failure: None,
            pacing: DesktopPacing::new(self.base_ms, game.tick(), native_async::now()),
            game,
            cmd_rx,
            session_id: Arc::clone(&session_id_shared),
            delivery: Delivery::start(sink, session_id.clone(), session_id.clone(), ack_route),
            timeline_id: session_id_shared,
            generation: 1,
            pause_preferences: PausePreferences::default(),
            archive,
            archive_lane,
            archive_order: ArchiveAuthority::new(1, 1),
            archive_epoch: 1,
        };
        native_async::spawn(actor.run());
        Ok(session_id)
    }

    /// 查询 session 句柄（克隆 `Arc<SessionHandles>`）。未知返回 `None`（不静默）。
    pub async fn lookup(&self, session_id: &str) -> Option<Arc<SessionHandles>> {
        self.sessions.lock().await.get(session_id).map(Arc::clone)
    }

    /// 从注册表移除会话并返回最后一个管理句柄，供 shutdown 命令结束 actor。
    pub async fn remove(&self, session_id: &str) -> Option<Arc<SessionHandles>> {
        self.sessions.lock().await.remove(session_id)
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::default_base()
    }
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
struct SessionActor<S: SessionOutput> {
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

impl<S: SessionOutput> SessionActor<S> {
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

    fn pacing_status(&mut self) -> PacingStatus {
        let speed_metrics = self
            .pacing
            .refresh_metrics(self.game.tick(), native_async::now());
        PacingStatus {
            running: self.pacing.is_running(),
            pause_preferences: self.pause_preferences,
            speed_metrics,
        }
    }

    fn market_status(&mut self, generation: u64) -> Result<MarketStatus, SendCommandError> {
        if generation != self.generation {
            return Err(SendCommandError::Rejected(
                "STALE_SESSION_GENERATION".into(),
            ));
        }
        let (etf_market, stabilization_fund) = self.game.build_etf_and_stabilization_views();
        Ok(MarketStatus {
            tick: self.game.tick(),
            seq: self.game.seq(),
            day: self.game.day(),
            day_start_tick: self.game.day_start_tick(),
            pacing: self.pacing_status(),
            etf_market,
            stabilization_fund,
        })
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
                    .generation_response(
                        generation,
                        self.pacing
                            .require_control(self.archive_order.blocked_reason()),
                    )
                    .map_err(|error| CompanyWriteHostError::Session {
                        message: error.to_string(),
                    })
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
                let result = self
                    .generation_response(
                        generation,
                        self.pacing
                            .require_control(self.archive_order.blocked_reason()),
                    )
                    .map_err(|error| CompanyWriteHostError::Session {
                        message: error.to_string(),
                    })
                    .and_then(|_| {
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
                let result = self
                    .generation_response(
                        generation,
                        self.pacing
                            .require_control(self.archive_order.blocked_reason()),
                    )
                    .map_err(|error| CompanyWriteHostError::Session {
                        message: error.to_string(),
                    })
                    .and_then(|_| {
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
                let result = self
                    .generation_response(
                        generation,
                        self.pacing
                            .require_control(self.archive_order.blocked_reason()),
                    )
                    .map_err(|error| CompanyWriteHostError::Session {
                        message: error.to_string(),
                    })
                    .and_then(|_| {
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
                let result = self
                    .generation_response(generation, Ok(()))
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
            SessionCommand::Enqueue {
                player_id,
                intent,
                reply,
            } => {
                let res = self
                    .pacing
                    .require_control(self.archive_order.blocked_reason())
                    .and_then(|_| self.game.enqueue_player_intent(player_id, intent));
                // reply 失败仅说明调用方已放弃等待——不属错误。
                let _ = reply.send(res);
            }
            SessionCommand::Snapshot { reply } => {
                let snap = self.game.snapshot();
                let _ = reply.send(snap);
            }
            SessionCommand::PlayerWorkingOrders { generation, reply } => {
                let orders =
                    serde_json::to_value(self.game.player_working_orders()).map_err(|_| {
                        // 1312：玩家在途委托序列化失败（边界日志承载细节）。
                        SessionError::InvalidSave(engine::error::ValidationFault::bare(1312))
                    });
                let result = self.generation_response(generation, orders);
                let _ = reply.send(result);
            }
            SessionCommand::HostHistoryQuery {
                generation,
                query,
                reply,
            } => {
                let result = self.read_history(generation, |game, owner| {
                    match query {
                        HistoryQuery::MarketHistory(query) => serde_json::to_value(
                            game.query_market_history_for(owner, &query)
                                .map_err(|e| e.to_string())?,
                        ),
                        HistoryQuery::CurrentMinuteHistory(query) => serde_json::to_value(
                            game.query_current_minute_history_for(owner, &query)
                                .map_err(|e| e.to_string())?,
                        ),
                        HistoryQuery::PersonalTradeHistory(query) => serde_json::to_value(
                            game.query_personal_trade_history(owner, query)
                                .map_err(|e| e.to_string())?,
                        ),
                        HistoryQuery::PersonalTradeConfirmations(query) => {
                            let cursor = query.before_receipt;
                            let cursor = cursor
                                .map(|s| {
                                    if s.is_empty()
                                        || (s.len() > 1 && s.starts_with('0'))
                                        || !s.bytes().all(|b| b.is_ascii_digit())
                                    {
                                        return Err("交割单游标无效".to_owned());
                                    }
                                    s.parse::<u64>().map_err(|e| e.to_string())
                                })
                                .transpose()?;
                            serde_json::to_value(
                                game.personal_trade_confirmations_page(owner, cursor),
                            )
                        }
                    }
                    .map_err(|e| e.to_string())
                });
                let _ = reply.send(result);
            }
            SessionCommand::PersonalTradeHistory {
                generation,
                request,
                reply,
            } => {
                let result = self.read_history(generation, |game, owner| {
                    game.query_personal_trade_history(owner, request)
                        .map_err(|error| error.to_string())
                });
                let _ = reply.send(result);
            }
            SessionCommand::StockHistory {
                generation,
                code,
                reply,
            } => {
                let result = if generation != self.generation {
                    self.generation_response(
                        generation,
                        Err(SessionError::InvalidSave(
                            engine::error::ValidationFault::new(
                                1310,
                                vec![generation, self.generation],
                            ),
                        )),
                    )
                } else {
                    let queried = self.game.query_stock_history(AccountId(0), &code);
                    self.generation_response(generation, queried)
                };
                let _ = reply.send(result);
            }
            SessionCommand::InitialAllocation { generation, reply } => {
                let result = self.generation_response(generation, self.game.initial_allocation());
                let _ = reply.send(result);
            }
            SessionCommand::MarketMonitor { generation, reply } => {
                let result = self.generation_response(generation, self.game.market_monitor());
                let _ = reply.send(result);
            }
            SessionCommand::QueryBaseline { generation, reply } => {
                let result = self
                    .generation_response(generation, Ok(()))
                    .map_err(BaselineError::Session)
                    .and_then(|_| {
                        self.baseline_candidate("query_baseline", "desktop.actor.query_baseline")
                    });
                let _ = reply.send(result);
            }
            SessionCommand::ResumeObserver {
                generation,
                timeline_id,
                lease,
                ordinal,
                reply,
            } => {
                if generation != self.generation {
                    let _ = reply.send(Err("STALE_SESSION_GENERATION".into()));
                } else if timeline_id.is_some_and(|id| id != self.timeline_id) {
                    let _ = reply.send(Err("STALE_OBSERVER_TIMELINE".into()));
                } else {
                    self.delivery.resume_after(lease, ordinal, reply);
                }
            }
            SessionCommand::RuntimeSnapshot { reply } => {
                let snap = self.game.runtime_snapshot();
                let _ = reply.send(snap);
            }
            SessionCommand::CivilDate { generation, reply } => {
                let _ =
                    reply.send(self.generation_response(generation, Ok(self.game.civil_date())));
            }
            SessionCommand::PublicReports {
                generation,
                query,
                reply,
            } => {
                let _ = reply.send(
                    self.generation_response(generation, self.game.query_public_reports(&query)),
                );
            }
            SessionCommand::PublicReportById {
                generation,
                id,
                reply,
            } => {
                let _ = reply
                    .send(self.generation_response(generation, self.game.public_report_by_id(id)));
            }
            SessionCommand::NpcDecisionDiagnostics {
                generation,
                account,
                reply,
            } => {
                let _ = reply.send(diagnostic_generation_response(
                    generation,
                    self.generation,
                    || self.game.npc_decision_diagnostics(account),
                ));
            }
            SessionCommand::SpeedMetrics { reply } => {
                let metrics = self
                    .pacing
                    .refresh_metrics(self.game.tick(), native_async::now());
                let _ = reply.send(metrics);
            }
            SessionCommand::PacingStatus { reply } => {
                let _ = reply.send(self.pacing_status());
            }
            SessionCommand::MarketStatus { generation, reply } => {
                let _ = reply.send(self.market_status(generation));
            }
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
            SessionCommand::ListStock {
                generation,
                spec,
                initial_holders,
                reply,
            } => {
                let result = self.handle_list_stock(generation, spec, &initial_holders);
                let _ = reply.send(result);
            }
            SessionCommand::Save {
                generation,
                candidate,
                reply,
            } => {
                let result = self.generation_response(generation, Ok(())).and_then(|_| {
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
            SessionCommand::StepOnce { generation, reply } => {
                let result = if generation != self.generation {
                    Err(SessionError::InvalidSave(
                        engine::error::ValidationFault::bare(1290),
                    ))
                } else {
                    let outcome = authority::manual_tick_without_update(self);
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
    fn read_history<T>(
        &mut self,
        generation: u64,
        read: impl FnOnce(&mut ProtocolSession, AccountId) -> Result<T, String>,
    ) -> Result<GenerationResponse<T>, String> {
        if generation != self.generation {
            return Err("STALE_SESSION_GENERATION".into());
        }
        self.game.require_healthy().map_err(|e| e.to_string())?;
        let value = read(&mut self.game, AccountId(0))?;
        Ok(GenerationResponse {
            generation: generation.to_string(),
            value,
        })
    }

    fn generation_response<T>(
        &self,
        generation: u64,
        value: Result<T, SessionError>,
    ) -> Result<GenerationResponse<T>, SessionError> {
        if generation != self.generation {
            // 1310：世代过期。
            return Err(SessionError::InvalidSave(
                engine::error::ValidationFault::new(1310, vec![generation, self.generation]),
            ));
        }
        value.map(|value| GenerationResponse {
            generation: generation.to_string(),
            value,
        })
    }

    async fn restore(
        &mut self,
        generation: u64,
        slot: Box<SaveSlot>,
    ) -> Result<RestoreResult, BaselineError> {
        self.generation_response(generation, Ok(()))?;
        let restored = ProtocolSession::restore_owned(*slot)?;
        let settings = engine::session::replacement::RestoreSettings::capture(
            &self.pacing,
            self.pause_preferences,
        );
        let replacement_plan =
            engine::session::replacement::ReplacementPlan::prepare(self.generation)?;
        let next_generation = replacement_plan.generation();
        let ingress = self.ingress.clone();
        let new_ingress = restored.shared_ingress();
        let install_ingress = move || -> Result<(), StoreError> {
            let mut ingress = ingress.write().map_err(|_| {
                // 1314：ingress 生命周期锁中毒。
                SessionError::ResourceLimit(engine::error::ValidationFault::bare(1314))
            })?;
            replacement_plan.install_ingress(&mut ingress, new_ingress)?;
            Ok(())
        };
        let next_epoch = self
            .archive_epoch
            .checked_add(1)
            .ok_or_else(|| StoreError::Invalid("桌面归档 writer epoch 已耗尽".into()))?;
        if let Some((writer, _)) = self.archive.as_ref() {
            let writer = writer.clone();
            let lane = self
                .archive_lane
                .as_ref()
                .ok_or_else(|| StoreError::Invalid("桌面归档任务未初始化".into()))?;
            let renewed = lane
                .execute(move || writer.renew_after(None, install_ingress))
                .await?;
            if let Some((writer, _)) = self.archive.as_mut() {
                *writer = renewed;
            }
        } else {
            install_ingress()?;
        }
        self.archive_epoch = next_epoch;
        self.archive_order.install(next_generation, next_epoch);
        let retired = replacement_plan
            .commit(&mut self.game, &mut self.generation, restored)
            .expect("串行 authority 的已围栏计划不能过期");
        libos::deferred_drop::defer(retired);
        if let Some(times) = self.delivery.trade_times() {
            *times = Default::default();
        }
        self.game.prepare_public_baseline();
        let next_timeline = uuid::Uuid::new_v4().to_string();
        self.timeline_id = Arc::from(next_timeline.as_str());
        self.delivery.replace(
            self.session_id.to_string(),
            next_timeline,
            next_generation,
        );
        settings.install(&mut self.pacing, self.game.tick(), native_async::now());
        self.pause_preferences = settings.pause;
        self.baseline_candidate("restore", "desktop.actor.restore")
            .map_err(|error| {
                let mut failure = match error {
                    BaselineError::Catalog(source) => {
                        HostFailure::catalog(&source, "restore", "desktop.actor.restore")
                    }
                    other => HostFailure::archive(&other.to_string()),
                }
                .at_session(&self.game);
                failure.context.generation = Some(self.generation.to_string());
                failure.recoverable = false;
                BaselineError::Committed {
                    failure: Box::new(failure),
                    replacement: replacement_plan.receipt(),
                    timeline_id: self.timeline_id.to_string(),
                }
            })
    }

    fn handle_list_stock(
        &mut self,
        generation: u64,
        spec: engine::session::StockSpec,
        initial_holders: &[(engine::AccountId, u64)],
    ) -> Result<RestoreResult, BaselineError> {
        if generation != self.generation {
            return Err(BaselineError::Session(SessionError::InvalidSave(
                engine::error::ValidationFault::bare(1290),
            )));
        }
        // 若当前处于盘中、已收盘待日结或休市日，先推进至下一个交易日开盘前空盘边界（上限 32 日防死循环）。
        let mut advances = 0u32;
        while !self.game.game().is_at_pre_open_boundary() {
            if advances >= 32 {
                return Err(BaselineError::Session(SessionError::InvalidSetup(
                    engine::error::ValidationFault::new(1036, vec![7]),
                )));
            }
            advances += 1;
            let pause = self.pause_preferences;
            let outcome = authority::complete_and_advance_civil_day(self, pause);
            if let Some(failure) = outcome.failure {
                self.stop_after_host_failure(failure);
            }
            outcome.result?;
        }
        self.game.list_stock(spec, initial_holders)?;
        self.game.prepare_public_baseline();
        let next_timeline = uuid::Uuid::new_v4().to_string();
        self.timeline_id = Arc::from(next_timeline.as_str());
        self.delivery.replace(
            self.session_id.to_string(),
            next_timeline,
            self.generation,
        );
        self.baseline_candidate("list_stock", "desktop.actor.list_stock")
    }

    fn baseline_candidate(
        &mut self,
        operation: &'static str,
        location: &'static str,
    ) -> Result<RestoreResult, BaselineError> {
        #[cfg(feature = "host-parity")]
        if operation == "restore" && std::mem::take(&mut self.contract_catalog_failure) {
            return self.finish_catalog_baseline(
                Err(
                    engine::session::CompanyCatalogViewError::UnknownListedStock {
                        company: engine::company::CompanyId(7),
                    },
                ),
                operation,
                location,
            );
        }
        let catalog = self.game.company_catalog_view();
        self.finish_catalog_baseline(catalog, operation, location)
    }

    fn finish_catalog_baseline(
        &mut self,
        catalog: Result<
            Vec<engine::session::CompanyCatalogEntry>,
            engine::session::CompanyCatalogViewError,
        >,
        operation: &'static str,
        location: &'static str,
    ) -> Result<RestoreResult, BaselineError> {
        let captured = match engine::session::baseline::CapturedBaseline::with_catalog(
            &self.game,
            Some(engine::AccountId(0)),
            self.pacing.latest_failure().cloned(),
            catalog,
        ) {
            Ok(captured) => captured,
            Err(error) => {
                self.stop_after_host_failure(failure::HostFailure::catalog(
                    &error, operation, location,
                ));
                return Err(BaselineError::Catalog(error));
            }
        };
        if captured.discovered_failure {
            if let Some(failure) = captured.failure.clone() {
                self.stop_after_host_failure(failure);
            }
        }
        let publication_ordinal = self.delivery.offer_baseline_fence().to_string();
        Ok(RestoreResult {
            snapshot: captured.snapshot,
            working_orders: captured.working_orders,
            recent_trades: self
                .delivery
                .trade_times()
                .map_or_else(Vec::new, |times| times.capture(&self.game)),
            intraday: captured.intraday,
            publication_ordinal,
            observer_lease: self.delivery.observer_lease().to_string(),
            latest_checkpoint: captured.latest_checkpoint,
            stock_catalog: captured.stock_catalog,
            company_catalog: captured.company_catalog,
            civil_date: captured.civil_date,
            timeline_id: self.timeline_id.to_string(),
            generation: self.generation.to_string(),
            failure: self.pacing.latest_failure().cloned(),
        })
    }
}

impl<S: SessionOutput> DrivePort for SessionActor<S> {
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

    fn stage_committed(&mut self, frames: CommittedFrames) -> Result<(), BatchError<Self::Error>> {
        let batch = S::project(frames, &self.game).map_err(BatchError::Projection)?;
        self.delivery.stage(Packet::Tick(batch));
        Ok(())
    }

    fn stage_tick_batch(&mut self, batch: TickBatch) -> Result<(), Self::Error> {
        // 仅兼容明确申请 EngineUpdate 回执的手动命令。普通单步走 stage_committed。
        let batch =
            S::from_wire(batch, &self.game).map_err(|error| Box::new(HostFailure::step(error)))?;
        self.delivery.stage(Packet::Tick(batch));
        Ok(())
    }

    fn stage_civil(
        &mut self,
        update: CivilUpdate,
        _barrier_paused: bool,
    ) -> Result<(), Self::Error> {
        if let Some(times) = self.delivery.trade_times() {
            times.record_day(&self.game, &update);
        }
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

#[cfg(test)]
fn take_publish_batch<T>(
    pending: &mut Vec<T>,
    incoming: Vec<T>,
    elapsed: Duration,
) -> Option<Vec<T>> {
    pending.extend(incoming);
    (elapsed >= UI_PUBLISH_INTERVAL && !pending.is_empty()).then(|| std::mem::take(pending))
}

#[cfg(test)]
fn compact_fastest_events(
    events: Vec<engine::Event>,
    ticks_per_day: u64,
    auction_ticks: u64,
) -> Vec<engine::Event> {
    if events.is_empty() {
        return events;
    }
    let mut keep = HashSet::new();
    let mut trade_indices = Vec::new();
    let mut active_minute_ticks: HashMap<(engine::StockId, u64), usize> = HashMap::new();
    let mut auction_slot_ticks: HashMap<(engine::StockId, u64), usize> = HashMap::new();
    let safe_ticks_per_day = ticks_per_day.max(1);

    for (index, event) in events.iter().enumerate() {
        match event {
            engine::Event::DayBoundary { .. } => {
                keep.insert(index);
                active_minute_ticks.clear();
                auction_slot_ticks.clear();
            }
            engine::Event::AuctionTick { tick, code, .. } => {
                let day_tick = (tick.saturating_sub(1)) % safe_ticks_per_day;
                auction_slot_ticks.insert((*code, day_tick / 6), index);
            }
            engine::Event::PriceTick { tick, code, .. } => {
                let day_tick = (tick.saturating_sub(1)) % safe_ticks_per_day;
                active_minute_ticks
                    .insert((*code, day_tick.saturating_sub(auction_ticks) / 60), index);
            }
            engine::Event::Trade { .. } => trade_indices.push(index),
            _ => {
                keep.insert(index);
            }
        }
    }
    for index in trade_indices.into_iter().rev().take(100) {
        keep.insert(index);
    }
    keep.extend(active_minute_ticks.into_values());
    keep.extend(auction_slot_ticks.into_values());

    events
        .into_iter()
        .enumerate()
        .filter_map(|(index, event)| keep.contains(&index).then_some(event))
        .collect()
}

impl<S: SessionOutput> AuthorityPort for SessionActor<S> {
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
mod tests {
    use super::{
        compact_fastest_events, diagnostic_generation_response, fixed_tick_interval,
        take_publish_batch, SessionManager,
    };
    use engine::{
        AccountId, DailyCandle, DailyTradeStats, Event, FloatAllocation, GameConfig, HotParams,
        InstParams, Money, NpcDecisionDiagnostics, NpcSetup, RetailParams, SecurityCategory,
        SessionSetup, StockCode, StockExchange, StockSpec, StrategyParams,
    };
    use libos::native_async;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::time::Duration;

    pub(super) fn diagnostic_setup() -> SessionSetup {
        SessionSetup {
            company_system: None,
            dividend_tax_mode: None,
            flat_withholding_bp: None,
            rights_offering_enabled: false,
            issuer_repurchase_enabled: false,
            par_value_per_share: None,
            auto_corporate_foundation: false,
            report_frequency: None,
            company_operations: None,
            groups: Vec::new(),
            stocks: vec![StockSpec {
                code: StockCode("600101".to_owned()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1_000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 100_000,
                float_shares: 100_000,
            }],
            npcs: NpcSetup {
                retail_count: 0,
                inst_count: 1,
                hot_count: 0,
                retail_cash_median: Money::from_cents(10_000_000),
            },
            config: GameConfig::proposed_defaults(),
            strategy_params: StrategyParams {
                retail: RetailParams {
                    arrival_rate: 0.8,
                    order_size_mean: 200,
                    chase_prob: 0.4,
                },
                inst: InstParams {
                    margin: 0.02,
                    order_size: 500,
                },
                hot: HotParams {
                    lookback: 3,
                    trend_threshold: 0.01,
                    order_size: 300,
                },
            },
            ticks_per_day: 30,
            auction_ticks: 0,
            closing_auction_ticks: 0,
            history_len: 20,
            t1_enabled: true,
            float_allocation: FloatAllocation::random(),
            start_date: engine::CivilDate::from_iso("2030-01-01").unwrap(),
            simulation_policy_id: engine::SIMULATION_POLICY_ID.to_owned(),
            etf_market: None,
            stabilization_fund: None,
            runtime_sync_policy: Default::default(),
        }
    }

    #[test]
    fn stale_diagnostics_generation_does_not_invoke_private_reader() {
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reads);

        let result = diagnostic_generation_response(0, 1, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            NpcDecisionDiagnostics::Unsupported
        });

        assert!(result.is_err());
        assert_eq!(reads.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_committed_day_is_durable_without_frontend_observation() {
        let sink = crate::MemoryEventSink::new();
        let database = native_store::NativeDatabase::open_in_memory().unwrap();
        let manager = SessionManager::default();
        manager.initialize_archive(database.clone()).unwrap();
        let mut setup = diagnostic_setup();
        let day = engine::CivilDate::from_iso("2030-01-02").unwrap();
        setup.start_date = day;
        let id = manager.new_session(setup, 7, sink.clone()).await.unwrap();
        let desktop = manager.lookup(&id).await.unwrap();
        desktop
            .set_pause_preferences(engine::session::protocol::PausePreferences {
                pause_after_close: true,
                pause_before_open: false,
            })
            .await
            .unwrap();
        desktop.set_speed(f64::INFINITY).await.unwrap();
        desktop.set_running(true).await.unwrap();
        // 无事件监听者/前端 ACK，只从独立归档 FIFO 读取真正已提交的槽。
        let first = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(saved) = desktop.read_quick_archive().await.unwrap() {
                    break saved;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("桌面归档未提交");
        assert_eq!(first.civil_clock.settled_through, Some(day));
        assert!(first
            .snapshot
            .daily_candles
            .values()
            .flatten()
            .any(|candle| candle.trade_stats.is_some()));
        assert!(first.market_minute_bars.values().all(Vec::is_empty));

        assert_eq!(
            desktop.restore(1, first.clone()).await.unwrap().generation,
            "2"
        );
        manager.remove(&id).await.unwrap().shutdown().await.unwrap();
        let startup = manager.read_startup_archive().await.unwrap().unwrap();
        assert_eq!(startup.snapshot.seq, first.snapshot.seq);
        assert_eq!(startup.snapshot.daily_candles, first.snapshot.daily_candles);
        assert!(manager.has_startup_archive().await.unwrap());
        manager.delete_startup_archive().await.unwrap();
        assert!(!manager.has_startup_archive().await.unwrap());
        assert!(manager.read_startup_archive().await.unwrap().is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_storage_read_does_not_hold_authority() {
        let sink = crate::MemoryEventSink::new();
        let database = native_store::NativeDatabase::open_in_memory().unwrap();
        let manager = SessionManager::default();
        manager.initialize_archive(database.clone()).unwrap();
        let id = manager
            .new_session(diagnostic_setup(), 7, sink.clone())
            .await
            .unwrap();
        let desktop = manager.lookup(&id).await.unwrap();
        let (entered, locked) = libos::native_async::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let busy = native_async::spawn_blocking(move || {
            database.with_connection(|_| {
                let _ = entered.send(());
                let _ = blocked.recv_timeout(Duration::from_secs(2));
                Ok(())
            })
        });
        locked.await.unwrap();
        // 先向同一个 authority FIFO 发读档，再验证后续命令无需等待 SQLite。
        let (reply, mut received) = libos::native_async::oneshot::channel();
        desktop
            .cmd_tx
            .send(super::SessionCommand::ReadQuickArchive { reply })
            .ok()
            .unwrap();
        tokio::time::timeout(Duration::from_millis(500), desktop.speed_metrics())
            .await
            .expect("SQLite 查询阻塞了市场任务")
            .unwrap();
        assert!(matches!(
            received.try_recv(),
            Err(libos::native_async::oneshot::error::TryRecvError::Empty)
        ));
        release.send(()).unwrap();
        busy.await.unwrap().unwrap();
        assert!(received.await.unwrap().unwrap().is_none());
        manager.remove(&id).await.unwrap().shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn diagnostics_reject_stale_generation_without_private_records() {
        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let session_id = manager
            .new_session(diagnostic_setup(), 7, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();

        let result = handles.npc_decision_diagnostics(0, AccountId(1)).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn initial_allocation_queries_actual_npc_holdings_before_start() {
        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let session_id = manager
            .new_session(diagnostic_setup(), 7, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();
        assert!(handles.initial_allocation(0).await.is_err());
        let allocation = handles.initial_allocation(1).await.unwrap();
        assert_eq!(allocation.generation, "1");
        assert_eq!(allocation.value.stocks[0].categories[1].shares, 100_000);
        assert_eq!(allocation.value.stocks[0].categories[1].zero_holders, 0);
        assert_eq!(allocation.value.stocks[0].unallocated_shares, 0);
        assert_eq!(
            handles.initial_allocation(1).await.unwrap().value,
            allocation.value
        );
        handles.shutdown().await.unwrap();
        manager.remove(&session_id).await.unwrap();
    }

    #[tokio::test]
    #[cfg(not(feature = "simulation-diagnostics"))]
    async fn release_diagnostics_returns_unsupported_without_records() {
        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let session_id = manager
            .new_session(diagnostic_setup(), 7, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();

        let response = handles
            .npc_decision_diagnostics(1, AccountId(1))
            .await
            .unwrap();

        assert_eq!(response.value, NpcDecisionDiagnostics::Unsupported);
        assert!(serde_json::to_value(response.value)
            .unwrap()
            .get("records")
            .is_none());
    }

    #[tokio::test]
    #[cfg(feature = "simulation-diagnostics")]
    async fn feature_diagnostics_returns_supported_records_for_current_generation() {
        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let session_id = manager
            .new_session(diagnostic_setup(), 7, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();

        let response = handles
            .npc_decision_diagnostics(1, AccountId(1))
            .await
            .unwrap();

        assert!(
            matches!(response.value, NpcDecisionDiagnostics::Supported { records } if records.is_empty())
        );
    }

    #[test]
    fn desktop_wake_plan_uses_market_period_not_ipc_publish_interval() {
        use engine::session::runner::WakePlan;
        let mut pacing = super::DesktopPacing::new(1_000, 0, native_async::now());
        assert!(matches!(pacing.cadence.wake_plan(), WakePlan::Idle));
        pacing.apply_speed(180.0, 0, native_async::now()).unwrap();
        let before = libos::native_async::now();
        pacing.set_running(true, 0, native_async::now());
        let after = libos::native_async::now();
        let WakePlan::At(deadline) = pacing.cadence.wake_plan() else {
            panic!("fixed pace 须给出下次市场 deadline");
        };
        let period = fixed_tick_interval(1000, 180.0);
        assert!(deadline >= before + period && deadline <= after + period);
        pacing
            .apply_speed(f64::INFINITY, 0, native_async::now())
            .unwrap();
        assert!(matches!(pacing.cadence.wake_plan(), WakePlan::Immediate));
    }

    #[test]
    fn fixed_speed_intervals_keep_fractional_milliseconds() {
        assert_eq!(fixed_tick_interval(1000, 60.0).as_nanos(), 16_666_667);
        assert_eq!(fixed_tick_interval(1000, 180.0).as_nanos(), 5_555_556);
        assert_eq!(fixed_tick_interval(1000, 720.0).as_nanos(), 1_388_889);
    }

    #[test]
    fn fixed_high_speed_ticks_cross_ipc_as_one_sixteen_ms_batch() {
        let mut pending = Vec::new();
        for tick in 1..=11 {
            assert_eq!(
                take_publish_batch(&mut pending, vec![tick], Duration::from_millis(15)),
                None
            );
        }
        assert_eq!(
            take_publish_batch(&mut pending, vec![12], Duration::from_millis(16)),
            Some((1..=12).collect())
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn fastest_compaction_keeps_boundaries_and_latest_tick_per_minute() {
        let price_tick = |seq, tick| Event::PriceTick {
            seq,
            tick,
            code: engine::StockId(0),
            last_price: Money::from_cents(1_000_000_000),
            daily_candle: DailyCandle {
                time: 0,
                open: Money::from_cents(1_000_000_000),
                high: Money::from_cents(1_000_000_000),
                low: Money::from_cents(1_000_000_000),
                close: Money::from_cents(1_000_000_000),
                volume: 9_007_200,
                trade_stats: Some(DailyTradeStats {
                    turnover_cents: 9_007_200_000_000_000,
                    trade_count: 7,
                }),
            },
            bids: Vec::new(),
            asks: Vec::new(),
        };
        let boundary = Event::DayBoundary {
            seq: 3,
            day: 1,
            closed_daily_candles: Default::default(),
        };
        let compacted = compact_fastest_events(
            vec![
                price_tick(1, 1),
                price_tick(2, 59),
                boundary,
                price_tick(4, 61),
            ],
            14_400,
            0,
        );
        assert_eq!(compacted.len(), 2);
        assert!(matches!(compacted[0], Event::DayBoundary { seq: 3, .. }));
        let Event::PriceTick { daily_candle, .. } = &compacted[1] else {
            panic!("最后一个压缩事件应为 PriceTick");
        };
        let stats = daily_candle
            .trade_stats
            .as_ref()
            .expect("桌面 IPC 压缩必须保留累计成交统计");
        assert_eq!(stats.turnover_cents, 9_007_200_000_000_000);
        assert_eq!(stats.trade_count, 7);
        let json = serde_json::to_value(&compacted[1]).unwrap();
        assert_eq!(
            json["PriceTick"]["daily_candle"]["trade_stats"]["turnover_cents"],
            "9007200000000000"
        );
    }

    #[test]
    fn fastest_compaction_keeps_six_second_auction_slots_and_completion() {
        let auction_tick = |seq, tick| Event::AuctionTick {
            seq,
            tick,
            phase: engine::TradingPhase::CallAuction,
            code: engine::StockId(0),
            indicative_price: Some(Money::from_cents(100)),
            matched_volume: seq,
            imbalance: 0,
        };
        let completed = Event::AuctionCompleted {
            opening_book: None,
            seq: 4,
            tick: 900,
            phase: engine::TradingPhase::CallAuction,
            code: engine::StockId(0),
            clearing_price: Some(Money::from_cents(100)),
            matched_volume: 3,
        };
        let compacted = compact_fastest_events(
            vec![
                auction_tick(1, 1),
                auction_tick(2, 6),
                auction_tick(3, 7),
                completed,
            ],
            15_300,
            900,
        );
        assert_eq!(compacted.len(), 3);
        assert!(matches!(compacted[0], Event::AuctionTick { seq: 2, .. }));
        assert!(matches!(compacted[1], Event::AuctionTick { seq: 3, .. }));
        assert!(matches!(
            compacted[2],
            Event::AuctionCompleted { seq: 4, .. }
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn complete_and_advance_civil_day_handles_open_midday_running_ready_and_stale_generation()
    {
        use engine::session::protocol::{EngineUpdate, PausePreferences, ReplayGuard};

        let sink = crate::MemoryEventSink::new();
        let (event_tx, mut event_rx) = libos::native_async::mpsc::unbounded_channel();
        sink.listen(crate::ENGINE_EVENT_NAME, move |payload| {
            let _ = event_tx.send(payload);
        });

        let manager = SessionManager::default();
        let mut setup = diagnostic_setup();
        setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
        setup.ticks_per_day = 20;
        let session_id = manager
            .new_session(setup, 11, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();

        // 过期世代被 1290 拒绝，且不推进状态。
        let stale = handles.complete_and_advance_civil_day(0).await.unwrap_err();
        assert!(
            matches!(stale, super::SendCommandError::Rejected(ref message) if message.contains("1290")),
            "过期世代必须返回 1290 拒绝，实际：{stale:?}"
        );
        assert_eq!(handles.runtime_snapshot().await.unwrap().tick, 0);

        // 场景 1：09:15（tick 0，暂停态）直接一键完结当日并进入下一自然日。
        let update_day1 = handles.complete_and_advance_civil_day(1).await.unwrap();
        assert!(update_day1.validate().is_ok());
        assert_eq!(update_day1.tick, 20);
        assert_eq!(update_day1.civil_date, "2030-01-03");
        assert_eq!(handles.runtime_snapshot().await.unwrap().day, 1);
        let status_day1 = handles.pacing_status().await.unwrap();
        assert!(!status_day1.running);
        assert!(!status_day1.speed_metrics.running);

        // 校验观察流严格按序收到当日 TickBatch(1..=20) 与 CivilUpdate。
        let mut guard = ReplayGuard::new(0, 0);
        let mut saw_ticks = Vec::new();
        let mut saw_civil = false;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !saw_civil {
                let raw = event_rx.recv().await.expect("观察流不应关闭");
                let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
                let lease: u64 = value["observer_lease"].as_str().unwrap().parse().unwrap();
                let ordinal: u64 = value["publication_ordinal"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                handles
                    .acknowledge_observer(1, lease, ordinal)
                    .await
                    .unwrap();
                let update: EngineUpdate =
                    serde_json::from_value(value["update"].clone()).unwrap();
                guard.ingest(&update).unwrap();
                match update {
                    EngineUpdate::TickBatch(batch) => {
                        saw_ticks.extend(batch.frames.iter().map(|f| f.tick));
                    }
                    EngineUpdate::CivilUpdate(civil) => {
                        assert_eq!(civil.civil_date, "2030-01-03");
                        saw_civil = true;
                    }
                }
            }
        })
        .await
        .expect("未在超时内收到日界前的完整 TickBatch 与 CivilUpdate");
        assert_eq!(saw_ticks, (1..=20).collect::<Vec<_>>());

        // 场景 2：运行态（running == true）下调用一键切日，原子暂停并推进到下一自然日。
        handles
            .set_pause_preferences(PausePreferences {
                pause_after_close: false,
                pause_before_open: false,
            })
            .await
            .unwrap();
        handles.set_speed(1.0).await.unwrap();
        handles.set_running(true).await.unwrap();
        assert!(handles.pacing_status().await.unwrap().running);

        let update_day2 = handles.complete_and_advance_civil_day(1).await.unwrap();
        assert!(update_day2.validate().is_ok());
        assert_eq!(update_day2.tick, 40);
        assert_eq!(update_day2.civil_date, "2030-01-04");
        assert_eq!(handles.runtime_snapshot().await.unwrap().day, 2);
        let status_day2 = handles.pacing_status().await.unwrap();
        assert!(!status_day2.running);
        assert!(!status_day2.speed_metrics.running);

        // 场景 3：完结周五（2030-01-04 -> 2030-01-05 周六休市日）后，在非交易日（civil_day_ready == true）
        // 调用一键切日，不产生虚假交易 tick，直接推进自然日至周日并保持 ReplayGuard 严格连续。
        let update_fri = handles.complete_and_advance_civil_day(1).await.unwrap();
        assert!(update_fri.validate().is_ok());
        assert_eq!(update_fri.tick, 60);
        assert_eq!(update_fri.civil_date, "2030-01-05");

        let update_sat = handles.complete_and_advance_civil_day(1).await.unwrap();
        assert!(update_sat.validate().is_ok());
        assert_eq!(update_sat.tick, 60);
        assert_eq!(update_sat.civil_date, "2030-01-06");
        assert_eq!(handles.runtime_snapshot().await.unwrap().day, 3);

        let mut saw_sunday_civil = false;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !saw_sunday_civil {
                let raw = event_rx.recv().await.expect("观察流不应关闭");
                let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
                let lease: u64 = value["observer_lease"].as_str().unwrap().parse().unwrap();
                let ordinal: u64 = value["publication_ordinal"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                handles
                    .acknowledge_observer(1, lease, ordinal)
                    .await
                    .unwrap();
                let update: EngineUpdate =
                    serde_json::from_value(value["update"].clone()).unwrap();
                guard.ingest(&update).unwrap();
                match update {
                    EngineUpdate::TickBatch(batch) => {
                        saw_ticks.extend(batch.frames.iter().map(|f| f.tick));
                    }
                    EngineUpdate::CivilUpdate(civil) => {
                        if civil.civil_date == "2030-01-06" {
                            saw_sunday_civil = true;
                        }
                    }
                }
            }
        })
        .await
        .expect("未在超时内收到完整的后续交易日与休市日更新流");
        assert_eq!(saw_ticks, (1..=60).collect::<Vec<_>>());

        manager
            .remove(&session_id)
            .await
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pacing_status_reflects_continuous_cross_day_run_and_auto_pause_after_close() {
        use engine::session::protocol::PausePreferences;

        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let mut setup = diagnostic_setup();
        setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
        setup.ticks_per_day = 15;
        let session_id = manager
            .new_session(setup, 13, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();

        let continuous = PausePreferences {
            pause_after_close: false,
            pause_before_open: false,
        };
        handles.set_pause_preferences(continuous).await.unwrap();
        handles.set_speed(f64::INFINITY).await.unwrap();
        handles.set_running(true).await.unwrap();

        // Fastest 自动跨日连跑至 day >= 2 时，权威节拍状态保持 running == true。
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if handles.runtime_snapshot().await.unwrap().day >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("Fastest 跨日连跑未推进到 day >= 2");

        let running_status = handles.pacing_status().await.unwrap();
        assert!(running_status.running);
        assert!(running_status.speed_metrics.running);
        assert_eq!(running_status.pause_preferences, continuous);

        // 切换为日终自动暂停后，引擎跑到下一个日界自动停机，pacing_status().running 变为 false。
        let pause_close = PausePreferences {
            pause_after_close: true,
            pause_before_open: false,
        };
        handles.set_pause_preferences(pause_close).await.unwrap();

        let paused_status = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let status = handles.pacing_status().await.unwrap();
                if !status.running {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("开启 pause_after_close 后未在日终自动暂停");

        assert!(!paused_status.running);
        assert!(!paused_status.speed_metrics.running);
        assert_eq!(paused_status.pause_preferences, pause_close);

        manager
            .remove(&session_id)
            .await
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn list_stock_advances_midday_lists_new_stock_and_rotates_baseline() {
        let sink = crate::MemoryEventSink::new();
        let manager = SessionManager::default();
        let mut setup = diagnostic_setup();
        setup.start_date = engine::CivilDate::from_iso("2030-01-02").unwrap();
        setup.ticks_per_day = 24;
        setup.auction_ticks = 6;
        setup.closing_auction_ticks = 2;
        let setup_max_code = setup
            .stocks
            .iter()
            .map(|s| s.code.0.clone())
            .max()
            .unwrap();
        assert!(setup_max_code.as_str() < "605901");

        let session_id = manager
            .new_session(setup, 9, sink.clone())
            .await
            .unwrap();
        let handles = manager.lookup(&session_id).await.unwrap();
        let initial_baseline = handles.query_baseline(1).await.unwrap();
        let initial_timeline = initial_baseline.timeline_id.clone();

        // 推进至盘中，再发起 IPO 挂牌（应自动完结当日并切到次日开盘前空盘边界）
        handles.set_speed(f64::INFINITY).await.unwrap();
        handles.set_running(true).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if handles.runtime_snapshot().await.unwrap().tick >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("未推进至盘中 tick >= 2");
        handles.set_running(false).await.unwrap();

        let spec = engine::session::StockSpec {
            code: engine::StockCode("605901".to_owned()),
            exchange: engine::session::StockExchange::Shanghai,
            initial_price: engine::Money::from_cents(1500),
            category: engine::session::SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: engine::Money::from_cents(1),
            total_shares: 100_000_000,
            float_shares: 30_000_000,
        };
        let listed = handles
            .list_stock(1, spec, vec![(engine::AccountId(0), 70_000_000)])
            .await
            .expect("盘中通过 native-host 发起 IPO 动态挂牌必须成功");

        assert_ne!(listed.timeline_id, initial_timeline, "IPO 挂牌后应轮换 timeline_id");
        assert!(
            listed
                .stock_catalog
                .iter()
                .any(|entry| entry.code == "605901"),
            "返回基线的 stock_catalog 必须包含新上市股票 605901"
        );
        let new_id = listed
            .stock_catalog
            .iter()
            .find(|entry| entry.code == "605901")
            .expect("stock_catalog 必须分配有效 StockId")
            .id;
        assert_eq!(listed.snapshot.daily_candles[&new_id].len(), 0);
        assert!(listed.snapshot.markets.contains_key(&new_id));
        assert_eq!(
            listed.snapshot.accounts[&engine::AccountId(0)].positions[&new_id].qty,
            70_000_000
        );

        // 继续步进应能按新股票表正常重建 RuntimeDriver 且推进至次日撮合
        let post_ipo_tick = listed.snapshot.tick;
        handles.set_running(true).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if handles.runtime_snapshot().await.unwrap().tick >= post_ipo_tick + 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("IPO 后次日推进卡住");

        manager
            .remove(&session_id)
            .await
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }
}
