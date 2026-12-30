//! Tauri 命令的发送端。玩家输入直接进入共享 ingress，观察 ACK 使用独立路由。
use super::{failure, messages::*, SessionHandles, SpeedMetrics};
#[cfg(test)]
use engine::session::authority::PacingStatus;
#[cfg(any(feature = "host-parity", test))]
use engine::session::protocol::CivilUpdate;
#[cfg(feature = "host-parity")]
use engine::session::protocol::EngineUpdate;
use engine::session::protocol::PausePreferences;
use engine::{
    calendar::CivilDate,
    company::{PublicReportPage, PublicReportQuery, PublicReportSummary},
    session::HistoricalStockData,
    AccountId, Intent, SaveSlot, Snapshot,
};
use libos::native_async::oneshot;

impl SessionHandles {
    /// 通道关闭和业务拒绝使用独立的错误路径，收到实际执行结果后才结束调用。
    async fn request<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<T>) -> SessionCommand,
    ) -> Result<T, SendCommandError> {
        let (reply, applied) = oneshot::channel();
        self.cmd_tx
            .send(command(reply))
            .map_err(|_| SendCommandError::ActorGone)?;
        applied.await.map_err(|_| SendCommandError::ActorGone)
    }

    async fn checked<T, E: std::fmt::Display>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, E>>) -> SessionCommand,
    ) -> Result<T, SendCommandError> {
        self.request(command)
            .await?
            .map_err(|error| SendCommandError::Rejected(error.to_string()))
    }

    async fn company_write<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, CompanyWriteHostError>>) -> SessionCommand,
    ) -> Result<T, CompanyWriteHostError> {
        let (reply, received) = oneshot::channel();
        self.cmd_tx
            .send(command(reply))
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?;
        received
            .await
            .map_err(|error| CompanyWriteHostError::Session {
                message: error.to_string(),
            })?
    }

    pub async fn set_speed(&self, speed: f64) -> Result<(), SendCommandError> {
        self.checked(|reply| SessionCommand::SetSpeed { speed, reply })
            .await
    }

    pub async fn set_running(&self, running: bool) -> Result<(), SendCommandError> {
        self.checked(|reply| SessionCommand::SetRunning { running, reply })
            .await
    }

    pub async fn set_pause_preferences(
        &self,
        preferences: PausePreferences,
    ) -> Result<(), SendCommandError> {
        self.checked(|reply| SessionCommand::SetPausePreferences { preferences, reply })
            .await
    }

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
        self.company_write(|reply| SessionCommand::SubscribeRightsOffering {
            generation,
            event_id,
            requested_shares,
            reply,
        })
        .await
    }

    pub async fn propose_player_company_action(
        &self,
        generation: u64,
        proposal: engine::session::PlayerCompanyProposal,
    ) -> Result<CompanyProposalResponse, CompanyWriteHostError> {
        self.company_write(|reply| SessionCommand::ProposePlayerCompanyAction {
            generation,
            proposal,
            reply,
        })
        .await
    }

    pub async fn enqueue_report_correction(
        &self,
        generation: u64,
        request: engine::session::CompanyReportCorrection,
    ) -> Result<ReportCorrectionResponse, CompanyWriteHostError> {
        self.company_write(|reply| SessionCommand::EnqueueReportCorrection {
            generation,
            request,
            reply,
        })
        .await
    }

    pub async fn cancel_report_correction(
        &self,
        generation: u64,
        operation_id: String,
    ) -> Result<ReportCorrectionResponse, CompanyWriteHostError> {
        self.company_write(|reply| SessionCommand::CancelReportCorrection {
            generation,
            operation_id,
            reply,
        })
        .await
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

    /// 入队玩家意图（固定 `AccountId(0)`），立即登记到共享 ingress。
    pub async fn enqueue(&self, generation: u64, intent: Intent) -> Result<(), SendCommandError> {
        self.enqueue_as(generation, AccountId(0), intent).await
    }

    /// 保留带席位的真实接收入口，桌面玩家固定使用 AccountId(0)。
    pub(super) async fn enqueue_as(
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
        self.request(|reply| SessionCommand::Snapshot { reply })
            .await
    }

    pub async fn player_working_orders(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<serde_json::Value>, SendCommandError> {
        self.checked(|reply| SessionCommand::PlayerWorkingOrders { generation, reply })
            .await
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

    pub async fn query_stock_history(
        &self,
        generation: u64,
        code: engine::StockId,
    ) -> Result<GenerationResponse<HistoricalStockData>, SendCommandError> {
        self.checked(|reply| SessionCommand::StockHistory {
            generation,
            code,
            reply,
        })
        .await
    }

    pub async fn initial_allocation(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<engine::session::InitialAllocation>, SendCommandError> {
        self.checked(|reply| SessionCommand::InitialAllocation { generation, reply })
            .await
    }

    pub async fn market_monitor(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<engine::session::MarketMonitorSnapshot>, SendCommandError> {
        self.checked(|reply| SessionCommand::MarketMonitor { generation, reply })
            .await
    }

    pub async fn query_baseline(
        &self,
        generation: u64,
    ) -> Result<RestoreResult, BaselineRequestError> {
        self.request(|reply| SessionCommand::QueryBaseline { generation, reply })
            .await?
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
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCommand::ResumeObserver {
                generation,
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
        self.request(|reply| SessionCommand::RuntimeSnapshot { reply })
            .await
    }

    pub async fn civil_date(
        &self,
        generation: u64,
    ) -> Result<GenerationResponse<CivilDate>, SendCommandError> {
        self.checked(|reply| SessionCommand::CivilDate { generation, reply })
            .await
    }

    pub async fn public_reports(
        &self,
        generation: u64,
        query: PublicReportQuery,
    ) -> Result<GenerationResponse<PublicReportPage>, SendCommandError> {
        self.checked(|reply| SessionCommand::PublicReports {
            generation,
            query,
            reply,
        })
        .await
    }

    pub async fn public_report_by_id(
        &self,
        generation: u64,
        id: String,
    ) -> Result<GenerationResponse<PublicReportSummary>, SendCommandError> {
        self.checked(|reply| SessionCommand::PublicReportById {
            generation,
            id,
            reply,
        })
        .await
    }

    pub async fn npc_decision_diagnostics(
        &self,
        generation: u64,
        account: AccountId,
    ) -> Result<GenerationResponse<engine::NpcDecisionDiagnostics>, SendCommandError> {
        self.request(|reply| SessionCommand::NpcDecisionDiagnostics {
            generation,
            account,
            reply,
        })
        .await?
        .map_err(|error| {
            // 诊断读取本身不返回错误，只有世代校验能拒绝请求。保留 IPC 文案和数值故障上下文。
            SendCommandError::Rejected(format!("stale session generation {generation}: {error}"))
        })
    }

    pub async fn speed_metrics(&self) -> Result<SpeedMetrics, SendCommandError> {
        self.request(|reply| SessionCommand::SpeedMetrics { reply })
            .await
    }

    #[cfg(test)]
    /// 读取权威节拍器的当前运行态、日界暂停偏好与实时测速采样。
    pub async fn pacing_status(&self) -> Result<PacingStatus, SendCommandError> {
        self.request(|reply| SessionCommand::PacingStatus { reply })
            .await
    }

    #[cfg(test)]
    /// 原子暂停、跑完当前自然日剩余时段并提交日界推进至下一自然日。
    pub async fn complete_and_advance_civil_day(
        &self,
        generation: u64,
    ) -> Result<CivilUpdate, SendCommandError> {
        self.checked(|reply| SessionCommand::CompleteAndAdvanceCivilDay { generation, reply })
            .await
    }

    /// 仅返回已完成的日结候选。未指定 key 时取最新日结。
    pub async fn save(
        &self,
        generation: u64,
        candidate: Option<engine::session::protocol::SaveCandidateKey>,
    ) -> Result<SaveSlot, SendCommandError> {
        self.request(|reply| SessionCommand::Save {
            generation,
            candidate,
            reply,
        })
        .await?
        .map_err(|error| SendCommandError::Rejected(failure::save_error_message(error)))
    }

    pub async fn read_quick_archive(&self) -> Result<Option<SaveSlot>, SendCommandError> {
        self.checked(|reply| SessionCommand::ReadQuickArchive { reply })
            .await
    }

    pub async fn restore(
        &self,
        generation: u64,
        slot: SaveSlot,
    ) -> Result<RestoreResult, BaselineRequestError> {
        self.request(|reply| SessionCommand::Restore {
            generation,
            slot: Box::new(slot),
            reply,
        })
        .await?
        .map_err(BaselineRequestError::Baseline)
    }

    #[cfg(feature = "host-parity")]
    pub async fn advance_civil_day(
        &self,
        generation: u64,
    ) -> Result<CivilUpdate, SendCommandError> {
        self.checked(|reply| SessionCommand::AdvanceCivilDay { generation, reply })
            .await
    }

    #[cfg(feature = "host-parity")]
    pub async fn step(&self, generation: u64) -> Result<EngineUpdate, SendCommandError> {
        self.checked(|reply| SessionCommand::Step { generation, reply })
            .await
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
}
