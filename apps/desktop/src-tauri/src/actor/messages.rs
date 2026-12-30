//! Desktop actor 的命令、回执与错误。仅消息体可以跨 IPC，邮箱只在 actor 内使用。
use super::{HostFailure, SpeedMetrics};
#[cfg(test)]
use engine::session::authority::PacingStatus;
use engine::session::checkpoint::CheckpointKey;
#[cfg(any(feature = "host-parity", test))]
use engine::session::protocol::CivilUpdate;
#[cfg(feature = "host-parity")]
use engine::session::protocol::EngineUpdate;
use engine::session::protocol::{PausePreferences, PlayerWorkingOrder};
use engine::{
    calendar::CivilDate,
    company::{PublicReportPage, PublicReportQuery, PublicReportSummary},
    session::{HistoricalStockData, PersonalTradeHistoryRequest},
    AccountId, SaveSlot, SessionError, Snapshot,
};
use libos::native_async::oneshot;
use native_store::StoreError;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct RestoreResult {
    pub snapshot: Snapshot,
    pub working_orders: Vec<PlayerWorkingOrder>,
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

impl HistoryQuery {
    pub(super) fn execute(
        self,
        game: &mut engine::session::protocol::ProtocolSession,
        owner: AccountId,
    ) -> Result<serde_json::Value, String> {
        match self {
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
                let cursor = query
                    .before_receipt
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
                serde_json::to_value(game.personal_trade_confirmations_page(owner, cursor))
            }
        }
        .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GenerationResponse<T> {
    pub generation: String,
    pub value: T,
}

/// 1310 表示请求世代过期，故障上下文依次为请求世代和当前世代。
pub(super) fn require_generation(requested: u64, current: u64) -> Result<(), SessionError> {
    if requested != current {
        return Err(SessionError::InvalidSave(
            engine::error::ValidationFault::new(1310, vec![requested, current]),
        ));
    }
    Ok(())
}

impl<T> GenerationResponse<T> {
    /// 先验证世代再执行读取，防止旧请求读取新席位或登记行情访问。
    pub(super) fn read(
        requested: u64,
        current: u64,
        read: impl FnOnce() -> Result<T, SessionError>,
    ) -> Result<Self, SessionError> {
        require_generation(requested, current)?;
        let value = read()?;
        Ok(Self {
            generation: current.to_string(),
            value,
        })
    }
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

/// 控制回执表示 actor 已应用命令。业务拒绝与通道关闭分别返回。
#[derive(Debug)]
pub(super) enum SessionCommand {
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
        lease: u64,
        ordinal: u64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// 取不含 360 日历史的轻量运行快照，供高倍率跨日同步。
    RuntimeSnapshot { reply: oneshot::Sender<Snapshot> },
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
    #[cfg(test)]
    /// 读取权威节拍器的运行态、日界暂停偏好与实时测速采样。
    PacingStatus {
        reply: oneshot::Sender<PacingStatus>,
    },
    #[cfg(test)]
    /// 原子暂停、跑完当前自然日剩余时段并提交日界推进至下一自然日。
    CompleteAndAdvanceCivilDay {
        generation: u64,
        reply: oneshot::Sender<Result<CivilUpdate, SessionError>>,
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

/// 基线构造失败必须标明会话是否已完成替换。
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
