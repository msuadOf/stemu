//! 股票模拟游戏核心引擎 (engine crate)。
//!
//! 纯逻辑核心：游戏规则、市场模拟、订单簿撮合、账务。无 I/O、无副作用、无全局可变状态。
//! 状态全部可序列化 (serde)，供前端经 WASM、后端、Tauri 复用同一份实现。
//!
//! 工程铁律（见 AGENTS.md / docs/principles.md）：
//! - TDD：先写失败测试，再写实现。
//! - 防御式编程：可预期失败走 `Result`；不变量违反 panic + 上下文，绝不静默吞错。
//!
//! 详见 docs/architecture.md 与 docs/decisions/0002-engine-rust-wasm.md。

// 选择 LibOS 的宿主分配器；实际分配与释放直接链接对应的实现（Miri/Kani 验证环境回退标准分配器，生产构建零影响）。
#[cfg(not(any(miri, kani)))]
#[global_allocator]
static ALLOCATOR: libos::allocator::ProcessAllocator = libos::allocator::PROCESS_ALLOCATOR;

pub mod shared_history;
pub(crate) mod u64_decimal;

pub mod indicators;
pub mod money;
pub use money::{Money, MoneyError};

pub mod quantity;
pub use quantity::{CompactZhQuantity, QuantityError, Shares};

/// 中立费用域（B2：三分项共享概念，旧管线仅重导出）。
pub mod fees;
pub use fees::FeeComponents;

pub mod intraday_average;
pub use intraday_average::{
    calculate_intraday_average, calculate_intraday_average_curve,
    calculate_intraday_average_from_input, parse_turnover_cents, IntradayAverage,
    IntradayAverageError, IntradayAverageInput,
};

pub mod config;
pub use config::{ConfigError, GameConfig};

pub mod orderbook;
pub use orderbook::{AccountId, MatchResult, Order, OrderBook, OrderError, OrderId, Side, Trade};

pub mod strategy;
pub use strategy::{
    decide_data, BeliefInstitutionStrategy, HotParams, InstParams, Intent, LimitPrice, MarketView,
    MomentumStrategy, PositionView, RetailParams, RetailStyle, Rng, SelfView, StockView, Strategy,
    StrategyData, StrategyDecision, StrategyError, StrategyFactory, StrategyFamily, StrategyMode,
    StrategyParams, StrategyProfile, TargetPolicy, ZiNoiseStrategy,
};

pub mod error;
pub use error::{ymd_context, ValidationFault};

pub mod stock;
pub use stock::{StockCatalog, StockCatalogError, StockId, StockMeta};

pub mod account;
pub use account::{Account, AccountError, AccountKind, Position, StockCode};

pub mod behavior;
pub use behavior::{
    decide_retail_position, decide_retail_position_with_experience, BehaviorMarketObservation,
    DecisionReason, PositionAction, PositionDecision,
};

pub mod experience;
pub use experience::{
    ExperienceError, RetailExperienceState, RetailStockExperience, MAX_UNHELD_WATCHLIST_STOCKS,
    POST_EXIT_COOLDOWN_MINUTES,
};

pub mod market;
pub use market::{Market, MarketError};

pub mod compute;
pub use compute::{
    create_backend, ComputeBackend, ComputeContext, ComputeError, ComputeInitError, ComputeMode,
    ComputeWork, CpuBackend,
};

// 引擎内部沿用模块路径；宿主直接依赖 LibOS，不经引擎重导出底座 ABI。
pub(crate) use libos::clock;
#[cfg(feature = "verification-harness")]
pub(crate) use libos::thread_facade;

pub mod verification_evidence;

pub mod session;
// 同进程模拟使用根路径，内部模块调整不改变调用方的类型和借用关系。
pub use session::authority::PacingStatus;
pub use session::baseline::CapturedBaseline;
pub use session::debug_snapshot::{
    AccountDebugView, BeliefDebugView, MarketDebugSnapshot, PositionDebugView, StrategyDebugState,
};
pub use session::order_preview::{DailyPriceLimits, OrderPreview, OrderPreviewError};
pub use session::protocol::{
    CivilBoundary, CivilUpdate, ContinuousPoint, FrozenAsset, NativeTickBatch, NativeTrade,
    NativeTradeTime, OrderVenue, PausePreferences, PlayerRuntime, PlayerWorkingOrder,
    ProtocolSession, SaveCandidateKey, TickFrame, RECENT_PLAYER_TRADES_LIMIT,
};
pub use session::runner::{RequestedSpeed, WakePlan};
pub use session::simulation::{
    MarketCommit, MarketParticipant, MarketStatus, PlayerInput, Simulation, SimulationError,
};
pub use session::{
    InputReceipt, PersonalTradeConfirmation, PersonalTradeHistoryPage, PersonalTradeHistoryRequest,
    PlayerTradeLeg, ProcessedInputs,
};

pub use session::{
    decode_save_slot, AccountSnap, AuctionOrderSnap, BetweenKindDistribution, DailyCandle,
    DailyTradeStats, Event, FloatAllocation, GameSession, IngressReceiptCursors, MarketSnap,
    NpcAttentionState, NpcSetup, PositionSnap, ReceiptBearingIntent, RejectionReason,
    SaveDecodeLimits, SaveSlot, SavedEnvelopeKey, SavedFeeComponents, SavedJournalRank,
    SavedLiveEnvelope, SavedReceiptLocalKey, SavedReceiptSource, SavedReceiptTransition,
    DayTickTiming, SavedRetailReceiptIdentity, SavedRuntimeState, SecurityCategory, SessionError,
    SessionSetup, SnapshotDayTiming,
    SharedSessionIngress, Snapshot, SplitMix64, StockExchange, StockSpec, TradingPhase,
    WithinKindDistribution, MAX_SAVE_DECODE_BYTES, SIMULATION_POLICY_ID,
};

pub mod diagnostics;
pub use diagnostics::NpcDecisionDiagnostics;
#[cfg(feature = "simulation-diagnostics")]
pub use diagnostics::{
    run_combined_diagnostics, CombinedCausalRunReport, CombinedDiagnosticsReport,
    CombinedRunSource, NpcDecisionTraceRecord, MAX_NPC_DECISION_TRACE_RECORDS,
};
pub use diagnostics::{
    run_price_volume_baseline, BaselineError, DistributionSummary, ExtremeSeedCase,
    ParticipantExecutionRunReport, PriceVolumeBaselineReport, PriceVolumeRunReport,
    StockEnsembleReport, StockPriceVolumeReport,
};

pub mod observation;
pub use observation::{
    build_account_risk_observation, build_equal_weight_market_observation,
    build_market_minute_closes, build_price_path_observation, completed_market_minute_count,
    AccountRiskObservation, CompletedDayClose, EqualWeightMarketObservation, HorizonReturn,
    MarketMinuteClose, MarketTickPrice, ObservationError, PositionRiskObservation,
    PricePathObservation, PriorRangeObservation, RiskPositionInput, GAME_INTRADAY_MINUTES_PER_DAY,
};

pub mod plans;
pub use plans::{
    OpinionSource, PauseReason, PlanBook, PlanEntry, PlanError, PlanEvent, PlanId, PlanOpen,
    PlanOpinion, PlanOrigin, PlanPolicy, PlanRevision, PlanStatus, PlanTarget, ResumeReason,
    ReviewConditions, RevisionReason, RevisionRecord, TerminationReason, TradingPlan, Urgency,
};

pub mod calendar;
pub use calendar::{
    CivilDate, CivilDateError, CivilInstant, DayStatus, TradingCalendar, TradingDayOrdinal,
    Weekday, YearCoverageLabel,
};

pub mod accounting;
pub use accounting::{
    AccountChart, AccountingAmount, AccountingError, AccountingPeriod, Books, BusinessEventId,
    CashFlowClass, Journal, JournalEntry, Ledger, LedgerAccountId, PeriodStatus,
};

pub mod company;

/// 宽基 ETF、做市商与平准基金（国家队）纯逻辑模块。
pub mod etf;
pub use etf::{
    EtfConstituentWeight, EtfMarketConfig, EtfMarketMakerState, EtfMarketView,
    StabilizationFundConfig, StabilizationFundView, StabilizationInventoryPolicy,
    StabilizationMode, StabilizationPreset, StabilizationState,
};

/// 新局可选功能支持声明（宿主初始化时交给前端，用于禁用未支持的设置）。
pub mod features;
pub mod information;
pub mod setup_schema;

/// std-thread 所有权转移模型运行时原语（身份/实体/事实/批次协议类型，批 1 类型先行）。
pub mod runtime;

pub use runtime::mirror_origin::{RuntimeMirrorDayEndStage, RuntimeMirrorOrigin};
pub use runtime::sync_policy::RuntimeSyncPolicy;
