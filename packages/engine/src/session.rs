//! 编排层（ADR-0005 §5 GameSession）：把 money/config/orderbook/account/market/strategy
//! 串成每 tick 完整循环，产出快照 + 带序号增量事件流。种子化确定性 RNG。
//!
//! 设计见 docs/superpowers/specs/2026-06-29-session-design.md。
//! 纯逻辑、无 I/O、无全局可变状态（联机预留：实例即隔离）。

/// 每只股票的日 K 行情历史与累计成交日数。
pub type RuntimeDailyHistory = (Vec<(i64, i64, i64, i64, u64)>, u64);

type RuntimeMirrorUndo = (BTreeMap<StockId, std::sync::Arc<DeskBookMirror>>, Vec<u64>);

mod account_book;
mod account_paged_map;
mod attention;
mod candles;
#[cfg(feature = "simulation-diagnostics")]
mod causal;
mod civil_cash_distributions;
mod civil_clock;
#[cfg(all(test, libos_native))]
mod civil_due_horizon_runtime_tests;
mod civil_information;
#[cfg(all(test, libos_native))]
mod civil_information_runtime_tests;
mod civil_rights_ex;
#[cfg(all(test, libos_native))]
mod civil_runtime_ceiling_tests;
mod company_assembly;
mod etf_controller;
mod stock_identity_view;
pub use stock_identity_view::StockIdentityEntry;
mod company_catalog_fault;
pub use company_catalog_fault::company_catalog_fault;
mod company_catalog_view;
mod company_facts;
pub use company_catalog_view::{CompanyCatalogEntry, CompanyCatalogViewError};
mod company_capability_views;
#[cfg(test)]
mod company_capability_views_tests;
mod owner_rights_views;
pub use owner_rights_views::{
    OwnerEntitlementDetail, OwnerQueuedSubscriptionView, OwnerRightsOfferingView,
    OwnerSettledSubscriptionView,
};
#[cfg(test)]
mod company_closing_tests;
mod company_commands_types;
mod company_correction_restore;
mod company_corrections;
mod company_groups;
mod correction_commands_types;
pub use company_correction_restore::{
    ReportCorrectionRestoreError, ReportCorrectionRestoreViolation,
};
pub use company_corrections::{ReportCorrectionEpoch, ReportCorrectionError};
pub use correction_commands_types::{
    CompanyReportCorrection, CompletedReportCorrection, ReportCorrectionStatus,
};
mod administrative_mirror;
mod capital_approval_context;
mod capital_command_candidates;
#[cfg(test)]
mod company_corrections_tests;
pub use administrative_mirror::CivilInformationError;
mod company_command_candidates;
mod player_company_command_candidates;
mod player_company_commands;
mod rights_subscription_command;
pub use rights_subscription_command::{RightsSubscriptionError, RightsSubscriptionReceipt};
mod stock_distribution_command_candidate;
pub use company_commands_types::{PlayerCompanyProposal, PlayerProposalKind};
pub use player_company_commands::{PlayerCompanyCommandError, PlayerCompanyCommandReceipt};
mod company_read_views;
mod company_state;
pub use company_state::SavedSessionCompanies;
use company_state::SessionCompanies;
mod company_capital_restore;
#[cfg(test)]
mod error_transport_tests;
mod report_correction_day_end;
pub use report_correction_day_end::ReportCorrectionDayEndError;
mod continuous_cancellation;
mod corporate_actions;
mod ordinary_tax_day_end;
pub use ordinary_tax_day_end::OrdinaryTaxDayEndError;
mod issuer_repurchase_approval;
mod issuer_repurchase_execution;
#[cfg(all(test, libos_native))]
mod issuer_repurchase_execution_tests;
pub use issuer_repurchase_approval::{RepurchaseApprovalError, RepurchaseApprovalReceipt};
mod decision_chain;
#[cfg(all(test, libos_native))]
mod issuer_repurchase_approval_tests;
#[cfg(feature = "simulation-diagnostics")]
pub(crate) use decision_chain::{plan_trace_state, plan_trace_states};
mod deferred_drop;
use crate::u64_decimal;
pub use deferred_drop::defer as defer_destruction;
use deferred_drop::defer_swap;
#[doc(hidden)]
pub use deferred_drop::host_deferred_count as deferred_destruction_count;
#[doc(hidden)]
pub use deferred_drop::host_deferred_degradation as deferred_destruction_degradation;
pub use deferred_drop::DeferredDropDegradation;
mod disclosures;
mod envelope_projection;
pub(crate) mod exchange_calendar_model;
mod execution;
mod intraday_disclosures;
pub(crate) mod market_calendar_context;
mod market_calendar_live;
pub(crate) use market_calendar_live::{calendar_clock_input, calendar_clock_input_with_day_start};
mod failure;
mod hash;
mod history_reads;
/// B2 件 5：市场历史查询面（保留历史分页/当日分钟K/日内均价）。
mod market_history_query;
/// B2 件 5：个人成交确认（交割单）——事实派生域（驱动器侧 receipt
/// 派生入口 pub(crate)）。
pub(crate) mod personal_trade_history;
mod shared_ingress;
pub use shared_ingress::{InputReceipt, ProcessedInputs, SharedSessionIngress};
mod shutdown;
pub use shutdown::SessionShutdownReport;
#[cfg(feature = "verification-harness")]
mod verify_metrics;
#[cfg(feature = "verification-harness")]
pub use deferred_drop::{drain as verification_drain, DrainFailure};
#[cfg(feature = "verification-harness")]
pub use verify_metrics::records as verification_job_records;
#[cfg(feature = "verification-harness")]
pub use verify_metrics::snapshot as verification_metrics_snapshot;
#[cfg(feature = "verification-harness")]
pub use verify_metrics::{JobKind, JobRecord, TraceInvalid, VerifySnapshot};

/// 仅诊断构建记录 actor producer 的完整 lifetime；普通构建为零大小空操作。
/// P2②：私有字段防止绕过工厂构造（无登记构造 + Drop 递减会破坏 drain 前提：
/// 1→0 隐藏活 producer，0→MAX 静默回绕）。只有 [`verification_actor_guard`] 能构造。
#[doc(hidden)]
pub struct VerificationActorGuard(());
#[doc(hidden)]
#[inline(always)]
pub fn verification_actor_guard() -> VerificationActorGuard {
    #[cfg(feature = "verification-harness")]
    verify_metrics::METRICS
        .actor_producers
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    VerificationActorGuard(())
}
impl Drop for VerificationActorGuard {
    #[inline(always)]
    fn drop(&mut self) {
        #[cfg(feature = "verification-harness")]
        verify_metrics::METRICS.producer_exit();
    }
}
pub mod authority;
#[cfg(feature = "verification-harness")]
pub mod authority_contract;
pub mod baseline;
pub mod debug_snapshot;
pub mod simulation;
pub mod checkpoint;
pub(crate) mod information_anchor;
mod initial_allocation;
mod simple_opening;
mod institutional_behavior;
mod market_monitor;
mod memberships;
#[cfg(test)]
mod memberships_tests;
mod minimal_snapshot;
mod observation_clock;
pub mod order_preview;
mod persistence;
pub mod pipeline;
mod plan_chain_candidates;
mod plan_continuation_domain;
mod plan_execution;
#[cfg(all(test, libos_native))]
mod plan_identity_runtime_tests;
mod player_candidates;
pub mod protocol;
pub mod publication;
pub mod replacement;
pub mod runner;
mod self_views;
mod simple_preferences;
pub use simple_preferences::SimplePreferencesError;
#[cfg(test)]
mod simple_preferences_tests;
mod snapshot;
mod views;
pub use crate::stock::StockId;
pub use failure::StepFatal;
pub use hash::StateHash;
pub use history_reads::HistoricalStockData;
// B3 远程登录批次：市场成员关系面（OpaqueSubjectId 鉴权主体→玩家账户）。
/// 公司行为 spine 容器与 B4e 最小税务查询视图；不包含日终或命令接线。
pub use corporate_actions::{
    AccountDividendTaxStatusView, AccountStockDividendTaxStatus, DividendTaxOutstandingView,
    DividendTaxStatus, FlatWithholdingReceipt, QueuedRightsSubscription,
    RejectedRightsSubscription, SessionCorporateActions, SessionCorporateActionsError,
    TaxpayerIdentity,
};
pub use initial_allocation::{
    InitialAllocation, InitialAllocationCategory, InitialAllocationKind, InitialStockAllocation,
};
pub use market_history_query::{
    CurrentMinuteHistoryPhase, CurrentMinuteHistoryRequest, CurrentMinuteHistoryResponse,
    MarketHistoryAvailability, MarketHistoryEntry, MarketHistoryPage, MarketHistoryRequest,
};
pub use market_monitor::{
    MarketMonitorAccountKind, MarketMonitorCategoryStats, MarketMonitorPhase,
    MarketMonitorPositionBucket, MarketMonitorSnapshot, MarketMonitorStockStats,
};
pub use memberships::{
    AdmissionFunding, MarketMembership, MarketMembershipState, MembershipError, OpaqueSubjectId,
};
pub use personal_trade_history::{PersonalTradeConfirmation, PlayerTradeLeg};
pub use personal_trade_history::{
    PersonalTradeHistoryPage, PersonalTradeHistoryRequest, TradeHistoryReceiptCursor,
};
#[cfg(all(test, libos_native))]
mod calendar_final_boundary_tests;
#[cfg(test)]
mod continuous_cancellation_tests;
#[cfg(test)]
mod day_boundary_kline_tests;
#[cfg(test)]
mod default_new_runtime_topology_tests;
#[cfg(test)]
mod envelope_projection_hydration_tests;
#[cfg(test)]
mod envelope_projection_tests;
#[cfg(test)]
mod failure_tests;
#[cfg(all(test, libos_native))]
mod minute_mirror_identity_tests;
#[cfg(test)]
mod restore_runtime_topology_tests;
mod runtime_handover;
mod runtime_mirror;
#[cfg(all(test, libos_native))]
mod runtime_sync_boundary_tests;
#[cfg(all(test, libos_native))]
mod runtime_sync_consumption_tests;
#[cfg(all(test, libos_native))]
mod runtime_sync_handover_tests;
#[cfg(all(test, libos_native))]
mod runtime_sync_tests;
pub(crate) use runtime_mirror::{PreparedRuntimeMirror, SharedRuntimePersonal};
#[cfg(all(test, libos_native))]
pub(crate) mod calendar_entry_cache_tests;
#[cfg(test)]
mod hash_contract_tests;
#[cfg(test)]
mod plan_chain_candidates_tests;
#[cfg(test)]
mod plan_root_quota_tests;
#[cfg(test)]
mod plan_root_quota_wave_tests;
#[cfg(test)]
mod player_candidates_tests;
#[cfg(test)]
mod reconciliation_plan_phase_tests;
#[cfg(test)]
mod reconciliation_plan_tests;
pub(crate) mod retail_lifecycle;
#[cfg(all(test, not(feature = "simulation-diagnostics"), libos_native))]
mod retail_lifecycle_tests;
#[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
mod runtime_diagnostics_tests;
mod runtime_progress;

use account_paged_map::AccountPagedMap;
use attention::NpcAttentionScheduler;
use candles::{
    generate_preset_daily_candles, stock_code_hash, DailyCandleHistory, SessionCandleBook,
};
use civil_clock::{default_civil_start_date, session_calendar_exchange};
use decision_chain::personal_state::BeliefParticipantState;
use persistence::{validate_save_slot, validate_saved_order_state};

pub use attention::NpcAttentionState;
pub(crate) mod notices;
pub use civil_clock::{CivilClock, CivilClockError, CivilClockSave, CivilDayEndReport, CivilPhase};
pub use company_groups::{GroupHolding, GroupStructure};
pub(crate) use decision_chain::retail_analysis::{RetailAnalysisCtx, RetailStrategyInstance};
pub use decision_chain::{BeliefDebugSummary, DecisionChainDiagnostics};
pub(crate) use pipeline::npc_decisions::npc_rng_seed;
// D3a-2c 件2/3：组线程组装/直调的承载类型（AccountBook 投影 + 时间映射）。
pub(crate) use account_book::AccountBook;
pub(crate) use observation_clock::intraday_observation_second;
// D3a-2c 件2/3：组线程直调 observe 的类型面（决策链深移植——方向 A；
// crate 内可见——runtime 组线程组装/直调）。
pub(crate) use decision_chain::{
    buy_allocation_request, decide_plan_quote, exposed_stocks_shared,
    next_routable_sell_qty_for_urgency, open_position_action, DecisionChainObservation,
    InstitutionDecisionRoot, OpenPositionAssessment, OpenPositionPolicy, PlanLifecycleAction,
    PlanPersonalState, PlanQuoteInputs, RootReadContext,
};
// D3b 件 4：组线程复审宿主的共享类型面（trait+行为结构——两宿主实现
// 同一 trait，行为不得分叉）。
pub(crate) use institutional_behavior::assess_institution_behavior;
pub(crate) use institutional_behavior::InstitutionBehavior;
// 转发 decision_chain 的 re-export（组线程经 crate::session 使用）。
pub(crate) use decision_chain::{ratio_to_bp, PlanLifecycleReview, PlanReviewHost};
// D5 #2：组线程 attention evaluate 共用面（signal 概率+observe 门+wait
/// 采样——旧管线 evaluate_candidate_with_signal 同式，字段不得分叉）。
pub(crate) use attention::{
    attention_candidate_is_observation, maximum_observation_probability, sample_attention_wait,
    AttentionSignals,
};
#[cfg(test)]
pub(crate) use attention::market_attention_signal;
pub use disclosures::{
    disclosure_phase_observer, DayEndDisclosureCtx, DayEndDisclosures, DisclosureDispatch,
    DisclosureError,
};
pub use minimal_snapshot::{SaveAccountSnap, SaveMarketSnap, SaveSnapshot};
pub use notices::NpcInformationCadence;
pub use persistence::{
    decode_save_slot, SaveDecodeLimits, SavedEnvelopeKey, SavedFeeComponents, SavedJournalRank,
    SavedLiveEnvelope, SavedReceiptLocalKey, SavedReceiptSource, SavedReceiptTransition,
    SavedRetailReceiptIdentity, SavedRuntimeState, MAX_SAVE_DECODE_BYTES, SIMULATION_POLICY_ID,
};
pub use plan_execution::{
    PlanExecutionDisposition, PlanExecutionError, PlanExecutionReport, PlanExecutionRequest,
};
pub use snapshot::{AccountSnap, MarketSnap, PositionSnap, Snapshot};

use crate::account::{Account, AccountError, AccountKind, StockCode};
#[cfg(test)]
use crate::behavior::BehaviorMarketObservation;
use crate::behavior::PositionDecision;
use crate::calendar::{CivilDate, CivilInstant, DayStatus, TradingCalendar};
use crate::company::CompanyId;
pub(crate) use crate::config::{buy_order_reservation, fee_delta};
use crate::config::{ConfigError, GameConfig};
use crate::error::ValidationFault;
use crate::experience::{ExperienceError, RetailExperienceState};
use crate::information::PublicationId;
use crate::market::{Market, MarketError};
use crate::money::{Money, MoneyError};
#[cfg(test)]
use crate::observation::{
    build_account_risk_observation, build_equal_weight_market_observation, AccountRiskObservation,
    RiskPositionInput,
};
use crate::observation::{
    build_price_path_observation, completed_market_minute_count, CompletedDayClose,
    MarketMinuteClose, ObservationError, PricePathObservation, GAME_INTRADAY_MINUTES_PER_DAY,
};
use crate::orderbook::{AccountId, Order, OrderError, OrderId, Side};
use crate::stock::StockCatalog;
use crate::strategy::Rng;
use crate::strategy::{
    Intent, LimitPrice, MarketView, StockView, StrategyError, StrategyFactory, StrategyParams,
    StrategyProfile,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use thiserror::Error;

// 机构母单在没有新目标修订时，最多跨越一个标准交易日。
// 日终所有剩余子单和计划都会失效，绝不跨日沿用旧观点。

/// SplitMix64：确定性 PRNG。种子化、可重放（同种子同序列）。
#[derive(Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }
    /// 流状态读面（D5 #2 组内 evaluate 续传写回——与 session rng_state
    /// 同源投影，字段不得分叉）。
    pub fn state(&self) -> u64 {
        self.state
    }
    /// 标准 SplitMix64 算法（常量固定，确定性依赖）。
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
}

impl Rng for SplitMix64 {
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
    fn next_range_u32(&mut self, lo: u32, hi: u32) -> u32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u64() as u32 % (hi - lo))
    }
}

/// 意图被拒原因（预校验/涨跌停/未知股票）。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, ts_rs::TS)]
pub enum RejectionReason {
    /// 证券所属交易所当日休市。
    ExchangeClosed,
    /// 买入资金不足（成交额+佣金 > 现金）。
    InsufficientCash,
    /// 卖出超卖（qty > 可卖持仓）。
    InsufficientShares,
    /// 下单价超涨跌停范围。
    LimitExceeded,
    /// 连续竞价限价申报超出“基准价 102%/98% 或上下十个最小价位孰宽”的价格笼子。
    PriceCageExceeded,
    /// 意图指向不存在的股票代码。
    UnknownStock,
    /// 集合竞价只接受限价委托，市价单无法确定保护价格。
    AuctionLimitOrderRequired,
    /// 当前处于集合竞价不可撤单时段（A 股 09:20 后）。
    AuctionOrderNotCancelable,
    /// 09:25–09:30 为开盘结果处理时段，不接受新申报。
    AuctionOrderEntryClosed,
    /// 委托数量不符合 A 股竞价交易单位或单笔上限。
    InvalidQuantity,
    /// 连续竞价撤单所指订单不存在。
    OrderNotFound,
    /// 委托已经全部成交，簿上没有可撤销的剩余数量。
    OrderAlreadyFilled,
    /// 只能撤销属于自己的委托。
    NotOrderOwner,
}

#[cfg(test)]
#[test]
fn export_bindings_rejection_reason_only() {
    use ts_rs::TS;
    RejectionReason::export(&ts_rs::Config::from_env())
        .expect("RejectionReason 必须由真实 ts-rs 导出");
}

/// 当前交易阶段。`ticks_per_day` 包含集合竞价与连续竞价。
#[derive(
    Copy, Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS,
)]
pub enum TradingPhase {
    CallAuction,
    /// 开盘集合竞价已于 09:25 结束，09:25–09:30 不接受申报也不连续撮合。
    PreOpen,
    /// 14:57–15:00 收盘集合竞价：接受限价申报、交易主机不接受撤单，并在日终一次撮合。
    ClosingAuction,
    #[default]
    Continuous,
}

/// 开盘清算前仍有效的一笔委托，filled 为本次清算实际成交股数。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct OpeningOrder {
    pub account: Option<AccountId>,
    pub side: Side,
    pub limit: Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub qty: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub filled: u64,
    pub category: String,
    pub motive: String,
}

/// 清算前有效限价单按参考价、开盘价分别累计的可参与数量（股），不代表实际成交。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct OpeningBook {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub orders: Option<Vec<OpeningOrder>>,
    pub reference: Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub buy_at_reference: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub sell_at_reference: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub buy_at_open: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub sell_at_open: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub largest_buy_at_open: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub largest_sell_at_open: u64,
}

impl OpeningBook {
    pub(crate) fn capture(
        reference: Money,
        open: Option<Money>,
        orders: impl Iterator<Item = (Side, Money, u64)>,
    ) -> Self {
        let mut book = Self {
            reference,
            ..Self::default()
        };
        for (side, limit, qty) in orders {
            match side {
                Side::Buy => {
                    if limit >= reference {
                        book.buy_at_reference += qty;
                    }
                    if open.is_some_and(|price| limit >= price) {
                        book.buy_at_open += qty;
                        book.largest_buy_at_open = book.largest_buy_at_open.max(qty);
                    }
                }
                Side::Sell => {
                    if limit <= reference {
                        book.sell_at_reference += qty;
                    }
                    if open.is_some_and(|price| limit <= price) {
                        book.sell_at_open += qty;
                        book.largest_sell_at_open = book.largest_sell_at_open.max(qty);
                    }
                }
            }
        }
        book
    }
}

/// 增量事件（带单调 seq）。非错误类型：运行期失败（意图被拒/结算失败/V 失败）
/// 进事件流供前端呈现，不中断 tick 循环（铁律二：显式可见，不静默丢弃）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum Event {
    /// 成交：code 来自路由（orderbook.Trade 无 code 字段）——maker=卖腿/
    /// taker=买腿（ADR-0042 腿方向语义，2026-10-16）。
    Trade {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        code: StockId,
        price: Money,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        qty: u64,
        maker: AccountId,
        taker: AccountId,
    },
    /// 集合竞价每 tick 的虚拟撮合结果；没有交叉时价格为 None、量为 0。
    AuctionTick {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        tick: u64,
        /// `CallAuction`（开盘）或 `ClosingAuction`（收盘）；消费者不得按事件名猜测时段。
        phase: TradingPhase,
        code: StockId,
        indicative_price: Option<Money>,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        matched_volume: u64,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        imbalance: u64,
    },
    /// 集合竞价结束并一次性按唯一清算价撮合。
    AuctionCompleted {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        tick: u64,
        /// 完成这一笔集合竞价的交易阶段。
        phase: TradingPhase,
        code: StockId,
        clearing_price: Option<Money>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        opening_book: Option<OpeningBook>,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        matched_volume: u64,
    },
    /// 价格 tick：每 tick 末记录最新价。
    PriceTick {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        /// 权威游戏世界 tick；宿主压缩事件后仍可恢复交易分钟位置。
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        tick: u64,
        code: StockId,
        last_price: Money,
        /// Rust 聚合的权威当日日 K；宿主只同步，不再自行重算 OHLCV。
        daily_candle: DailyCandle,
        /// 当前买盘前五档（价高到低），数量仍以股为引擎单位。
        #[serde(with = "js_safe_depth")]
        #[ts(type = "Array<[Money, number]>")]
        bids: Vec<(Money, u64)>,
        /// 当前卖盘前五档（价低到高）。
        #[serde(with = "js_safe_depth")]
        #[ts(type = "Array<[Money, number]>")]
        asks: Vec<(Money, u64)>,
    },
    /// 日界：到 ticks_per_day 触发，day 自增。
    DayBoundary {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        day: u32,
        /// 刚刚收盘的每股日 K，供增量客户端提交历史而无需拉取 360 日全量快照。
        closed_daily_candles: BTreeMap<StockId, DailyCandle>,
    },
    /// 权威自然日已完成日结并前进；休市日同样产生，不能由交易事件替代。
    CivilDateAdvanced {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        settled_date: CivilDate,
        next_date: CivilDate,
        next_status: DayStatus,
    },
    /// 已成功写入不可变公开信息库的一条公司披露；不含总账或 NPC 私有信息。
    CompanyDisclosurePublished {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        publication_id: PublicationId,
        company: CompanyId,
        published_at: CivilInstant,
        kind: CompanyDisclosureKind,
    },
    /// 意图被拒（资金/持仓/涨跌停/未知股票）。
    IntentRejected {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        account: AccountId,
        code: StockId,
        reason: RejectionReason,
    },
    /// 结算失败（账户侧异常，透传 AccountError 文案）。
    SettlementError {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        account: AccountId,
        code: StockId,
        reason: String,
    },

    /// 连续竞价委托已撤销，冻结资金或股份随即释放。
    OrderCanceled {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        account: AccountId,
        code: StockId,
        id: OrderId,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        remaining_qty: u64,
    },
    /// 限价委托有未成交余量进入连续竞价订单簿。
    OrderAccepted {
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        seq: u64,
        account: AccountId,
        code: StockId,
        id: OrderId,
        side: Side,
        price: Money,
        #[serde(with = "crate::orderbook::js_safe_u64")]
        #[ts(type = "number")]
        remaining_qty: u64,
    },
}

impl Event {
    /// 返回所有事件共有的单调序号，避免跨宿主重复维护易漏分支的匹配逻辑。
    pub fn seq(&self) -> u64 {
        match self {
            Self::Trade { seq, .. }
            | Self::AuctionTick { seq, .. }
            | Self::AuctionCompleted { seq, .. }
            | Self::PriceTick { seq, .. }
            | Self::DayBoundary { seq, .. }
            | Self::CivilDateAdvanced { seq, .. }
            | Self::CompanyDisclosurePublished { seq, .. }
            | Self::IntentRejected { seq, .. }
            | Self::SettlementError { seq, .. }
            | Self::OrderCanceled { seq, .. }
            | Self::OrderAccepted { seq, .. } => *seq,
        }
    }
}

/// 不可变公开信息库中一条披露的公开类别与报告版本标识。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum CompanyDisclosureKind {
    Report { report_revision: u32 },
    Announcement,
}

/// 单个交易日的 OHLCV。价格全部为分，time 是该公历日 UTC 零点的 Unix 秒日期标签，
/// 不是 Asia/Shanghai 的真实开盘时刻。虚拟前史和真实撮合日使用相同日期口径。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS)]
pub struct DailyCandle {
    pub time: i64,
    pub open: Money,
    pub high: Money,
    pub low: Money,
    pub close: Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub volume: u64,
    /// 真实撮合产生的当日累计成交额与成交笔数。预置的合成历史没有逐笔来源，
    /// 因而显式为 `None`，不能伪装成可对账的真实统计。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_stats: Option<DailyTradeStats>,
}

/// 单个交易日由逐笔成交严格累计的统计。成交额以分为单位，并以十进制字符串
/// 跨 JSON 边界，避免超过 JavaScript 安全整数后丢失精度。
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct DailyTradeStats {
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub turnover_cents: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub trade_count: u64,
}

/// 单交易日 tick 步长与竞价窗口配置（支持游戏内预约，次交易日生效）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct DayTickTiming {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub ticks_per_day: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub auction_ticks: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub closing_auction_ticks: u64,
}

/// 快照携带的当前交易日 tick 布局与次日预约状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SnapshotDayTiming {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub day_start_tick: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub ticks_per_day: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub auction_ticks: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub closing_auction_ticks: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_next_day: Option<DayTickTiming>,
}

/// 存档槽：保存权威市场、账户、集合竞价及连续竞价未成交委托。
/// 前端分时采样属于派生 UI 数据，不进入权威存档；日 K 由 engine 持久化。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct SaveSlot {
    /// 市场成员关系（B3 远程登录）：认证主体 → 玩家账户与入场资金事实。
    /// 必填——缺失该字段的 JSON 不是当前 schema 的合法存档（单人本地局
    /// 携带 local-owner 成员），恢复侧按 fault2020 域校验。
    pub market_memberships: MarketMembershipState,
    /// Escrow 并行 tick 的权威运行时状态。TypeScript 形状由 Web 严格存档
    /// parser 共同维护，避免把策略私有结构扩成通用宿主命令。
    #[ts(type = "import(\"../../save/schema/runtime-state\").SavedRuntimeState")]
    pub runtime_state: SavedRuntimeState,
    /// D5：desk 镜像档标记（runtime 形态的在场委托=desk 事实重建——
    /// restore 侧旧簿装载跳过，desk 种子自 ledger 恢复；旧档缺省
    /// false 走旧簿重建）。
    #[serde(default)]
    pub desk_mirrored_resting: bool,
    #[serde(deserialize_with = "deserialize_saved_setup")]
    pub setup: SessionSetup,
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub seed: u64,
    pub snapshot: SaveSnapshot,
    /// Last committed civil Session fact index at the saved tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub session_event_index: Option<u64>,
    /// 日内存档恢复集合竞价所需的完整委托队列。
    /// 连续竞价未成交委托。
    pub resting_orders: BTreeMap<StockId, Vec<Order>>,
    /// 每股下一时间序。撤单和日界清簿不重置，不能从现存挂单推算。
    /// 十进制字符串保留完整 u64 游标，不受 JSON number 精度限制。
    #[serde(with = "book_sequence_map")]
    #[ts(type = "Record<string, string>")]
    pub book_next_sequences: BTreeMap<StockId, u64>,
    /// 已全部成交的委托身份。撤旧单时据此区分已成交与未知/已撤，跨 tick 保留。
    pub filled_orders: BTreeMap<StockId, Vec<FilledOrderSnap>>,
    /// 策略观察所需的短价格窗口。它会影响下一 tick 的决策，因此属于权威状态。
    pub price_history: BTreeMap<StockId, Vec<Money>>,
    /// 当前交易日的标准交易分钟收盘快照。它会影响后续策略，因此属于权威状态；
    /// 到日界后清空，跨日窗口读取已经完成的日 K。
    pub market_minute_closes: BTreeMap<StockId, Vec<MarketMinuteClose>>,
    /// 当日分钟K桶（B2：desk 权威投影镜像——save/restore 链与 desk
    /// `DeskMarketSeed` 续接；与 `market_minute_closes` 语义分离——本面
    /// 只含真实成交，零成交分钟不占位）。
    pub market_minute_bars: BTreeMap<StockId, Vec<crate::runtime::MinuteBarFact>>,
    /// 个人确认日志（B2 件 5：按账户展开——wire 形态平铺 Vec）。
    pub personal_trade_confirmations: BTreeMap<AccountId, Vec<PersonalTradeConfirmation>>,
    /// 回执水位（B2 件 5 派生域游标——持久续号）。
    #[serde(default)]
    pub receipt_watermark: u64,
    /// 日结后的开市状态索引；历史行情只保留日 K，不保留已结束日的分钟桶。
    /// serde 按值（`Arc` 为进程内共享形态）。
    pub retained_market_days: Vec<crate::runtime::publication::SharedRetainedDay>,
    /// 当前随机数生成器状态；用十进制字符串避免 JavaScript 丢失 u64 精度。
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub rng_state: u64,
    /// 每个 NPC 的权威注意力调度状态。独立随机流保证观察节奏可存档、可重放。
    pub npc_attention: BTreeMap<AccountId, NpcAttentionState>,
    /// 每个自然人散户由真实成交与观察形成的权威经历；机构、游资和玩家不得出现在此表。
    pub retail_experience: BTreeMap<AccountId, RetailExperienceState>,
    /// D5 attention 公开可见性门禁：desk 簿权威的瞬态镜像（runtime
    /// install 段每拍刷新；不入档不入 hash——snapshot 公开投影/玩家
    /// 在途/预留读面的源。旧管线读面（session markets 簿）在 runtime
    /// 下恒空，公开面（A 股竞价隐藏/截点揭示）自此承载。
    /// NPC 连续竞价普通限价单的可恢复主动撤单时间。
    pub npc_order_lifecycles: Vec<NpcOrderLifecycle>,
    /// 已被宿主确认入队、尚未在下一 tick 路由的玩家意图。
    pub pending_player: Vec<ReceiptBearingIntent>,
    /// 上一已提交版本生成、等待下一市场 tick 受理的 NPC 请求；日界处尚未生成。
    pub ingress_receipt_cursors: IngressReceiptCursors,
    /// 保持订单 id/到达序继续单调递增。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub next_order_id: u64,
    /// 自然日经营时钟权威状态；完整存档携带冻结的日历政策。
    pub civil_clock: CivilClockSave,
    /// ── 权威状态连续性（完整存档）：公司域与个体决策链权威状态。全部必填；缺失任一字段
    ///    的 JSON 不是当前 schema 的合法存档，走通用校验拒绝。──
    /// 唯一公司运行事实，外部 tag 与 setup 模式严格勾稽，无旧并列字段迁移。
    #[ts(type = "import(\"../../save/schema/company/state\").SavedSessionCompanies")]
    pub company_state: SavedSessionCompanies,
    /// 已完成更正的最少事实；pending 请求仅在内存，不进入存档。
    #[serde(deserialize_with = "correction_commands_types::strict_completed")]
    #[ts(
        type = "Record<string, import(\"../../host/report-corrections\").CompletedReportCorrectionInput>"
    )]
    pub report_correction_operations: BTreeMap<String, CompletedReportCorrection>,
    /// 公开信息库（报告 + 公告；恢复走 from_parts 逐条重验）。
    #[ts(skip)]
    pub public_library: crate::information::PublicLibrary,
    /// 披露派发游标（published_through / announced_through）。
    #[ts(skip)]
    pub disclosures: DisclosureDispatch,
    /// 跨日个人交易计划簿（(账户,股票) 索引恢复时重建并校验）。
    pub plans: crate::plans::PlanBook,
    pub urgency_policy: crate::plans::UrgencyPolicy,
    /// 信念机构账户的个人信息集（只存公布 id 引用与获知时点）。
    #[ts(skip)]
    pub information_states: BTreeMap<AccountId, crate::information::NpcInformationState>,
    /// 信念机构账户的信念簿（含一次性抽定的个人假设）。
    #[ts(skip)]
    pub belief_books: BTreeMap<AccountId, crate::strategy::BeliefBook>,
    /// 信念机构账户的个人关注列表。
    pub watchlists: BTreeMap<AccountId, crate::experience::PersonalWatchlist>,
    pub price_memories: BTreeMap<AccountId, crate::experience::PersonalPriceMemory>,
    pub history_reads: BTreeMap<AccountId, crate::experience::PersonalHistoryReadLedger>,
    /// 宽基 ETF 做市商运行态；未启用时缺席，保持旧档严格兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub etf_market_maker: Option<crate::etf::EtfMarketMakerState>,
    /// 宽基 ETF 托管专户（真实锁仓成份股与已发行份额）；未启用时缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub etf_custody: Option<crate::etf::EtfCustodyVault>,
    /// 平准基金（国家队）三态滞回运行态；未启用时缺席，保持旧档严格兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stabilization_state: Option<crate::etf::StabilizationState>,
    /// 当日开盘起始全局 tick（支持跨日切换 tick 粒度后精确计算日内偏移；旧档缺席时按 day * ticks_per_day 推导）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub day_start_tick: Option<u64>,
    /// 当日交易日序号（支持跨日切换 tick 粒度后不依赖 tick / ticks_per_day；旧档缺席时按 tick / ticks_per_day 推导）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub day_index: Option<u32>,
    /// 已预约、将在下一个自然日日结后生效的 tick 步长配置；未预约时缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_day_timing: Option<DayTickTiming>,
    /// 盘中动态 IPO 上市证券 → 上市前该市场已完成的交易日会话数（无 360 日模拟前史）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(type = "Record<string, number>")]
    pub dynamic_listings: BTreeMap<StockId, u64>,
}

impl SaveSlot {
    /// 只读取从零开始的交易日序号，不代替完整恢复校验。旧档缺少任一日界字段时按等长交易日推导。
    pub fn trading_day(&self) -> Result<u32, SessionError> {
        if let (Some(_), Some(day)) = (self.day_start_tick, self.day_index) {
            return Ok(day);
        }
        let day = self
            .snapshot
            .tick
            .checked_div(self.setup.ticks_per_day)
            .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(2002)))?;
        u32::try_from(day).map_err(|_| SessionError::InvalidSave(ValidationFault::bare(1040)))
    }

    /// 按存档原序借用本地席位的完整交割单。无交割时该席位可以没有记录。
    pub fn player_trade_confirmations(&self) -> &[PersonalTradeConfirmation] {
        self.personal_trade_confirmations
            .get(&AccountId(0))
            .map_or(&[], Vec::as_slice)
    }

    /// 只执行恢复构造前校验并投影 G/N；成功不保证后续会话与日终恢复成功。
    pub fn restore_runtime_topology(&self) -> Result<(usize, usize), SessionError> {
        self.urgency_policy.validate().map_err(|_error| {
            // fault1037：保留原 restore 前缀的错误与优先级。
            SessionError::InvalidSave(ValidationFault::new(1037, vec![0]))
        })?;
        validate_save_slot(self)?;
        Ok((DEFAULT_NEW_RUNTIME_GROUP_COUNT, self.setup.stocks.len()))
    }

    /// 边界便捷：按代码查 id（目录由 setup 构造）。未知代码返回 None。
    pub fn stock_id(&self, code: &str) -> Option<StockId> {
        self.setup
            .stock_catalog()
            .ok()
            .and_then(|catalog| catalog.id(code))
    }
}

/// 连续竞价中 NPC 主动挂出的普通限价单的可恢复生命周期。
///
/// 这不是交易所强制的报单有效期：A 股连续竞价限价单仍由既有订单簿和日终规则处理。
/// 它只记录模拟参与者在观察前主动撤回陈旧观点的时间；玩家委托、集合竞价委托和母单
/// 在途子单不进入此表。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct NpcOrderLifecycle {
    pub account: AccountId,
    pub code: StockId,
    pub order_id: OrderId,
    /// 委托进入连续竞价簿时的绝对标准交易分钟。
    pub placed_market_minute: u64,
    /// 到达该分钟后，由 NPC 经正常撤单生命周期撤回。
    pub expires_market_minute: u64,
}

mod canonical_u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        let bytes = value.as_bytes();
        let nonzero_prefix = bytes
            .first()
            .is_some_and(|byte| (b'1'..=b'9').contains(byte));
        let canonical = bytes == b"0" || (nonzero_prefix && bytes.iter().all(u8::is_ascii_digit));
        if !canonical {
            return Err(serde::de::Error::custom(
                "u64 must use canonical decimal notation",
            ));
        }
        value.parse::<u64>().map_err(serde::de::Error::custom)
    }
}

mod book_sequence_map {
    use super::{u64_decimal, StockId};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize)]
    struct Cursor(#[serde(with = "u64_decimal")] u64);

    pub fn serialize<S>(value: &BTreeMap<StockId, u64>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value
            .iter()
            .map(|(code, cursor)| (code, Cursor(*cursor)))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<StockId, u64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(BTreeMap::<StockId, Cursor>::deserialize(deserializer)?
            .into_iter()
            .map(|(code, cursor)| (code, cursor.0))
            .collect())
    }
}

mod account_ordinal_map {
    use super::{canonical_u64_decimal, AccountId};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize)]
    struct Cursor(#[serde(with = "canonical_u64_decimal")] u64);

    pub fn serialize<S>(value: &BTreeMap<AccountId, u64>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value
            .iter()
            .map(|(id, cursor)| (id, Cursor(*cursor)))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<AccountId, u64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(BTreeMap::<AccountId, Cursor>::deserialize(deserializer)?
            .into_iter()
            .map(|(id, cursor)| (id, cursor.0))
            .collect())
    }
}

mod stock_ordinal_map {
    use super::{canonical_u64_decimal, StockId};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize)]
    struct Cursor(#[serde(with = "canonical_u64_decimal")] u64);

    pub fn serialize<S>(value: &BTreeMap<StockId, u64>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value
            .iter()
            .map(|(code, cursor)| (code, Cursor(*cursor)))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<BTreeMap<StockId, u64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(BTreeMap::<StockId, Cursor>::deserialize(deserializer)?
            .into_iter()
            .map(|(code, cursor)| (code, cursor.0))
            .collect())
    }
}

mod js_safe_depth {
    use crate::money::Money;
    use crate::orderbook::js_safe_u64;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(value: &[(Money, u64)], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if let Some((_, quantity)) = value
            .iter()
            .find(|(_, quantity)| *quantity > js_safe_u64::MAX)
        {
            return Err(serde::ser::Error::custom(format!(
                "depth quantity {quantity} exceeds JavaScript's safe integer range"
            )));
        }
        value.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<(Money, u64)>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Vec::<(Money, u64)>::deserialize(deserializer)?;
        if let Some((_, quantity)) = value
            .iter()
            .find(|(_, quantity)| *quantity > js_safe_u64::MAX)
        {
            return Err(serde::de::Error::custom(format!(
                "depth quantity {quantity} exceeds JavaScript's safe integer range"
            )));
        }
        Ok(value)
    }
}

/// 可序列化的集合竞价限价委托。order_id 只标识订单；
/// 该股票队列中的位置记录集合竞价的接受先后。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct AuctionOrderSnap {
    pub owner: AccountId,
    pub side: Side,
    pub limit: Money,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub qty: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub order_id: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct FilledOrderSnap {
    pub id: OrderId,
    pub owner: AccountId,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct ReceiptBearingIntent {
    pub owner: AccountId,
    pub intent: Intent,
    #[serde(with = "canonical_u64_decimal")]
    #[ts(type = "string")]
    pub account_ordinal: u64,
    #[serde(with = "canonical_u64_decimal")]
    #[ts(type = "string")]
    pub stock_ordinal: u64,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct IngressReceiptCursors {
    #[serde(with = "account_ordinal_map")]
    #[ts(type = "Record<string, string>")]
    pub next_account_ordinal: BTreeMap<AccountId, u64>,
    #[serde(with = "stock_ordinal_map")]
    #[ts(type = "Record<string, string>")]
    pub next_stock_ordinal: BTreeMap<StockId, u64>,
}

/// P2-4（视图内生战役）：信封派生快照——发布版本在途单分片句柄
///（Arc 共享零拷贝）+id_map 共享副本。envelope_ledger 每拍增量维护
/// 退役后的派生数据源（瞬态，不入存档/hash）。
#[derive(Clone)]
pub(crate) struct RuntimeRestingSnapshot {
    /// 各股在途单分片（下标=股；发布版本句柄）。
    pub facts: Vec<std::sync::Arc<Vec<crate::runtime::RestingFact>>>,
    /// Owner(组,local) 全局下标 → AccountId（构造期快照）。
    pub id_map: std::sync::Arc<Vec<AccountId>>,
    /// 每组账户数（Owner→全局下标换算基）。
    pub accounts_per_group: usize,
    pub projection_cache: Option<RuntimeRestingProjectionCache>,
}

/// 不变簿的完整公开投影缓存；只随 runtime resting candidate 克隆和提交。
#[derive(Clone)]
pub(crate) struct RuntimeRestingProjectionCache {
    pub authority_epoch: u64,
    pub(in crate::session) phase: crate::TradingPhase,
    pub(in crate::session) entries: BTreeMap<StockId, RuntimeRestingProjectionEntry>,
}

#[derive(Clone)]
pub(crate) struct RuntimeRestingProjectionEntry {
    pub(in crate::session) mirror: std::sync::Arc<DeskBookMirror>,
    pub(in crate::session) projection: std::sync::Arc<pipeline::phase::PublicBookProjection>,
}

impl IngressReceiptCursors {
    pub(super) fn receive(
        &mut self,
        owner: AccountId,
        intent: Intent,
    ) -> Result<ReceiptBearingIntent, SessionError> {
        let code = match &intent {
            Intent::PlaceLimit { code, .. }
            | Intent::PlaceMarket { code, .. }
            | Intent::Cancel { code, .. } => *code,
        };
        let account_ordinal = self.next_account_ordinal.get(&owner).copied().unwrap_or(0);
        let account_next = account_ordinal.checked_add(1).ok_or_else(|| {
            // fault1003: 账户受理回执序号 u64 溢出。ctx[0] = AccountId。
            SessionError::ResourceLimit(ValidationFault::new(1003, vec![owner.0]))
        })?;
        let stock_ordinal = self.next_stock_ordinal.get(&code).copied().unwrap_or(0);
        let stock_next = stock_ordinal.checked_add(1).ok_or_else(|| {
            // fault1004: 股票受理回执序号 u64 溢出。ctx[0] = StockId。
            SessionError::ResourceLimit(ValidationFault::new(1004, vec![u64::from(code.0)]))
        })?;
        self.next_account_ordinal.insert(owner, account_next);
        self.next_stock_ordinal.insert(code, stock_next);
        Ok(ReceiptBearingIntent {
            owner,
            intent,
            account_ordinal,
            stock_ordinal,
        })
    }
}

type ContinuousOrdersByAccount = BTreeMap<AccountId, Vec<(StockId, Order)>>;
type AuctionOrdersByAccount = BTreeMap<AccountId, Vec<(StockId, AuctionOrderSnap)>>;

enum ReconcileScope {
    AllWorkingOrders,
    ReviewedStocks(BTreeSet<StockId>),
}

#[derive(Clone, Copy)]
struct WorkingOrderSlices<'a> {
    continuous: &'a [(StockId, Order)],
    auction: &'a [(StockId, AuctionOrderSnap)],
}

/// session 操作失败（致命：构造非法 / 未知玩家）。绝不静默吞错（铁律二）。
#[derive(Debug, Error)]
pub enum SessionError {
    #[error("runtime sync policy violation: {0}")]
    SyncPolicyViolation(crate::error::ValidationFault),
    #[error(transparent)]
    RepurchaseApproval(#[from] RepurchaseApprovalError),
    #[error(transparent)]
    ComputeInitialization(#[from] crate::compute::ComputeInitError),
    #[error(transparent)]
    Step(#[from] StepFatal),
    /// 构造参数非法（stocks 空 / ticks_per_day==0 等）。数值码+数值上下文（ADR 0041）。
    #[error("invalid setup: {0}")]
    InvalidSetup(crate::error::ValidationFault),
    /// 入队意图时玩家 id 不存在。
    #[error("unknown player: {0:?}")]
    UnknownPlayer(AccountId),
    /// 入队意图时账户存在，但它是引擎控制的 NPC，不接受玩家指令。
    #[error("account is not controlled by a player: {0:?}")]
    NotPlayer(AccountId),
    #[error("unknown account for history request: {0:?}")]
    UnknownHistoryAccount(AccountId),
    #[error("unknown stock for history request: {0:?}")]
    UnknownHistoryStock(StockId),
    #[error("history read could not be recorded: {0}")]
    InvalidHistoryRead(crate::error::ValidationFault),
    #[error("session resource limit exceeded: {0}")]
    ResourceLimit(crate::error::ValidationFault),
    /// 透传 market 错误。
    #[error(transparent)]
    Market(#[from] MarketError),
    /// 透传 account 错误。
    #[error(transparent)]
    Account(#[from] AccountError),
    /// 透传 money 错误。
    #[error(transparent)]
    Money(#[from] MoneyError),
    /// 透传 NPC 策略参数错误。
    #[error(transparent)]
    Strategy(#[from] StrategyError),
    /// 透传散户经历状态更新错误。
    #[error(transparent)]
    Experience(#[from] ExperienceError),
    /// 透传游戏配置错误。
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// 存档 schema 或领域不变量不合法。数值码+数值上下文（ADR 0041）。
    #[error("invalid save: {0}")]
    InvalidSave(crate::error::ValidationFault),
    /// 未完成接线的资本行为不得静默越过执行边界。
    #[error("资本行为尚未接通：{0}")]
    UnsupportedCapitalBoundary(String),
    /// pending 更正不能在保存时丢弃；健康会话可先日终提交或取消。
    #[error("存在待处理报表更正，请先完成日终披露或取消更正后再保存")]
    PendingReportCorrections,
    /// 配股认购队列只允许在日终消费后生成可公共恢复的存档。
    #[error("存在待处理配股认购申请，请先完成日终结算后再保存")]
    PendingRightsSubscriptions,
    /// 日终更正保留真实 cause，分类只控制健康业务拒绝与系统失败的处理方式。
    #[error("report correction day end failed: {0}")]
    ReportCorrectionDayEnd(#[source] ReportCorrectionDayEndError),
    /// 导入更正事实校验失败只拒绝候选存档；不污染原健康会话。
    #[error("报表更正存档无效：{0}")]
    ReportCorrectionRestore(#[from] ReportCorrectionRestoreError),
    /// 存档拆股／缩股账簿校验失败，保留领域错误及其数值上下文。
    #[error("share split validation failed: {0}")]
    ShareSplit(#[from] crate::company::share_split::ShareSplitError),
    /// 透传交易日历错误（冻结日历与双时钟 开局日期门等）。
    #[error(transparent)]
    Calendar(#[from] crate::calendar::CalendarError),
    /// 透传自然日时钟错误（冻结日历与双时钟 日结验证/原子失败）。
    #[error(transparent)]
    CivilClock(#[from] CivilClockError),
    /// 自然日 INFO 事务失败，公开 opaque 包装保留内部 typed cause。
    #[error("civil information transaction failed: {0}")]
    CivilInformation(#[source] CivilInformationError),
    /// ordinary REG 与个人税日日结失败，保留日期、证券与原始领域 cause。
    #[error(transparent)]
    OrdinaryTaxDayEnd(#[from] OrdinaryTaxDayEndError),
    /// 透传公司经营错误（会话装配与执行接线 日终编排：装配校验与逐日经营推进）。
    #[error(transparent)]
    CompanyOperations(Box<crate::company::operations::OperationsError>),
    /// 资本恢复保留具体公司、动作、回执位置与原始领域 cause。
    #[error(transparent)]
    CompanyCapitalRestore(Box<dyn std::error::Error + Send + Sync>),
    /// 所选公司模型的领域失败保持原始 cause。
    #[error(transparent)]
    CompanySystem(#[from] crate::company::CompanySystemError),
    /// 透传披露派发错误（会话装配与执行接线 日终编排）。
    #[error(transparent)]
    Disclosure(#[from] DisclosureError),
    /// 透传结账错误（会话装配与执行接线 月/年末封账）。
    #[error("accounting closing failed: {0}")]
    Closing(#[source] crate::accounting::closing::ClosingError),
    /// 透传个体分析档案派生错误（会话装配与执行接线 信念机构装配）。
    #[error(transparent)]
    StrategyAnalysis(#[from] crate::strategy::AnalysisProfileError),
    /// 透传只读公开信息查询错误。
    #[error(transparent)]
    Information(#[from] Box<crate::information::InformationError>),
}

impl From<company_capital_restore::CompanyCapitalRestoreError> for SessionError {
    fn from(source: company_capital_restore::CompanyCapitalRestoreError) -> Self {
        Self::CompanyCapitalRestore(Box::new(source))
    }
}

impl From<crate::company::operations::OperationsError> for SessionError {
    fn from(source: crate::company::operations::OperationsError) -> Self {
        Self::CompanyOperations(Box::new(source))
    }
}

/// A 股证券类别；类别决定涨跌幅与差异化申报数量上限。
#[derive(
    Copy, Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS,
)]
#[ts(export)]
pub enum SecurityCategory {
    /// 沪深主板普通股票：10% 涨跌幅。
    #[default]
    MainBoard,
    /// 风险警示主板股票：自 2026-07-06 起与普通主板同为 10% 涨跌幅。
    StMainBoard,
    /// 深交所创业板股票：20% 涨跌幅，且有差异化单笔申报上限。
    ChiNext,
    /// 沪深宽基股票型 ETF：10% 涨跌幅、100 份一手、免征卖出印花税、普通账户 T+1。
    /// 游戏简化：沿用 0.01 元（分）最小变动价位（现行真实规则为 0.001 元），见 docs/trading-rules.md。
    BroadMarketEtf,
}

/// A 股上市交易所。交易所与证券类别正交，决定集合竞价等市场级规则。
#[derive(Copy, Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub enum StockExchange {
    Shanghai,
    Shenzhen,
}

impl StockExchange {
    /// 从当前模型支持的六位沪深 A 股/宽基 ETF 代码识别交易所，用于配置一致性校验。
    pub fn from_a_share_code(code: &StockCode) -> Result<Self, String> {
        let value = code.0.as_str();
        if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!(
                "stock code {} is not a supported six-digit A-share code",
                code.0
            ));
        }
        let prefix = &value[..3];
        if matches!(prefix, "600" | "601" | "603" | "605" | "510") {
            Ok(Self::Shanghai)
        } else if matches!(
            prefix,
            "000" | "001" | "002" | "003" | "300" | "301" | "159"
        ) {
            Ok(Self::Shenzhen)
        } else {
            Err(format!(
                "stock code {} is outside the supported Shanghai/Shenzhen A-share boards",
                code.0
            ))
        }
    }

    /// 判断六位代码是否为当前模型支持的沪深宽基 ETF 前缀（沪市 510xxx / 深市 159xxx）。
    pub fn is_etf_code(code: &StockCode) -> bool {
        let value = code.0.as_str();
        value.len() == 6
            && value.bytes().all(|byte| byte.is_ascii_digit())
            && matches!(&value[..3], "510" | "159")
    }
}

impl SecurityCategory {
    pub const fn limit_pct(self) -> f64 {
        match self {
            Self::MainBoard => 0.10,
            Self::StMainBoard => 0.10,
            Self::ChiNext => 0.20,
            Self::BroadMarketEtf => 0.10,
        }
    }

    /// 是否为宽基 ETF 证券类别。
    pub const fn is_etf(self) -> bool {
        matches!(self, Self::BroadMarketEtf)
    }

    /// 是否免征卖出印花税（现行中国大陆 A 股二级市场买卖股票型 ETF 免征印花税）。
    pub const fn is_stamp_tax_exempt(self) -> bool {
        matches!(self, Self::BroadMarketEtf)
    }

    /// 单笔申报数量上限。
    ///
    /// 创业板限价 30 万股、市价 15 万股，见深交所创业板交易特别规定官方问答；
    /// 主板在当前统一竞价模型中沿用 100 万股上限。
    pub const fn max_order_qty(self, is_market: bool) -> u32 {
        match (self, is_market) {
            (Self::ChiNext, true) => 150_000,
            (Self::ChiNext, false) => 300_000,
            _ => 1_000_000,
        }
    }
}

/// 单只股票初始规格（行情/涨跌停/tick/总股本/流通盘）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct StockSpec {
    pub code: StockCode,
    /// 上市交易所；配置与存档必须显式提供。
    pub exchange: StockExchange,
    pub initial_price: Money,
    /// 证券板块/风险警示类别；配置与存档必须显式提供。
    pub category: SecurityCategory,
    pub limit_pct: f64,
    pub tick: Money,
    /// 公司总股本。使用十进制字符串跨 JSON，避免未来大盘股超过 JavaScript 安全整数。
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub total_shares: u64,
    /// 流通盘股数：新游戏时分配给 NPC。0 表示不分配。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub float_shares: u64,
}

/// 类间流通盘分配方式。
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum BetweenKindDistribution {
    /// 按种子化随机权重分配给存在的 NPC 类别。
    Random,
    /// 三类各占比例；缺失类别的比例由存在类别按权重归一分配。
    Percentage { retail: f64, inst: f64, hot: f64 },
}

/// 类内流通盘分配方式。
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum WithinKindDistribution {
    /// 按种子化随机权重分配；散户随机分配给部分账户以形成稀疏持仓。
    Random,
    /// 在该类所有 NPC 账户间尽可能等分，股数余数按 AccountId 升序分配。
    EqualPercentage,
}

/// 流通盘类间与类内的独立分配设置。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct FloatAllocation {
    pub between_kinds: BetweenKindDistribution,
    pub within_kind: WithinKindDistribution,
}

impl FloatAllocation {
    pub const fn random() -> Self {
        Self {
            between_kinds: BetweenKindDistribution::Random,
            within_kind: WithinKindDistribution::Random,
        }
    }

    pub const fn class_percentages(
        retail: f64,
        inst: f64,
        hot: f64,
        within_kind: WithinKindDistribution,
    ) -> Self {
        Self {
            between_kinds: BetweenKindDistribution::Percentage { retail, inst, hot },
            within_kind,
        }
    }
}

fn split_by_weights(float: u64, weights: &[f64]) -> Vec<u64> {
    let total = weights.iter().sum::<f64>();
    let last_positive = weights.iter().rposition(|weight| *weight > 0.0);
    let mut remaining = float;
    weights
        .iter()
        .enumerate()
        .map(|(index, weight)| {
            if *weight == 0.0 {
                0
            } else if Some(index) == last_positive {
                remaining
            } else {
                let quantity = ((float as f64 * *weight / total).round() as u64).min(remaining);
                remaining -= quantity;
                quantity
            }
        })
        .collect()
}

fn split_equally(float: u64, account_ids: &[AccountId]) -> Vec<(AccountId, u64)> {
    if account_ids.is_empty() {
        return Vec::new();
    }
    let account_count = account_ids.len() as u64;
    let base_quantity = float / account_count;
    let remainder = float % account_count;
    account_ids
        .iter()
        .enumerate()
        .map(|(index, account_id)| {
            let remainder_share = u64::from((index as u64) < remainder);
            (*account_id, base_quantity + remainder_share)
        })
        .collect()
}

/// NPC 账户配置。每个计数都创建对应数量的独立账户；现金从散户中位数及
/// 各类公开尺度分布逐户采样，不代表共享资金池或聚合账户。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct NpcSetup {
    pub retail_count: u32,
    pub inst_count: u32,
    pub hot_count: u32,
    /// 独立自然人散户初始现金的中位数；机构和游资分别按更高的账户尺度采样。
    pub retail_cash_median: Money,
}

/// session 初始化参数。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct SessionSetup {
    /// 新局缺省 EveryTick；运行中固定，日终三档均强制汇合。
    #[serde(default)]
    pub runtime_sync_policy: crate::RuntimeSyncPolicy,
    pub stocks: Vec<StockSpec>,
    #[serde(default)]
    #[ts(optional)]
    #[ts(type = "import(\"../../save/schema/company/operations\").CompanyOperationsConfig | null")]
    pub company_operations: Option<crate::company::operations::CompanyOperationsConfig>,
    #[serde(default)]
    #[ts(optional)]
    #[ts(type = "import(\"../../save/schema/company/groups\").GroupStructure[]")]
    pub groups: Vec<GroupStructure>,
    /// 公司系统配置（B4b 恢复，基 18725d07）：`Some` = 本局启用公司线
    /// （CompanySystem spine + 公司行为装配）；`None` = 旧局（零公司行为，
    /// 行为与本批之前完全一致）。缺席时公司字段族其余成员必须全部缺席
    /// （残缺配置显式拒绝，fault1048）。serde 缺席跳过=旧档兼容面。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub company_system: Option<crate::company::config::CompanySystemConfig>,
    /// 新局现金分红税务模式（2026-10-08 三层产品决策，严格三态契约——仅
    /// `FlatWithholding` 可携带 `flat_withholding_bp`）。公司局必填；非公司局
    /// 必须缺席。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dividend_tax_mode: Option<crate::company::cash_dividend_tax::CashDividendTaxMode>,
    /// 简税比例（basis points，1000bp = 10%）：仅 `FlatWithholding` 模式必填
    /// （合法域 0..=10000bp）；其他模式显式拒绝携带。默认值 1000bp 由宿主
    /// UI 草稿层提供，不设 serde 默认（公司局缺席公司系统时本字段必须缺席）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub flat_withholding_bp: Option<u32>,
    /// 「配股／增发」机制开关（ADR-0039）：关闭时机制不触发、显式 API 被拒
    /// （命令面随 B4d 接线）。仅公司局可携带。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>")]
    pub rights_offering_enabled: bool,
    /// 「发行人回购」机制开关（ADR-0038）：开启时构造期开立回购专户
    /// （`AccountKind::IssuerRepurchase`，零现金起步）。仅公司局可携带。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>")]
    pub issuer_repurchase_enabled: bool,
    /// 每股面值（`Money` 分；默认 1 元/股 = 100 分）：开局自动装配按
    /// 「面值 × 总股本」推定注册资本法定事实（bind-once）。公司局必填为正。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub par_value_per_share: Option<Money>,
    /// 开局自动装配公司行为基础（N2a 决策，产品默认开启）：`true` 时
    /// `GameSession::new` 在初始筹码分配完成后为每家 Simple 上市公司构建
    /// 全流通名册 + 法定事实 + 按税务模式自动开个人税账（仅
    /// `AShareIndividual`）。`false` 保持空装配（显式装配入口随后续批接线）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>")]
    pub auto_corporate_foundation: bool,
    /// 披露排期频率（月报排期校验在 setup 校验内执行）：`Some` 经装配
    /// 上下文进入前史公开库排期；`None` = 既有行为（Quarterly）。该字段
    /// 不依赖公司系统（经营披露线独立消费），非公司局亦可携带。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub report_frequency: Option<crate::information::ReportFrequency>,
    pub npcs: NpcSetup,
    pub config: GameConfig,
    pub strategy_params: StrategyParams,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub ticks_per_day: u64,
    /// 每个交易日 09:15–09:30 开盘窗口的 tick 数；前 2/3 为集合竞价申报，后 1/3 为 PreOpen。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub auction_ticks: u64,
    /// 每个交易日 14:57–15:00 收盘集合竞价申报窗口的 tick 数。0 仅用于未覆盖尾盘
    /// 集合竞价的短周期测试；正式 A 股默认局必须显式配置该窗口。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub closing_auction_ticks: u64,
    pub history_len: usize,
    pub t1_enabled: bool,
    /// 流通盘分配方式（新游戏时如何把 float_shares 分给 NPC）。
    pub float_allocation: FloatAllocation,
    /// 开局自然日。缺省为政策默认 2030-01-01；合法开局 2000-01-01..2099-12-31
    /// （1998–1999 仅供初始化前史查询）。休市起点保持原日，不挪到开市日。
    /// serde 缺省仅供宿主过渡期不发送该字段时使用；存档总是显式写出。
    #[serde(default = "default_civil_start_date")]
    pub start_date: crate::calendar::CivilDate,
    /// 模拟政策身份：本引擎当前行为契约（A 股交易语义、公司域、
    /// 决策链参数族）的稳定版本标识。新档必填；与存档一起固化，恢复时不
    /// 与任何“最新默认”比对或迁移——身份不匹配的档由宿主层拒绝。
    pub simulation_policy_id: String,
    /// 可选宽基 ETF 与做市商配置；缺席表示关闭，与既有局和旧档完全兼容。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub etf_market: Option<crate::etf::EtfMarketConfig>,
    /// 可选平准基金（国家队）配置；必须绑定已启用的宽基 ETF，缺席表示关闭。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stabilization_fund: Option<crate::etf::StabilizationFundConfig>,
}

/// 新局默认只适用于创建请求；当前档必须显式保存本局同步策略。
fn deserialize_saved_setup<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SessionSetup, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    if value
        .as_object()
        .is_none_or(|setup| !setup.contains_key("runtime_sync_policy"))
    {
        return Err(serde::de::Error::custom(
            "当前存档 setup 缺少 runtime_sync_policy",
        ));
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

// 默认 new 与经 new 构造的 restore 共用初始 NPC group 数；不控制显式 override。
const DEFAULT_NEW_RUNTIME_GROUP_COUNT: usize = 1;

/// 宿主执行拓扑，不是游戏设置或存档字段；只有验证入口显式选择双组。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostRuntimeTopology {
    #[default]
    Standard,
    TwoGroupParity,
}

impl HostRuntimeTopology {
    pub const fn group_count(self) -> usize {
        match self {
            Self::Standard => DEFAULT_NEW_RUNTIME_GROUP_COUNT,
            Self::TwoGroupParity => 2,
        }
    }
}

impl SessionSetup {
    /// 仅用于默认 new 的宿主装配；restore 与显式 runtime groups 不在此接口范围。
    pub fn default_new_runtime_topology(&self) -> Result<(usize, usize), SessionError> {
        self.validate()?;
        Ok((DEFAULT_NEW_RUNTIME_GROUP_COUNT, self.stocks.len()))
    }

    /// 由规格构造股票目录（ADR 0041）：按代码升序分配 id，id 序即代码序。
    /// `GameSession::new` 与读档路径共用，保证两端 id 分配一致。
    pub fn stock_catalog(&self) -> Result<StockCatalog, SessionError> {
        StockCatalog::from_metas(
            self.stocks
                .iter()
                .map(|spec| crate::stock::StockMeta::new(spec.code.0.clone()))
                .collect(),
        )
        .map_err(|_| SessionError::InvalidSetup(ValidationFault::new(1001, vec![0])))
    }

    /// 全部股票 id（按代码序）。构造/装配路径的便捷视图。
    pub fn stock_ids(&self, catalog: &StockCatalog) -> Result<Vec<StockId>, SessionError> {
        self.stocks
            .iter()
            .enumerate()
            .map(|(spec_index, spec)| {
                catalog.id(&spec.code.0).ok_or_else(|| {
                    // 1002：规格代码未入目录；ctx[0]=规格下标。
                    SessionError::InvalidSetup(ValidationFault::new(1002, vec![spec_index as u64]))
                })
            })
            .collect()
    }
    /// 校验所有启动期外部输入。serde 可绕过各子类型构造器，因此 session 创建和恢复
    /// 都必须从这里进入，验证成功后才构造权威状态。
    pub fn validate(&self) -> Result<(), SessionError> {
        if self.stocks.is_empty() {
            // fault1005: 股票规格列表为空。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1005)));
        }
        // Sol 六审 v6 方案 A 守卫：股数上限=desk 域 OrderId 编码域容量
        // （stock 位宽 2^21=2_097_152 股——`(stock<<32)|serial` 最大
        // 2^53−2 恰内含 js_safe wire 域；股数超编码域=订单身份无法
        // 在 wire 域内合成）。StockIdx 的 u16 类型已先验限制股数
        // <65536≪2^21，本校验为防御性显式化（不经 StockIdx 的注入
        // 面同被拦）。所有 setup 入口（含测试注入）经此校验。
        if self.stocks.len() >= (1usize << 21) {
            // fault1035: 股数超出 desk 域 OrderId 编码容量。ctx[0] = 实际
            // 股数；ctx[1] = 容量上限 2^21（stock 位宽——超域即拒，显式
            // 报错而非静默产生超 wire 域的订单身份）。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1035,
                vec![self.stocks.len() as u64, 1 << 21],
            )));
        }
        if self.simulation_policy_id != SIMULATION_POLICY_ID {
            // fault1006: 模拟政策身份不匹配。槽0/槽1 待 C 批数值化
            // （原文本为期望政策 id "{SIMULATION_POLICY_ID}" 与实际政策 id "{:?}"）。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1006,
                vec![0, 0],
            )));
        }
        if self.config.strategy_mode == crate::StrategyMode::Simple {
            // 只允许个股的两类 NPC，不能在构造或读档时悄悄改名册、重分配库存。
            if self.npcs.hot_count != 0 {
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1071)));
            }
            if matches!(
                self.float_allocation.between_kinds,
                BetweenKindDistribution::Percentage { hot, .. } if hot != 0.0
            ) {
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1072)));
            }
            if self.etf_market.is_some()
                || self.stabilization_fund.is_some()
                || self.stocks.iter().any(|stock| stock.category.is_etf())
            {
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1073)));
            }
            if self.company_system.is_some()
                || self.company_operations.is_some()
                || !self.groups.is_empty()
            {
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1074)));
            }
            simple_opening::validate(self)?;
        }
        // ── 公司字段族三态校验链（B4b 恢复，基 18725d07；缺省=旧局跳过）──
        self.validate_company_fields()?;
        // 冻结日历与双时钟 开局日期门：运行区间 2000-01-01..2099-12-31；1998–1999 仅供前史。
        TradingCalendar::current_default_calendar()?.validate_runtime_start(self.start_date)?;
        if self.ticks_per_day == 0 {
            // fault1007: ticks_per_day 必须为正。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1007)));
        }
        if self.auction_ticks >= self.ticks_per_day {
            // fault1008: auction_ticks 必须 < ticks_per_day。ctx = [auction_ticks, ticks_per_day]。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1008,
                vec![self.auction_ticks, self.ticks_per_day],
            )));
        }
        if self
            .auction_ticks
            .checked_add(self.closing_auction_ticks)
            .is_none_or(|total| total >= self.ticks_per_day)
        {
            // fault1009: auction_ticks + closing_auction_ticks 必须 < ticks_per_day。
            // ctx = [auction_ticks, closing_auction_ticks, ticks_per_day]。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1009,
                vec![
                    self.auction_ticks,
                    self.closing_auction_ticks,
                    self.ticks_per_day,
                ],
            )));
        }
        if self.history_len == 0 {
            // fault1010: history_len 必须为正。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1010)));
        }
        if self.npcs.retail_cash_median.cents() < 0 {
            // fault1011: 散户现金中位数必须非负（i64 分负值，幅值由配置侧自证）。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1011)));
        }
        self.config.validate()?;
        if !self.t1_enabled {
            // fault1012: 正式 A 股局必须启用 T+1 结算。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1012)));
        }
        // 2026-12-16：允许新局自定义交易佣金与卖出印花税率（含 0% 免税）；
        // 仅公司局 Exempt（不扣税）模式在 validate_company_fields 中强制印花税精确为 0。
        if (self.config.default_limit - 0.10).abs() > f64::EPSILON
            || (self.config.st_limit - 0.10).abs() > f64::EPSILON
        {
            // fault1014: 主板/风险警示涨跌幅限制必须均为 10%。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1014)));
        }
        self.strategy_params.validate()?;
        let lot_size = self.config.lot_size;
        for (active, _name, quantity) in [
            (
                self.npcs.retail_count > 0,
                "strategy_params.retail.order_size_mean",
                self.strategy_params.retail.order_size_mean,
            ),
            (
                self.npcs.inst_count > 0,
                "strategy_params.inst.order_size",
                self.strategy_params.inst.order_size,
            ),
            (
                self.npcs.hot_count > 0,
                "strategy_params.hot.order_size",
                self.strategy_params.hot.order_size,
            ),
        ] {
            if active && quantity % lot_size != 0 {
                // fault1015: 活跃类别下单均值必须是 A 股 lot_size 的整数倍。
                // 槽0 待 C 批数值化（原文本为参数名 "{name}"，取值
                // "strategy_params.retail.order_size_mean"/"strategy_params.inst.order_size"/
                // "strategy_params.hot.order_size"）；ctx[1] = 下单均值，ctx[2] = lot_size。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1015,
                    vec![0, u64::from(quantity), u64::from(lot_size)],
                )));
            }
        }
        let mut codes = BTreeSet::new();
        for stock in &self.stocks {
            if !codes.insert(stock.code.clone()) {
                // fault1016: 股票代码重复。槽0 待 C 批数值化（原文本为代码串 "{}"）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1016,
                    vec![0],
                )));
            }
            if stock.tick != Money::from_cents(1) {
                // fault1017: 最小价位必须为 A 股 0.01 元。槽0 待 C 批数值化（原文本为代码串 "{}"）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1017,
                    vec![0],
                )));
            }
            if stock.total_shares == 0 {
                // fault1018: 总股本必须为正。槽0 待 C 批数值化（原文本为代码串 "{}"）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1018,
                    vec![0],
                )));
            }
            if u64::from(stock.float_shares) > stock.total_shares {
                // fault1019: 流通盘不得超过总股本。槽0 待 C 批数值化（原文本为代码串 "{}"）；
                // ctx[1] = float_shares，ctx[2] = total_shares。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1019,
                    vec![0, u64::from(stock.float_shares), stock.total_shares],
                )));
            }
            // fault1020: 代码不是受支持的六位沪深 A 股代码（前缀识别失败）。
            // 槽0 待 C 批数值化（原文本为内层 String 错误，含代码串）。
            let inferred_exchange = StockExchange::from_a_share_code(&stock.code)
                .map_err(|_| SessionError::InvalidSetup(ValidationFault::new(1020, vec![0])))?;
            if stock.exchange != inferred_exchange {
                // fault1021: 配置交易所与代码所属板块不一致。槽0 待 C 批数值化（原文本为代码串 "{}"）；
                // ctx[1] = 配置交易所（StockExchange 判别值 0=Shanghai/1=Shenzhen），
                // ctx[2] = 代码推导交易所。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1021,
                    vec![0, stock.exchange as u64, inferred_exchange as u64],
                )));
            }
            let is_chinext_code = matches!(&stock.code.0[..3], "300" | "301");
            let is_etf_code = StockExchange::is_etf_code(&stock.code);
            if (stock.category == SecurityCategory::ChiNext) != is_chinext_code
                || (stock.category == SecurityCategory::BroadMarketEtf) != is_etf_code
            {
                // fault1022: 证券类别与代码板块冲突。槽0 待 C 批数值化（原文本为代码串 "{}"）；
                // ctx[1] = SecurityCategory 判别值（0=MainBoard/1=StMainBoard/2=ChiNext/3=BroadMarketEtf）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1022,
                    vec![0, stock.category as u64],
                )));
            }
            if (stock.limit_pct - stock.category.limit_pct()).abs() > f64::EPSILON {
                // fault1023: 涨跌幅与类别要求不符。槽0 待 C 批数值化（原文本为代码串 "{}"）；
                // ctx[1] = SecurityCategory 判别值；类别对应涨跌幅（"10%"/"20%"）由 ctx[1] 唯一决定，
                // 原文本第三个参数无数值化必要。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1023,
                    vec![0, stock.category as u64],
                )));
            }
        }
        if let BetweenKindDistribution::Percentage { retail, inst, hot } =
            &self.float_allocation.between_kinds
        {
            for (value, _name) in [(*retail, "retail"), (*inst, "inst"), (*hot, "hot")] {
                if !value.is_finite() || value < 0.0 {
                    // fault1024: 类间流通盘比例必须为有限非负 f64。槽0 待 C 批数值化
                    // （原文本为类别名 "{name}"，取值 "retail"/"inst"/"hot"）；
                    // ctx[1] = 比例值 f64 的 IEEE-754 位模式（C 批可改定点点表示）。
                    return Err(SessionError::InvalidSetup(ValidationFault::new(
                        1024,
                        vec![0, value.to_bits()],
                    )));
                }
            }
            if self.stocks.iter().any(|stock| stock.float_shares > 0)
                && (self.npcs.retail_count > 0
                    || self.npcs.inst_count > 0
                    || self.npcs.hot_count > 0)
            {
                let effective_weight = [
                    (self.npcs.retail_count, *retail),
                    (self.npcs.inst_count, *inst),
                    (self.npcs.hot_count, *hot),
                ]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(_, weight)| weight)
                .sum::<f64>();
                if !effective_weight.is_finite() || effective_weight <= 0.0 {
                    // fault1025: 存在 NPC 类别时类间比例之和必须为有限正数。
                    return Err(SessionError::InvalidSetup(ValidationFault::bare(1025)));
                }
            }
        }
        self.validate_etf_and_stabilization_fields()?;
        Ok(())
    }

    /// 宽基 ETF 与平准基金配置校验（防御式编程：非法配置立即拒绝，绝不静默修正）。
    fn validate_etf_and_stabilization_fields(&self) -> Result<(), SessionError> {
        let lot = self.config.lot_size;
        if let Some(etf) = &self.etf_market {
            let Some(etf_spec) = self.stocks.iter().find(|s| s.code == etf.etf_code) else {
                // fault1060: ETF 代码不在 stocks 列表中。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1060)));
            };
            if etf_spec.category != SecurityCategory::BroadMarketEtf {
                // fault1061: ETF 目标证券类别不是 BroadMarketEtf。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1061)));
            }
            if etf.constituents.is_empty() {
                // fault1062: ETF 成份股列表为空。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1062)));
            }
            let mut seen = BTreeSet::new();
            let mut weight_sum: u64 = 0;
            for item in &etf.constituents {
                if item.code == etf.etf_code || !seen.insert(item.code.clone()) {
                    // fault1063: ETF 成份股包含自身或重复代码。
                    return Err(SessionError::InvalidSetup(ValidationFault::bare(1063)));
                }
                let Some(comp_spec) = self.stocks.iter().find(|s| s.code == item.code) else {
                    // fault1064: ETF 成份股不存在于 stocks 列表中。
                    return Err(SessionError::InvalidSetup(ValidationFault::bare(1064)));
                };
                if comp_spec.category.is_etf() {
                    // fault1065: ETF 成份股不得嵌套 ETF。
                    return Err(SessionError::InvalidSetup(ValidationFault::bare(1065)));
                }
                weight_sum = weight_sum.saturating_add(u64::from(item.weight_bp));
            }
            if weight_sum != u64::from(crate::etf::ETF_WEIGHT_TOTAL_BP) {
                // fault1066: ETF 成份股权重之和不等于 10000 bp。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1066,
                    vec![weight_sum, u64::from(crate::etf::ETF_WEIGHT_TOTAL_BP)],
                )));
            }
        }

        if let Some(stab) = &self.stabilization_fund {
            // 按已拍板设计：平准基金必须绑定已启用的宽基 ETF。
            let Some(etf) = &self.etf_market else {
                // fault1068: 启用平准基金时必须同时启用宽基 ETF。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1068)));
            };
            if stab.target_code != etf.etf_code {
                // fault1069: 平准基金标的必须与宽基 ETF 代码一致。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1069)));
            }
            let etf_spec = self
                .stocks
                .iter()
                .find(|s| s.code == stab.target_code)
                .ok_or_else(|| SessionError::InvalidSetup(ValidationFault::bare(1060)))?;
            let total_reserved_etf = stab.initial_shares;
            let exit_bp = i32::try_from(stab.hysteresis_exit_bp).unwrap_or(i32::MAX);
            if stab.initial_cash.cents() <= 0
                || stab.initial_shares % u64::from(lot) != 0
                || stab.target_shares % u64::from(lot) != 0
                || stab.target_shares > u64::from(etf_spec.float_shares)
                || (stab.inventory_policy
                    == crate::etf::StabilizationInventoryPolicy::RebalanceToTarget
                    && stab.target_shares == 0)
                || total_reserved_etf > u64::from(etf_spec.float_shares)
                || stab.intraday_drop_trigger_bp >= 0
                || stab.anchor_drop_trigger_bp >= 0
                || stab.intraday_surge_trigger_bp <= 0
                || stab.anchor_surge_trigger_bp <= 0
                || stab.hysteresis_exit_bp == 0
                || exit_bp >= stab.intraday_drop_trigger_bp.abs()
                || exit_bp >= stab.intraday_surge_trigger_bp
                || stab.max_daily_budget_bp == 0
                || stab.max_daily_budget_bp > crate::etf::ETF_WEIGHT_TOTAL_BP
            {
                // fault1070: 平准基金触发阈值、预算比例或初始仓位非法。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1070)));
            }
        }
        Ok(())
    }

    /// 公司字段族三态校验链（B4b 恢复，语义基 18725d07 `SessionSetup::validate`
    /// 的公司段）。公司线缺席（`company_system == None`）时除 `report_frequency`
    /// （经营披露线独立消费）外全部字段必须缺席——残缺配置显式拒绝，杜绝
    /// 静默忽略（铁律二）。
    fn validate_company_fields(&self) -> Result<(), SessionError> {
        if self.company_system.is_none() {
            // 残缺位图：bit0=dividend_tax_mode，bit1=flat_withholding_bp，
            // bit2=rights_offering_enabled，bit3=issuer_repurchase_enabled，
            // bit4=par_value_per_share，bit5=auto_corporate_foundation。
            let mut residue = 0u64;
            if self.dividend_tax_mode.is_some() {
                residue |= 1 << 0;
            }
            if self.flat_withholding_bp.is_some() {
                residue |= 1 << 1;
            }
            if self.rights_offering_enabled {
                residue |= 1 << 2;
            }
            if self.issuer_repurchase_enabled {
                residue |= 1 << 3;
            }
            if self.par_value_per_share.is_some() {
                residue |= 1 << 4;
            }
            if self.auto_corporate_foundation {
                residue |= 1 << 5;
            }
            if residue != 0 {
                // fault1048: 携带公司字段而 company_system 缺席=配置残缺。
                // ctx[0] = 残缺位图（按上注槽位）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1048,
                    vec![residue],
                )));
            }
            return Ok(());
        }
        // 公司局：发行人规格与 Simple 参数完整性（发行人构造级错误在此显式
        // 化；Simple 参数域错误透传内层 fault1049 语义位）。
        let issuers =
            crate::company::identity::IssuerRegistry::new(company_assembly::issuer_specs(self)?)
                .map_err(|_error| {
                    // fault1049: 发行人规格集合非法（重复/映射断裂）。槽0 待 C 批数值化
                    // （原文本为公司域错误文本）。
                    SessionError::InvalidSetup(ValidationFault::new(1049, vec![0]))
                })?;
        if let crate::company::config::CompanySystemConfig::Simple(config) =
            self.company_system.as_ref().expect("上文已确认在场")
        {
            config.validate_for_issuers(&issuers).map_err(|_error| {
                // fault1049: Simple 参数非法（重复/未知发行人/参数域）。
                // 槽0 待 C 批数值化（原文本为公司域错误文本）。
                SessionError::InvalidSetup(ValidationFault::new(1049, vec![0]))
            })?;
        }
        let legacy_fields = u64::from(self.company_operations.is_some())
            | (u64::from(!self.groups.is_empty()) << 1);
        if legacy_fields != 0 {
            // fault2235：CompanySourceConfigurationConflict，ctx=[Simple=0, Legacy字段位图]。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                2235,
                vec![0, legacy_fields],
            )));
        }
        // 月报排期域校验（携带即校验；报告频率独立于公司系统）。
        if let Some(crate::information::ReportFrequency::Monthly { schedule }) =
            self.report_frequency
        {
            schedule.validate().map_err(|_error| {
                // fault1050: 月报排期参数非法。槽0 待 C 批数值化
                // （原文本为排期域错误文本）。
                SessionError::InvalidSetup(ValidationFault::new(1050, vec![0]))
            })?;
        }
        // 三层税制（2026-10-08 决策）严格三态：公司局必填模式；仅 Flat 可携带
        // 比例；比例域 0..=10000bp（最高全额代扣，超过破坏原子代扣不变量）。
        let tax_mode = self.dividend_tax_mode.ok_or_else(|| {
            // fault1051: 公司局缺现金分红税务模式（严格持久化字段无默认）。
            SessionError::InvalidSetup(ValidationFault::bare(1051))
        })?;
        use crate::company::cash_dividend_tax::CashDividendTaxMode;
        match (tax_mode, self.flat_withholding_bp) {
            (CashDividendTaxMode::FlatWithholding, None) => {
                // fault1052: FlatWithholding 模式必须携带 flat_withholding_bp。
                return Err(SessionError::InvalidSetup(ValidationFault::bare(1052)));
            }
            (CashDividendTaxMode::FlatWithholding, Some(rate_bp)) => {
                if rate_bp > crate::company::cash_dividend_tax::MAX_FLAT_WITHHOLDING_BP {
                    // fault1053: 简税比例超出合法域。ctx = [实际 bp, 上限 bp]。
                    return Err(SessionError::InvalidSetup(ValidationFault::new(
                        1053,
                        vec![
                            u64::from(rate_bp),
                            u64::from(crate::company::cash_dividend_tax::MAX_FLAT_WITHHOLDING_BP),
                        ],
                    )));
                }
            }
            (_, Some(_)) => {
                // fault1054: 非 FlatWithholding 模式不得携带简税比例。
                // ctx[0] = 模式判别值（0=FlatWithholding/1=AShareIndividual/2=Exempt）。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1054,
                    vec![tax_mode as u64],
                )));
            }
            _ => {}
        }
        // 印花税按税务模式门禁（ADR-0040 + 2026-12-16 修订）：不扣税模式（Exempt）连印花税也免，
        // 必须精确为零；简税与大 A 模式允许新局自定义非负卖出印花税率（默认 0.0005）。
        if tax_mode == CashDividendTaxMode::Exempt && self.config.stamp_tax_rate != 0.0 {
            // fault1055: Exempt 税务模式要求卖出印花税精确为 0。ctx = [期望位模式, 实际位模式]。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1055,
                vec![0.0_f64.to_bits(), self.config.stamp_tax_rate.to_bits()],
            )));
        }
        // 面值参数域（N2a 决策）：公司局必填且为正；开局自动装配按
        // 「面值 × 总股本」推定注册资本法定事实，乘积必须可表示为 i128 分。
        let par_cents = self
            .par_value_per_share
            .ok_or_else(|| {
                // fault1056: 公司局缺每股面值。ctx[0] = 0（缺席）。
                SessionError::InvalidSetup(ValidationFault::new(1056, vec![0]))
            })?
            .cents();
        if par_cents <= 0 {
            // fault1056: 面值非正。ctx[0] = 实际面值分。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1056,
                vec![par_cents.unsigned_abs()],
            )));
        }
        for stock in &self.stocks {
            // AccountingAmount 值域=完整 i128 分，只需排除乘法溢出（防御性
            // 显式化：正 i64 分 × u64 总股本在数学上可溢出 i128）。
            if i128::from(par_cents)
                .checked_mul(i128::from(stock.total_shares))
                .is_none()
            {
                // fault1057: 注册资本（面值×总股本）溢出 i128 分。
                // ctx = [面值分, 总股本]。
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1057,
                    vec![par_cents.unsigned_abs(), stock.total_shares],
                )));
            }
        }
        Ok(())
    }
}

/// 编排层。持有全部状态；纯逻辑、无全局可变状态（实例即隔离）。
///
/// NPC 与玩家同构（均为 [`Account`]），区别只在 `strategy`（NPC=算法、玩家=None）。
/// 会话 RNG、按 tick 派生的决策 RNG 与可存档的个体注意力 RNG 都源于同一 seed，
/// 且用途彼此分离。种子固定随机决定；并发交易的先后仍由实际局部受理决定。
pub struct GameSession {
    /// 同一局唯一 immutable Calendar owner；派生 cache 不进入存档或业务 hash。
    market_calendar_source: std::sync::Arc<market_calendar_context::MarketCalendarSource>,
    market_calendar_day: Option<std::sync::Arc<market_calendar_context::MarketDayContext>>,
    compute: std::sync::Arc<crate::compute::ComputeContext>,
    ingress: Option<shared_ingress::IngressBinding>,
    /// 外部直改计数（X1 新鲜度校验）：任何绕过 tick 管线、在 commit 与下个
    /// plan_tick 之间改权威状态的行为必须自增（直改入口统一标记）。
    /// 不入 state 克隆链——shadow 克隆取值快照，commit 不回写。
    revision: std::sync::atomic::AtomicU64,
    /// 当前内存市场的更正请求身份；shadow 共享，restore 经 new 换新。
    report_correction_epoch: std::sync::Arc<()>,
    poison: Option<StepFatal>,
    fresh_initial_allocation: bool,
    /// Last published Session-domain index and its tick. Raw game steps can advance
    /// the clock without publishing protocol facts, so projection checks the tick.
    published_session_index: Option<(u64, u64)>,
    archive_terminal_plans: bool,
    #[cfg(test)]
    injected_failure: Option<StepFatal>,
    #[cfg(test)]
    post_shadow_failure: Option<StepFatal>,
    /// 测试注入：runtime 步进成功后强制安装失败（Sol 二审修复集 3——
    /// 与 inject_post_shadow_failure 同型的安装面失败注入）。
    #[cfg(test)]
    runtime_install_failure: bool,
    /// D0 常驻 runtime 驱动器：step_via_runtime 惰性构造、跨 step 复用
    /// （world tick 与 session.tick 锁步）。不进 CommittableSessionState
    /// ——线程句柄不是可提交状态；shadow 置 None、commit_tick_shadow
    /// 只换 ingress/state ⇒ 常驻实例穿越日结不被覆盖。
    runtime_driver: Option<std::sync::Mutex<crate::runtime::drive::RuntimeDriver>>,
    /// 翻转批组参数化：runtime 世界的组数（探针负载用；生产默认 1——
    /// from_session 单组语义不变）。
    runtime_group_count: usize,
    runtime_authority_epoch: u64,
    /// 同一内存 Session 的身份；shadow 共享，new/restore 重新生成，不进入存档或提交域。
    runtime_authority_identity: std::sync::Arc<()>,
    /// 当前公开 factory 返回的外持 owner；Weak 不延长 World 寿命。
    runtime_external_authority: std::sync::Weak<crate::runtime::drive::RuntimeAuthorityLease>,
    /// 本 owner 已成功 Full 安装的真实市场收盘；仅用于同日 civil 失败的终态判定。
    runtime_installed_market_close: Option<(u64, u64, crate::CivilDate)>,
    serial_committed_market_close: Option<(u64, crate::CivilDate)>,
    runtime_mirror_install_sequence: u64,
    runtime_mirror_origin: Option<crate::RuntimeMirrorOrigin>,
    runtime_publication_generation: u64,
    /// 非即时 INFO cadence 的最近到期时点缓存；None=需按当前 attention 重算。
    /// 纯派生瞬时值，不进存档、业务 hash 或提交域。
    information_check_floor: Option<crate::calendar::CivilInstant>,
    /// step_frame 接轨件 4：投影段失败后丢弃驱动器的标志（body 内设置、
    /// 驱动器共用段消费——world tick 已转正而会话已回滚，锁步断裂的
    /// 常驻实例不可复用；重试经 from_session 重建，等价旧管线"candidate
    /// 丢弃+可重试"）。不进 state 克隆链（随 runtime_driver 同生命周期）。
    pub(crate) runtime_discard_driver_flag: bool,
    state: CommittableSessionState,
}

/// tick shadow 与自然日日结共同提交的唯一状态集合。
struct CommittableSessionState {
    setup: SessionSetup,
    /// 市场成员关系（B3 远程登录）：随 tick shadow 克隆与提交（权威状态，
    /// save 投影为 SaveSlot.market_memberships）。
    memberships: MarketMembershipState,
    /// Sol 六审段 1.3（weekend_publish）：信息投递权威标志——runtime
    /// 驱动器构造后置 true 并**随 state 克隆链走**（clone_for_tick_
    /// shadow 会把 runtime_driver 置 None，旧门判 self.runtime_driver
    /// 使 candidate 内 deliver_public_information 误走旧管线全量投递
    /// ——休市日零市场副作用的 attention 面漂移显红）。不参与存档
    /// （CommittableSessionState 无 serde derive，档投影逐域投影）
    /// 与 business_state_hash（hash.rs 通配 _）。
    runtime_information_authority: bool,
    /// 运行时-only 费率快照（任务65 #1 前置条件守卫）：于 GameSession::new（含恢复重建）
    /// 时固定，不参与存档/business_state_hash。逐 tick 与 `setup.config` O(1) 比对，
    /// 任何静默热改 → capture/校验门禁 fail closed（见 envelope_projection 守卫）。
    validated_config: GameConfig,
    /// 股票目录（ADR 0041）：id ↔ 代码/显示名的唯一翻译层，构造后不可变。
    stocks: StockCatalog,
    rng: SplitMix64,
    seed: u64,
    markets: BTreeMap<StockId, Market>,
    accounts: AccountBook,
    history_reads: AccountPagedMap<crate::experience::PersonalHistoryReadLedger>,
    price_history: BTreeMap<StockId, VecDeque<Money>>,
    market_minute_closes: BTreeMap<StockId, Vec<MarketMinuteClose>>,
    market_minute_bars: BTreeMap<StockId, Vec<crate::runtime::MinuteBarFact>>,
    retained_market_days: Vec<crate::runtime::publication::SharedRetainedDay>,
    candle_book: SessionCandleBook,
    pending_player: Vec<ReceiptBearingIntent>,
    ingress_receipt_cursors: IngressReceiptCursors,
    npc_attention: AccountPagedMap<NpcAttentionState>,
    retail_experience: AccountPagedMap<RetailExperienceState>,
    npc_order_lifecycles: Vec<NpcOrderLifecycle>,
    /// 上一 tick 中实际观察并判断目标仓位与经历调整的散户目标仓位样本。
    /// 这是诊断缓存，不进入存档、不会被策略读取，也不属于权威游戏状态。
    last_retail_decisions: Vec<RetailDecisionTrace>,
    /// D5 attention 公开可见性门禁：desk 簿权威的瞬态镜像（runtime
    /// install 段每拍刷新；不进入存档与业务 hash——snapshot 公开投影/
    /// 玩家在途/预留读面的源。旧管线读面（session markets 簿）在
    /// runtime 下恒空，公开面（A 股竞价隐藏/截点揭示）自此承载。
    pub desk_book_mirror: BTreeMap<StockId, std::sync::Arc<DeskBookMirror>>,
    /// runtime desk 序号游标的会话级缓存（Sol 四轮修复：save 投影权威
    /// ——镜像瞬态（install 段刷新、特定相位拍后可能缺席），游标只增
    /// 不减须持久于会话生命周期；不入 SaveSlot——save 落
    /// book_next_sequences，restore 经旧簿游标回读）。
    pub runtime_desk_serial_cursors: Vec<u64>,
    last_retail_order_events: Vec<RetailOrderDiagnosticEvent>,
    #[cfg(feature = "simulation-diagnostics")]
    npc_decision_traces: crate::diagnostics::decision_trace::NpcDecisionTraceCollector,
    #[cfg(feature = "simulation-diagnostics")]
    causal: crate::diagnostics::causal::CausalCollector,
    attention_scheduler: NpcAttentionScheduler,
    /// P2-1（视图内生战役）：attention heap 镜像惰性化标记——npc_attention
    /// 被 runtime 写点（候选写回/个人态整态覆盖）变更后置 true；heap 是
    /// 旧管线 pop_due 的驱动镜像，runtime 路径无 pop_due 消费，重建改为
    /// 消费点惰性（hash 已改由 npc_attention 派生）。瞬态不入存档/hash。
    runtime_heap_dirty: bool,
    /// P2-4：信封派生快照（发布版本在途单分片句柄+id_map 共享副本）。
    /// envelope_ledger 每拍增量维护退役后的派生数据源——查询/hash 时
    /// 派生投影（内容等价：p2_4b 全量重建口径）。瞬态不入存档/hash。
    runtime_resting_snapshot: Option<RuntimeRestingSnapshot>,
    /// P2-2b：账户写时 undo（runtime 安装基线的账户域回滚源——首写
    /// 前值；瞬态不入存档/hash）。
    runtime_account_undo: Vec<(
        AccountId,
        i64,
        std::collections::BTreeMap<StockId, crate::account::Position>,
    )>,
    runtime_account_undo_ids: std::collections::HashSet<AccountId>,
    /// P2-3b：安装基线五域写时 undo（替代每 tick 全名册 clone——clone 使
    /// AccountPagedMap 页 Arc 共享，后续 get_mut 全部触发 COW 页组深拷贝，
    /// 驱动线程画像 get_mut 8.6%+jemalloc 家族 ~20% 的主源）。首写前值
    /// 幂等记录（None=拍前不在册墓碑——回滚移除）；heap 整体替换域用
    /// move-undo（旧堆搬入槽位，零拷贝）。瞬态不入存档/hash。
    runtime_attention_undo: Vec<(AccountId, Option<NpcAttentionState>)>,
    runtime_attention_undo_ids: std::collections::HashSet<AccountId>,
    runtime_heap_undo: Option<NpcAttentionScheduler>,
    runtime_belief_undo: Vec<(
        AccountId,
        Option<decision_chain::personal_state::BeliefParticipantState>,
    )>,
    runtime_belief_undo_ids: std::collections::HashSet<AccountId>,
    runtime_retail_undo: Vec<(AccountId, Option<RetailExperienceState>)>,
    runtime_retail_undo_ids: std::collections::HashSet<AccountId>,
    /// B2 件 5：个人确认写时 undo（首写账户尾长——安装失败回滚截断；
    /// 与 runtime_history_undo 同模式）。
    runtime_receipts_undo: Vec<(AccountId, usize)>,
    runtime_receipts_undo_ids: std::collections::HashSet<AccountId>,
    runtime_history_undo: Vec<(
        AccountId,
        Option<crate::experience::PersonalHistoryReadLedger>,
    )>,
    runtime_history_undo_ids: std::collections::HashSet<AccountId>,
    /// step_frame 接轨件 4b：投影失败回滚面扩展（malformed_frame 契约
    /// ——失败后 save==步前）。整值替换域的 move/clone-undo（幂等首写
    /// get_or_insert；ledger clone 仅 step_frame 分叉路径记录——见
    /// runtime_step_with_install_inner 的 capture_undo 门控）。瞬态不入
    /// 存档/hash；shadow/commit 有意丢弃（与五域 undo 同生命周期）。
    runtime_mirror_undo: Option<RuntimeMirrorUndo>,
    runtime_plans_undo: Option<crate::plans::PlanBook>,
    runtime_envelope_undo: Option<pipeline::EnvelopeLedger>,
    runtime_lifecycles_undo: Option<Vec<NpcOrderLifecycle>>,
    runtime_retail_diag_undo: Option<(Vec<RetailOrderDiagnosticEvent>, Vec<RetailDecisionTrace>)>,
    // 公司域与完整决策链的权威状态；全部经完整存档保存恢复。
    /// 所选公司模型的唯一权威；Simple 不持有 Legacy 经营影子。
    companies: SessionCompanies,
    /// 更正共同命令的内存状态，随 shadow 整体提交。
    report_corrections: ReportCorrectionStatus,
    /// 公开信息库（公开信息；前史已播种）。
    library: std::sync::Arc<crate::information::PublicLibrary>,
    /// 披露派发游标。
    disclosures: DisclosureDispatch,
    /// 跨日个人交易计划（个人计划生命周期；PlanBook 本身支持全账户）。
    plans: crate::plans::PlanBook,
    urgency_policy: crate::plans::UrgencyPolicy,
    /// 每个信念机构的独立个人认识、经历和关注事实。
    belief_participants: AccountPagedMap<BeliefParticipantState>,
    /// 在簿回执账本；跨存档由 `SavedRuntimeState` 的 `live_envelopes` 持久恢复。
    envelope_ledger: pipeline::EnvelopeLedger,
    /// 已由原子 Settlement 账户/经历投影消费的回执；随 tick shadow 提交的权威去重事实。
    retail_projection_seen: pipeline::RetailProjectionSeen,
    /// 下一个全局回执索引；跨存档由 `SavedRuntimeState` 的 `next_receipt_base` 持久恢复。
    next_receipt_base: u64,
    /// B2 件 5：个人确认日志（AppendOnlyHistory——candidate 共享尾块；
    /// receipt_id=trade_seq×2+leg 派生）。
    personal_trade_confirmations:
        BTreeMap<AccountId, crate::experience::AppendOnlyHistory<PersonalTradeConfirmation>>,
    /// B2 件 5：回执水位（as_of 默认上界——receipt_id 派生域自己的游标；
    /// **不复用** `next_receipt_base`（envelope ledger 游标语义，一致性
    /// 校验绑定旧域——挪用会破坏 ledger 对账）。
    receipt_watermark: u64,
    next_order_id: u64,
    tick: u64,
    /// 当日开盘时的虚拟/对齐全局 tick 基准；支持跨日或日内热切换 ticks_per_day 后不依赖 tick % ticks_per_day。
    day_start_tick: u64,
    /// 当日开盘时的真实全局 tick 起点（日内热切换不改写，用于收盘 `intraday` 帧范围与协议 `fault[3009]` 校验）。
    day_actual_start_tick: u64,
    /// 已预约的 tick 粒度切换配置，日内对齐颗粒度后自动热切换，否则次日日结后生效。
    pending_day_timing: Option<DayTickTiming>,
    day: u32,
    seq: u64,
    /// 冻结日历与双时钟 自然日经营时钟：与 tick/交易日计数分离的权威自然日推进。
    civil_clock: CivilClock,
    /// 宽基 ETF 做市商运行态（与 `setup.etf_market` 同在场）。
    etf_market_maker: Option<crate::etf::EtfMarketMakerState>,
    /// 宽基 ETF 基金托管专户（真实锁仓成份股与已发行份额，与 `setup.etf_market` 同在场）。
    etf_custody: Option<crate::etf::EtfCustodyVault>,
    /// 平准基金（国家队）三态滞回运行态（与 `setup.stabilization_fund` 同在场）。
    stabilization_state: Option<crate::etf::StabilizationState>,
    /// 盘中动态 IPO 上市证券 → 上市前该市场已完成的交易日会话数（无 360 日模拟前史）。
    dynamic_listings: BTreeMap<StockId, u64>,
}

/// commit_from 逐字段移交的字段身份（Luna 修复1 + Astra 修复2升级 + 增量五复检收窄）。
/// 仅 verification-harness 计量消费；析构语义零变化。完整性契约（如实范围，不称
/// 无条件保证）：
/// a) 防护面：任何 defer_swap 调用点的删除、字段集成员/数量变化（含加字段不
///    更新全集、FieldId variant 复用）必然让
///    verify_metrics_classifies_real_defer_swap_fields_as_commit_field 变红；
/// b) 盲区 1（已知，如实登记）：FieldId 是调用点自报标签，未与真实字段做类型级
///    绑定——错标（把 A 字段的 swap 标成 B 的 FieldId）叠加"删一换一"可绕过本绊线；
/// c) 盲区 2（已知，如实登记）：新增重字段若不经 defer_swap 而直接赋值（commit
///    路径同步析构），本绊线不拦截——它只观测走 defer_swap 的移交。
/// 同步清单：给 CommittableSessionState 增删字段时 ①增删枚举项 ②commit_from 的
/// defer_swap 传新项 ③同步更新两个 cfg 变体的 COMMIT_FIELD_EXPECTED 全集。
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[repr(u8)]
pub(in crate::session) enum FieldId {
    Setup = 0,
    ValidatedConfig,
    Stocks,
    Rng,
    Markets,
    Accounts,
    HistoryReads,
    PriceHistory,
    MarketMinuteCloses,
    MarketMinuteBars,
    CandleBook,
    PendingPlayer,
    IngressReceiptCursors,
    NpcAttention,
    RetailExperience,
    // owner8 引擎闭包（批次④）删除 parent_orders/pending_plan_events 两个 state 字段，
    // 其 FieldId 变体随之移除（设计内更新，非弱化——见下方 COMMIT_FIELD_EXPECTED）。
    NpcOrderLifecycles,
    LastRetailDecisions,
    LastRetailOrderEvents,
    #[cfg_attr(
        not(feature = "simulation-diagnostics"),
        expect(
            dead_code,
            reason = "FieldId 诊断槽仅由 simulation-diagnostics 条件移交；保留其历史数值"
        )
    )]
    NpcDecisionTraces,
    #[cfg_attr(
        not(feature = "simulation-diagnostics"),
        expect(
            dead_code,
            reason = "FieldId 诊断槽仅由 simulation-diagnostics 条件移交；保留其历史数值"
        )
    )]
    Causal,
    AttentionScheduler,
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    CompanyRegistry,
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    Operations,
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    Groups,
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    Closing,
    Library,
    Disclosures,
    Plans,
    BeliefParticipants,
    EnvelopeLedger,
    RetailProjectionSeen,
    CivilClock,
    /// retired：T3 已删除 SpeculativePrepareStash；保留历史数值槽，不再产生 Job。
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    SpeculativePrepare,
    /// B3 远程登录批次追加：市场成员关系（尾部追加，不改变既有变体数值）。
    Memberships,
    /// B4b 公司线批次追加：公司系统 spine 与公司行为状态容器（尾部追加）。
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    CompanySystem,
    #[expect(dead_code, reason = "保留 FieldId 历史 repr(u8) 槽位，不得删除或重排")]
    CorporateActions,
    /// SOURCE-B：互斥公司 authority 的唯一移交域。
    Companies,
    /// 更正命令状态随 shadow 整体移交，保留既有 FieldId 数值。
    ReportCorrections,
}

/// commit_from 必须移交的字段全集（修复1·Astra 增量四复检 cfg 缺陷处置：按 cfg
/// 条件化，与 commit_from 的条件 swap 对齐，绊线在所有真实构建组合内有效）。
/// T3 已删除 speculative_prepare 与对应的 defer_swap；现行完整集合为 29/31 项
/// （默认 29 项；simulation-diagnostics 追加 NpcDecisionTraces/Causal 两项）。
/// SpeculativePrepare 的历史 FieldId 数值槽保留，但不再属于可提交字段集合。
/// 两套期望集除诊断项外逐项一致；诊断项位于 LastRetailOrderEvents 之后，
/// 后续字段的数组下标随之变化，不能逐下标比较两套清单。
#[cfg(all(
    test,
    feature = "verification-harness",
    not(feature = "simulation-diagnostics"),
    libos_native
))]
pub(in crate::session) const COMMIT_FIELD_EXPECTED: [FieldId; 29] = [
    FieldId::Setup,
    FieldId::ValidatedConfig,
    FieldId::Stocks,
    FieldId::Rng,
    FieldId::Markets,
    FieldId::Accounts,
    FieldId::HistoryReads,
    FieldId::PriceHistory,
    FieldId::MarketMinuteCloses,
    FieldId::MarketMinuteBars,
    FieldId::CandleBook,
    FieldId::PendingPlayer,
    FieldId::IngressReceiptCursors,
    FieldId::NpcAttention,
    FieldId::RetailExperience,
    FieldId::NpcOrderLifecycles,
    FieldId::LastRetailDecisions,
    FieldId::LastRetailOrderEvents,
    FieldId::AttentionScheduler,
    FieldId::Companies,
    FieldId::ReportCorrections,
    FieldId::Library,
    FieldId::Disclosures,
    FieldId::Plans,
    FieldId::BeliefParticipants,
    FieldId::EnvelopeLedger,
    FieldId::RetailProjectionSeen,
    FieldId::CivilClock,
    FieldId::Memberships,
];

#[cfg(all(
    test,
    feature = "verification-harness",
    feature = "simulation-diagnostics",
    libos_native
))]
pub(in crate::session) const COMMIT_FIELD_EXPECTED: [FieldId; 31] = [
    FieldId::Setup,
    FieldId::ValidatedConfig,
    FieldId::Stocks,
    FieldId::Rng,
    FieldId::Markets,
    FieldId::Accounts,
    FieldId::HistoryReads,
    FieldId::PriceHistory,
    FieldId::MarketMinuteCloses,
    FieldId::MarketMinuteBars,
    FieldId::CandleBook,
    FieldId::PendingPlayer,
    FieldId::IngressReceiptCursors,
    FieldId::NpcAttention,
    FieldId::RetailExperience,
    FieldId::NpcOrderLifecycles,
    FieldId::LastRetailDecisions,
    FieldId::LastRetailOrderEvents,
    FieldId::NpcDecisionTraces,
    FieldId::Causal,
    FieldId::AttentionScheduler,
    FieldId::Companies,
    FieldId::ReportCorrections,
    FieldId::Library,
    FieldId::Disclosures,
    FieldId::Plans,
    FieldId::BeliefParticipants,
    FieldId::EnvelopeLedger,
    FieldId::RetailProjectionSeen,
    FieldId::CivilClock,
    FieldId::Memberships,
];

/// FieldId 历史槽位数（含诊断两项与 retired 槽），verify_metrics 计数数组长度。
pub(in crate::session) const FIELD_ID_COUNT: usize = 38;
const _: () = assert!(FieldId::ReportCorrections as usize == FIELD_ID_COUNT - 1);

/// 一个真实进入散户策略判断路径的目标仓位样本。
///
/// 仅用于离线联合验收；它保留判断输入产生的目标，不把“目标”误记成委托或成交。
#[derive(Clone, Debug, PartialEq)]
pub struct RetailDecisionTrace {
    pub account: AccountId,
    pub decision: PositionDecision,
    pub execution_urgency: crate::plans::urgency::risk::RiskUrgencyAssessment,
}

/// 真实散户订单生命周期的瞬时诊断事件。
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub enum RetailOrderDiagnosticEvent {
    Submitted {
        account: AccountId,
        code: StockId,
        side: Side,
        order_id: OrderId,
        qty: u64,
    },
    Filled {
        account: AccountId,
        code: StockId,
        side: Side,
        order_id: OrderId,
        qty: u64,
    },
    Canceled {
        account: AccountId,
        code: StockId,
        order_id: OrderId,
        remaining_qty: u64,
    },
    /// 已进入真实 order-ID 生命周期、被 stock 层拒绝终止的申报尝试余量；不是受理或成交。
    /// group 预检无 desk ID，只记 Rejected；整拍失败不发布本候选。
    Aborted {
        account: AccountId,
        code: StockId,
        order_id: OrderId,
        remaining_qty: u64,
    },
    Rejected {
        account: AccountId,
        code: StockId,
        reason: RejectionReason,
    },
}

#[derive(Copy, Clone)]
struct OrderFillSettlement {
    account: AccountId,
    side: Side,
    order_id: OrderId,
    qty: u64,
    #[cfg(feature = "simulation-diagnostics")]
    gross: Money,
}

fn sample_npc_cash(
    kind: AccountKind,
    retail_cash_median: Money,
    seed: u64,
    account: AccountId,
) -> Result<Money, SessionError> {
    if retail_cash_median == Money::ZERO {
        return Ok(Money::ZERO);
    }
    let (kind_multiplier, log_std_dev) = match kind {
        AccountKind::Retail => (1.0, 1.0),
        AccountKind::Inst => (25_000.0, 0.35),
        AccountKind::Hot => (5_000.0, 0.50),
        // 回购专户不走现金采样（构造期显式零现金开立）。
        AccountKind::Player
        | AccountKind::IssuerRepurchase
        | AccountKind::EtfMarketMaker
        | AccountKind::StabilizationFund => (1.0, 0.0),
    };
    let mut rng = SplitMix64::new(
        seed ^ account.0.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ 0xC45A_5EED_5CA1_E001,
    );
    let u1 = rng.next_f64().max(f64::MIN_POSITIVE);
    let u2 = rng.next_f64();
    let normal = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
    let wealth_factor = (normal * log_std_dev).exp().clamp(0.05, 20.0);
    let cents = retail_cash_median.cents() as f64 * kind_multiplier * wealth_factor;
    if !cents.is_finite() || cents > i64::MAX as f64 {
        // fault1026: NPC 初始现金采样超出 i64 分表示范围。
        // ctx[0] = AccountKind 判别值（0=Retail/1=Inst/2=Hot/3=Player），ctx[1] = AccountId。
        return Err(SessionError::InvalidSetup(ValidationFault::new(
            1026,
            vec![kind as u64, account.0],
        )));
    }
    Ok(Money::from_cents(cents.round() as i64))
}

/// ADR-0017 seller envelopes reserve shares only. Fees are charged from sale proceeds.
fn live_cash_reservation(
    config: &GameConfig,
    side: Side,
    limit: Money,
    qty: u64,
    filled_value: Money,
) -> Result<Money, MoneyError> {
    match side {
        Side::Buy => buy_order_reservation(config, limit, qty, filled_value),
        Side::Sell => Ok(Money::ZERO),
    }
}

const MAX_BEHAVIOR_DAILY_HISTORY: usize = 250;

#[cfg(test)]
fn retained_behavior_daily_closes(candles: &[DailyCandle]) -> Vec<CompletedDayClose> {
    candles
        .iter()
        .enumerate()
        .skip(candles.len().saturating_sub(MAX_BEHAVIOR_DAILY_HISTORY))
        .map(|(index, candle)| CompletedDayClose {
            trading_day: u32::try_from(index).expect("retained daily history length fits u32"),
            close: candle.close,
        })
        .collect()
}

fn retained_behavior_daily_closes_history(history: &DailyCandleHistory) -> Vec<CompletedDayClose> {
    let start = history.len().saturating_sub(MAX_BEHAVIOR_DAILY_HISTORY);
    history
        .recent(MAX_BEHAVIOR_DAILY_HISTORY)
        .into_iter()
        .enumerate()
        .map(|(offset, candle)| CompletedDayClose {
            trading_day: u32::try_from(start + offset)
                .expect("retained daily history length fits u32"),
            close: candle.close,
        })
        .collect()
}

enum CivilDayPreparationFailure {
    Ordinary(SessionError),
    NewlyScheduledDueBeyondHorizon(SessionError),
}

impl GameSession {
    /// 外部直改计数当前值（X1 新鲜度校验）。
    pub(crate) fn external_revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 标记一次绕过 tick 管线的权威直改（X1 红线：直改必须先 mark）。
    pub(crate) fn mark_external_mutation(&self) {
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// 测试夹具对 markets 的直改入口：标记外部直改后返回可变市场。
    #[cfg(test)]
    pub(crate) fn fixture_market_mut(
        &mut self,
        code: &crate::StockId,
    ) -> Option<&mut crate::Market> {
        self.mark_external_mutation();
        self.state.markets.get_mut(code)
    }

    /// 直改入口：等价于 state.accounts.get_mut 并标记外部直改
    /// （测试夹具与存档恢复共用；X1 红线——直改必须经此标记）。
    pub(crate) fn fixture_account_mut(
        &mut self,
        id: &crate::AccountId,
    ) -> Option<&mut crate::Account> {
        self.mark_external_mutation();
        self.state.accounts.get_mut(id)
    }
}

impl GameSession {
    pub(super) fn clone_for_tick_shadow(&self) -> Result<Self, StepFatal> {
        let ingress = self
            .ingress
            .as_ref()
            .map(shared_ingress::IngressBinding::fork)
            .transpose()
            .map_err(shared_ingress::ingress_fatal)?;
        self.clone_private_state(ingress)
    }

    /// handover 不创建第二个 receiver reader；现有 binding 仅在最终 move 时保留。
    pub(in crate::session) fn clone_for_runtime_handover(&self) -> Result<Self, StepFatal> {
        let mut candidate = self.clone_private_state(None)?;
        candidate.runtime_group_count = self.runtime_group_count;
        Ok(candidate)
    }

    fn clone_private_state(
        &self,
        ingress: Option<shared_ingress::IngressBinding>,
    ) -> Result<Self, StepFatal> {
        Ok(Self {
            market_calendar_source: self.market_calendar_source.clone(),
            market_calendar_day: self.market_calendar_day.clone(),
            compute: self.compute.clone(),
            ingress,
            report_correction_epoch: self.report_correction_epoch.clone(),
            poison: None,
            revision: std::sync::atomic::AtomicU64::new(
                self.revision.load(std::sync::atomic::Ordering::Relaxed),
            ),
            fresh_initial_allocation: self.fresh_initial_allocation,
            published_session_index: self.published_session_index,
            archive_terminal_plans: self.archive_terminal_plans,
            #[cfg(test)]
            injected_failure: None,
            #[cfg(test)]
            post_shadow_failure: None,
            #[cfg(test)]
            runtime_install_failure: false,
            runtime_driver: None,
            runtime_group_count: 1,
            runtime_authority_epoch: self.runtime_authority_epoch,
            runtime_authority_identity: std::sync::Arc::clone(&self.runtime_authority_identity),
            runtime_external_authority: self.runtime_external_authority.clone(),
            runtime_installed_market_close: self.runtime_installed_market_close,
            serial_committed_market_close: self.serial_committed_market_close,
            runtime_mirror_install_sequence: self.runtime_mirror_install_sequence,
            runtime_mirror_origin: self.runtime_mirror_origin,
            runtime_publication_generation: self.runtime_publication_generation,
            information_check_floor: self.information_check_floor,
            runtime_discard_driver_flag: false,
            state: self.state.clone_for_shadow()?,
        })
    }

    pub(super) fn commit_tick_shadow(&mut self, shadow: Self) {
        self.market_calendar_day = shadow.market_calendar_day;
        self.serial_committed_market_close = shadow.serial_committed_market_close;
        self.ingress = shadow.ingress;
        self.information_check_floor = shadow.information_check_floor;
        self.state.commit_from(shadow.state);
    }
    /// 构造 session。校验参数 → 建 markets/accounts → 注入 NPC 策略。
    ///
    /// - 校验 `stocks` 非空、`ticks_per_day > 0`，否则 [`SessionError::InvalidSetup`]（铁律二：绝不静默）。
    /// - 每股构造一个 [`Market`]（`last_close = last_price = initial_price`），并初始化空价格历史队列。
    /// - 玩家 `AccountId(0)`：`Account::new`（strategy 默认 None）。
    /// - NPC 按 retail/inst/hot 计数逐个生成（id 递增），`StrategyFactory::build` 注入策略。
    pub fn new(setup: SessionSetup, seed: u64) -> Result<GameSession, SessionError> {
        Self::new_with_compute(
            setup,
            seed,
            crate::compute::ComputeContext::shared_default()?,
        )
    }

    /// 宿主明确提供资源；整个会话、candidate 与读视图共享此上下文。
    /// 翻转批组参数化：多组 runtime 世界构造（探针负载；生产默认单组）。
    pub fn new_with_runtime_groups(
        setup: SessionSetup,
        seed: u64,
        runtime_groups: usize,
    ) -> Result<GameSession, SessionError> {
        // 批 9 A6：compute 参数退役——内部 shared_default（wasm 串行/OS 级
        // CPU 约束同 A5 口径）。
        let mut session = Self::new(setup, seed)?;
        if runtime_groups == 0 {
            return Err(SessionError::InvalidSetup(
                crate::error::ValidationFault::bare(1001),
            ));
        }
        session.runtime_group_count = runtime_groups;
        Ok(session)
    }

    pub fn new_with_compute(
        setup: SessionSetup,
        seed: u64,
        compute: std::sync::Arc<crate::compute::ComputeContext>,
    ) -> Result<GameSession, SessionError> {
        // T3 批四·staged 决策槽防串扰：libtest 复用线程，上一用例残留的
        // staged 批不得泄漏进本会话的 produce（cfg(test) 适配面专属）。
        #[cfg(test)]
        crate::session::pipeline::staged_decision::clear();
        Self::new_configured(setup, seed, 10_000, compute)
    }

    pub fn compute_context(&self) -> &std::sync::Arc<crate::compute::ComputeContext> {
        &self.compute
    }

    /// 验证/测试专用：把克隆会话重绑到实验用的执行上下文（按线程数对比执行边界）。
    /// 生产路径的资源所有权不经过此入口；不影响业务状态与存档。
    #[cfg(any(test, feature = "verification-harness"))]
    pub fn rebind_compute_for_verification(
        &mut self,
        compute: std::sync::Arc<crate::compute::ComputeContext>,
    ) {
        self.compute = compute;
    }

    /// Creates a fresh session with a validated diagnostic-only company-event multiplier.
    /// The multiplier is not saved and normal construction always uses 10,000 bp.
    pub fn new_with_company_event_multiplier(
        setup: SessionSetup,
        seed: u64,
        event_multiplier_bp: u16,
    ) -> Result<GameSession, SessionError> {
        Self::new_configured(
            setup,
            seed,
            event_multiplier_bp,
            crate::compute::ComputeContext::shared_default()?,
        )
    }

    fn new_configured(
        setup: SessionSetup,
        seed: u64,
        event_multiplier_bp: u16,
        compute: std::sync::Arc<crate::compute::ComputeContext>,
    ) -> Result<GameSession, SessionError> {
        if !matches!(event_multiplier_bp, 5_000 | 10_000 | 20_000) {
            // fault1027: 公司事件倍率只允许 5000/10000/20000 bp。ctx[0] = 实际倍率（bp）。
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1027,
                vec![u64::from(event_multiplier_bp)],
            )));
        }
        setup.validate()?;
        // 股票目录（ADR 0041）：按代码升序分配 id，id 序即代码序；
        // 重复代码在此显式报错，绝不静默去重。
        let stocks = setup.stock_catalog()?;
        let mut markets = BTreeMap::new();
        let mut price_history = BTreeMap::new();
        let mut market_minute_closes = BTreeMap::new();
        let mut market_minute_bars = BTreeMap::new();
        for (spec_index, s) in setup.stocks.iter().enumerate() {
            // 边界代码 → 数值 id；目录刚由同一批 specs 构造，查不到即内部不变量破损。
            // 1002：规格代码未入目录；ctx[0]=规格下标。
            let id = stocks.id(&s.code.0).ok_or_else(|| {
                SessionError::InvalidSetup(ValidationFault::new(1002, vec![spec_index as u64]))
            })?;
            markets.insert(id, Market::new(id, s.initial_price, s.limit_pct, s.tick)?);
            price_history.insert(id, VecDeque::new());
            market_minute_closes.insert(id, Vec::new());
            market_minute_bars.insert(id, Vec::new());
        }
        let daily_candles = generate_preset_daily_candles(&setup, &stocks, seed)?;
        let mut accounts = AccountBook::default();
        accounts.insert(
            AccountId(0),
            Account::new(
                AccountId(0),
                AccountKind::Player,
                setup.config.starting_cash,
            ),
        );
        let mut history_reads = AccountPagedMap::default();
        history_reads.insert(
            AccountId(0),
            crate::experience::PersonalHistoryReadLedger::default(),
        );
        let rng = SplitMix64::new(seed);
        let civil_clock = CivilClock::new_for_exchanges(
            setup.start_date,
            setup
                .stocks
                .iter()
                .map(|stock| session_calendar_exchange(stock.exchange)),
        )?;
        let (companies, library) =
            company_assembly::assemble_selected(&setup, seed, event_multiplier_bp)?;
        let issuer_repurchase_enabled_at_creation =
            setup.issuer_repurchase_enabled && companies.company_system().is_some();
        let seeded_through = library.latest_published_instant();
        let mut civil_clock = civil_clock;
        // 公司 due 单一 authority 后，装配边界仍按本局冻结日历校验全部待办 horizon。
        if let Some(legacy) = companies.legacy() {
            for due in legacy.operations.scheduler().pending() {
                civil_clock.validate_due_horizon(due.due_date)?;
            }
        }
        let disclosures = DisclosureDispatch::new(seeded_through);
        disclosures.install(&mut civil_clock);
        let market_calendar_source = Self::calendar_source_for(&setup, &stocks, &civil_clock)?;
        let mut sess = GameSession {
            market_calendar_source,
            market_calendar_day: None,
            compute,
            ingress: None,
            revision: std::sync::atomic::AtomicU64::new(0),
            report_correction_epoch: std::sync::Arc::new(()),
            poison: None,
            fresh_initial_allocation: true,
            published_session_index: None,
            archive_terminal_plans: false,
            #[cfg(test)]
            injected_failure: None,
            #[cfg(test)]
            post_shadow_failure: None,
            #[cfg(test)]
            runtime_install_failure: false,
            runtime_driver: None,
            runtime_group_count: DEFAULT_NEW_RUNTIME_GROUP_COUNT,
            runtime_authority_epoch: 0,
            runtime_authority_identity: std::sync::Arc::new(()),
            runtime_external_authority: std::sync::Weak::new(),
            runtime_installed_market_close: None,
            serial_committed_market_close: None,
            runtime_mirror_install_sequence: 0,
            runtime_mirror_origin: None,
            runtime_publication_generation: 0,
            information_check_floor: None,
            runtime_discard_driver_flag: false,
            state: CommittableSessionState {
                #[cfg(feature = "simulation-diagnostics")]
                causal: crate::diagnostics::causal::CausalCollector::default(),
                runtime_information_authority: false,
                validated_config: setup.config.clone(),
                // B3 远程登录：单人新局以 local-owner（账户 0）起步；共享市场
                // 由宿主按 bind_market_creator/join_market 扩展成员。
                memberships: MarketMembershipState::local_owner(setup.config.starting_cash),
                setup,
                stocks,
                rng,
                seed,
                markets,
                accounts,
                history_reads,
                price_history,
                market_minute_closes,
                market_minute_bars,
                retained_market_days: Vec::new(),
                candle_book: SessionCandleBook::new(daily_candles, BTreeMap::new()),
                pending_player: Vec::new(),
                ingress_receipt_cursors: IngressReceiptCursors::default(),
                npc_attention: AccountPagedMap::default(),
                retail_experience: AccountPagedMap::default(),
                desk_book_mirror: BTreeMap::new(),
                runtime_desk_serial_cursors: Vec::new(),
                npc_order_lifecycles: Vec::new(),
                last_retail_decisions: Vec::new(),
                last_retail_order_events: Vec::new(),
                #[cfg(feature = "simulation-diagnostics")]
                npc_decision_traces:
                    crate::diagnostics::decision_trace::NpcDecisionTraceCollector::default(),
                attention_scheduler: NpcAttentionScheduler::default(),
                runtime_heap_dirty: false,
                runtime_resting_snapshot: None,
                runtime_account_undo: Vec::new(),
                runtime_account_undo_ids: std::collections::HashSet::new(),
                runtime_attention_undo: Vec::new(),
                runtime_attention_undo_ids: std::collections::HashSet::new(),
                runtime_heap_undo: None,
                runtime_belief_undo: Vec::new(),
                runtime_belief_undo_ids: std::collections::HashSet::new(),
                runtime_retail_undo: Vec::new(),
                runtime_retail_undo_ids: std::collections::HashSet::new(),
                runtime_receipts_undo: Vec::new(),
                runtime_receipts_undo_ids: std::collections::HashSet::new(),
                runtime_history_undo: Vec::new(),
                runtime_history_undo_ids: std::collections::HashSet::new(),
                runtime_mirror_undo: None,
                runtime_plans_undo: None,
                runtime_envelope_undo: None,
                runtime_lifecycles_undo: None,
                runtime_retail_diag_undo: None,
                companies,
                report_corrections: ReportCorrectionStatus {
                    pending: Vec::new(),
                    completed: BTreeMap::new(),
                },
                library: std::sync::Arc::new(library),
                disclosures,
                plans: crate::plans::PlanBook::default(),
                urgency_policy: crate::plans::UrgencyPolicy::default(),
                belief_participants: AccountPagedMap::default(),
                envelope_ledger: pipeline::EnvelopeLedger::new(0, [])
                    .expect("an empty envelope ledger is valid"),
                retail_projection_seen: pipeline::RetailProjectionSeen::default(),
                next_receipt_base: 0,
                personal_trade_confirmations: BTreeMap::new(),
                receipt_watermark: 0,
                next_order_id: 1,
                tick: 0,
                day_start_tick: 0,
                day_actual_start_tick: 0,
                pending_day_timing: None,
                day: 0,
                seq: 0,
                civil_clock,
                etf_market_maker: None,
                etf_custody: None,
                stabilization_state: None,
                dynamic_listings: BTreeMap::new(),
            },
        };
        let mode = pipeline::phase::PhasePolicy::capture(&sess).matching_mode();
        for market in sess.state.markets.values_mut() {
            market
                .set_matching_mode(mode)
                .expect("新局空簿可以进入配置交易阶段");
        }
        let pairs = (sess.state.setup.config.strategy_mode == crate::StrategyMode::Simple)
            .then(|| simple_opening::pairs(&sess.state.setup, seed));
        sess.populate_npcs(AccountKind::Retail, pairs.as_deref())?;
        sess.populate_npcs(AccountKind::Inst, pairs.as_deref())?;
        sess.populate_npcs(AccountKind::Hot, pairs.as_deref())?;
        let mut next_special_account_id = {
            let npc_count = u64::from(sess.state.setup.npcs.retail_count)
                + u64::from(sess.state.setup.npcs.inst_count)
                + u64::from(sess.state.setup.npcs.hot_count);
            npc_count.saturating_add(1)
        };
        if issuer_repurchase_enabled_at_creation {
            // 发行人回购专用账户（ADR-0038，B4b）：确定性创建于 NPC 序列之后
            // （id = npc_count + 1），零现金起步；获批回购计划按额度合成入账
            // （执行通道随 B4d 接线）。名册身份为 IssuerTreasury。在 seed_float
            // 之前开立——split_float 按三类 NPC 分桶，专户自然不参与分配。
            let repurchase_id = AccountId(next_special_account_id);
            next_special_account_id = next_special_account_id.saturating_add(1);
            sess.accounts_insert_with_history_reads(
                repurchase_id,
                Account::new(repurchase_id, AccountKind::IssuerRepurchase, Money::ZERO),
            );
        }
        if let Some(etf_cfg) = sess.state.setup.etf_market.clone() {
            let etf_spec = sess
                .state
                .setup
                .stocks
                .iter()
                .find(|s| s.code == etf_cfg.etf_code)
                .expect("setup 校验已保证 ETF 规格存在")
                .clone();
            let etf_initial_price = etf_spec.initial_price;
            // 构建真实 ETF 托管专户与 PCF：开局 ETF 流通份额 100% 由成份股初始流通盘划转锁仓铸造。
            let initial_prices: BTreeMap<StockCode, Money> = sess
                .state
                .setup
                .stocks
                .iter()
                .map(|s| (s.code.clone(), s.initial_price))
                .collect();
            let etf_float_u64 = u64::from(etf_spec.float_shares);
            let constituent_floats: std::collections::BTreeMap<StockCode, u64> = sess
                .state
                .setup
                .stocks
                .iter()
                .map(|s| (s.code.clone(), u64::from(s.float_shares)))
                .collect();
            let basket_unit_shares = crate::etf::derive_min_basket_unit_shares(
                &etf_cfg.constituents,
                &initial_prices,
                &constituent_floats,
                etf_initial_price,
                etf_float_u64,
            )
            .map_err(|err| match err {
                crate::etf::CustodyError::InsufficientShares => {
                    SessionError::InvalidSave(ValidationFault::bare(3024))
                }
                _ => SessionError::InvalidSave(ValidationFault::bare(3023)),
            })?;
            let initial_baskets = etf_float_u64 / basket_unit_shares;
            let pcf = crate::etf::derive_pcf_from_weights(
                &etf_cfg.constituents,
                &initial_prices,
                etf_initial_price,
                basket_unit_shares,
            )
            .map_err(|_| SessionError::InvalidSave(ValidationFault::bare(3023)))?;
            let vault = crate::etf::EtfCustodyVault::from_initial_baskets(
                etf_cfg.etf_code.clone(),
                basket_unit_shares,
                pcf,
                initial_baskets,
            )
            .map_err(|_| SessionError::InvalidSave(ValidationFault::bare(3023)))?;
            // 严检每只成份股初始流通盘足以覆盖开局托管锁仓，绝不凭空造股。
            for (c_code, &locked) in &vault.locked_constituents {
                let c_float = sess
                    .state
                    .setup
                    .stocks
                    .iter()
                    .find(|s| &s.code == c_code)
                    .map(|s| s.float_shares)
                    .unwrap_or(0);
                if locked > u64::from(c_float) {
                    return Err(SessionError::InvalidSave(ValidationFault::bare(3024)));
                }
            }
            sess.state.etf_custody = Some(vault);

            let mm_id = AccountId(next_special_account_id);
            next_special_account_id = next_special_account_id.saturating_add(1);
            // 基金公司零自有现金、零自有库存：代持代管，涨跌差价由 ETF 持有人承担。
            let mm_acc = Account::new(mm_id, AccountKind::EtfMarketMaker, Money::ZERO);
            sess.accounts_insert_with_history_reads(mm_id, mm_acc);
            sess.state.etf_market_maker = Some(crate::etf::EtfMarketMakerState::new());
        }
        if let Some(stab_cfg) = sess.state.setup.stabilization_fund.clone() {
            let target_id = sess
                .state
                .stocks
                .id(&stab_cfg.target_code.0)
                .expect("setup 校验已保证平准基金标的入目录");
            let target_initial_price = sess
                .state
                .setup
                .stocks
                .iter()
                .find(|s| s.code == stab_cfg.target_code)
                .expect("setup 校验已保证平准基金标的规格存在")
                .initial_price;
            let stab_id = AccountId(next_special_account_id);
            let mut stab_acc = Account::new(
                stab_id,
                AccountKind::StabilizationFund,
                stab_cfg.initial_cash,
            );
            if stab_cfg.initial_shares > 0 {
                stab_acc.grant_position(
                    target_id,
                    stab_cfg.initial_shares,
                    target_initial_price,
                )?;
            }
            sess.accounts_insert_with_history_reads(stab_id, stab_acc);
            let mut state = crate::etf::StabilizationState::new(
                target_initial_price,
                stab_cfg.initial_cash,
                stab_cfg.initial_shares,
            );
            state.turnover_day = Some(sess.civil_date());
            sess.state.stabilization_state = Some(state);
        }
        if pairs.is_none() {
            sess.seed_float()?; // Simple 定向底仓已在开户时一次分完。
        }
        // 开局自动装配公司行为基础（N2a 决策，产品默认开启）：名册 + 注册资本
        // 法定事实 + 按三层税制模式的个人税账。任一步失败显式失败（铁律二）。
        if sess.state.setup.auto_corporate_foundation && sess.state.companies.system_arc().is_some()
        {
            sess.assemble_corporate_foundation()?;
        }
        sess.initialize_retail_experience()?;
        sess.reconcile_institutional_holdings()?;
        // 日界不提前生成日内请求，首个 tick 在隔离 shadow 上基于日结后的版本准备。
        // 因此休市日日结和交易日日结都能产生不含待处理请求的公共存档。
        Ok(sess)
    }

    /// 账户入册（含个人历史读取台账占位）：构造期回购专户开立用，
    /// 保证 snapshot.accounts 与 history_reads 键位一致（web 存档解析器的
    /// exact 契约；B3 成员补建路径不经此 helper——成员账户走惰性台账）。
    fn accounts_insert_with_history_reads(&mut self, id: AccountId, account: Account) {
        self.state.accounts.insert(id, account);
        if !self.state.history_reads.contains_key(&id) {
            self.state
                .history_reads
                .insert(id, crate::experience::PersonalHistoryReadLedger::default());
        }
    }

    /// 开局自动装配公司行为基础（N2a，基 18725d07 同名方法；调用前提=
    /// 公司线在场且初始筹码分配已完成）：
    ///
    /// 对每家 Simple 上市公司：
    /// 1. 按分配结果（NPC 账户真实持仓 lot）构建**全流通名册**——无发行人
    ///    自持股（Simple 无发行人真实账户，自持股语义留给 Simulation 分支）；
    ///    未分配余量（总股本 − 流通盘）登记为单一具名外部股东（无游戏账户、
    ///    不参与交易），发行股数守恒由 `configure_registry` 既有校验承担；
    /// 2. 按 `par_value_per_share` 推定注册资本法定事实（注册资本 = 面值 ×
    ///    总股本），走 `define_dividend_legal_facts` 既有 bind-once 路径；
    /// 3. 税账按三层税制模式自动开账（`configure_cash_dividend_tax_book`
    ///    既有逻辑）：仅 `AShareIndividual` 为「个人」身份持有人自动开
    ///    `IndividualPublicMarket` 税账；`FlatWithholding`/`Exempt` 不开。
    ///
    /// 全部复用既有状态机入口，不复制任何校验；任何失败原样上抛，整个
    /// 新局创建失败，不留半装配状态。
    fn assemble_corporate_foundation(&mut self) -> Result<(), SessionError> {
        let par_cents = self
            .state
            .setup
            .par_value_per_share
            .expect("setup 校验已保证公司局面值为正")
            .cents();
        // 名册结算日取开局自然日的**前一自然日**：`close_registries_through`
        // （B4c）只推进 (settled_on, through] 区间，开局日自身的成交也要进入
        // 名册日结；批次取得日同取该日（开局前的筹码分配，早于任何交易日）。
        let settled_on = self.civil_date().prev().map_err(|_error| {
            // fault1058: 开局自动装配无法回退自然日（开局日为日历下界）。
            // ctx = [开局日期 ymd]。
            let (y, m, d) = self.civil_date().ymd();
            SessionError::InvalidSetup(ValidationFault::new(
                1058,
                vec![crate::error::ymd_context(y, m, d)],
            ))
        })?;
        // 先按股票建名册（同一容器事务内逐只推进；任一失败显式失败）。
        let specs = self.state.setup.stocks.clone();
        for spec in specs {
            // 宽基 ETF 是基金份额而非上市公司股本，不装配公司名册与注册资本事实。
            if spec.category.is_etf() {
                continue;
            }
            // 账户持仓按数值 StockId 键（ADR 0041）；公司域按字符串 StockCode 键
            //（B4a 域保持）——本函数内两域经目录互译。
            let stock_id = self
                .state
                .stocks
                .id(&spec.code.0)
                .expect("setup 校验已保证代码入目录");
            let issuer = self
                .state
                .companies
                .system_arc()
                .expect("调用前提：公司线在场")
                .issuers()
                .issuer_of(&spec.code)
                .ok_or_else(|| {
                    // fault1059: 股票缺少发行人身份，无法装配名册。ctx=[StockId]。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1059,
                        vec![u64::from(stock_id.0)],
                    ))
                })?;
            let mut granted: u64 = 0;
            let mut holdings = Vec::new();
            let account_ids: Vec<AccountId> = self.state.accounts.keys().copied().collect();
            for account in account_ids {
                let qty = u64::from(
                    self.state.accounts[&account]
                        .positions()
                        .get(&stock_id)
                        .map(|position| position.qty())
                        .unwrap_or(0),
                );
                if qty == 0 {
                    continue;
                }
                granted = granted.checked_add(qty).ok_or_else(|| {
                    // fault1060: 初始筹码分配总量溢出 u64。ctx=[StockId]。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1060,
                        vec![u64::from(stock_id.0)],
                    ))
                })?;
                holdings.push(crate::company::share_registry::ShareHolding {
                    holder: crate::company::share_registry::HolderId::Account(account),
                    lots: vec![crate::company::share_registry::ShareLot {
                        id: format!("initial:{}:{}", spec.code.0, account.0),
                        qty,
                        acquired_on: settled_on,
                        source:
                            crate::company::share_registry::AcquisitionSource::InitialAllocation {
                                evidence: format!(
                                    "session-auto:initial-allocation:{}",
                                    spec.code.0
                                ),
                            },
                        restriction: crate::company::share_registry::ShareRestriction::Unrestricted,
                    }],
                });
            }
            let remainder = spec.total_shares.checked_sub(granted).ok_or_else(|| {
                // fault1060: 初始筹码分配总量超过总股本。ctx=[StockId, 分配量, 总股本]。
                SessionError::InvalidSetup(ValidationFault::new(
                    1060,
                    vec![u64::from(stock_id.0), granted, spec.total_shares],
                ))
            })?;
            if remainder > 0 {
                // 全流通口径的未分配余量：登记为单一具名外部股东（非发行人
                // 自持股）。外部股东无游戏账户、不参与交易、不代扣，其分红
                // 走既有外部回执事实。
                holdings.push(crate::company::share_registry::ShareHolding {
                    holder: crate::company::share_registry::HolderId::External(format!(
                        "session-auto:founding:{}",
                        spec.code.0
                    )),
                    lots: vec![crate::company::share_registry::ShareLot {
                        id: format!("initial:{}:founding", spec.code.0),
                        qty: remainder,
                        acquired_on: settled_on,
                        source:
                            crate::company::share_registry::AcquisitionSource::InitialAllocation {
                                evidence: format!(
                                    "session-auto:initial-allocation:{}:founding",
                                    spec.code.0
                                ),
                            },
                        restriction: crate::company::share_registry::ShareRestriction::Unrestricted,
                    }],
                });
            }
            let registry = crate::company::share_registry::ShareRegistry::new(
                spec.code.clone(),
                issuer,
                spec.total_shares,
                settled_on,
                holdings,
            )
            .map_err(|_error| {
                // fault1061: 开局自动名册装配失败（域内校验拒绝）。
                // 槽0 待 C 批数值化（原文本为内层 ShareRegistryError 文本）。
                SessionError::InvalidSetup(ValidationFault::new(1061, vec![0]))
            })?;
            // 走既有容器写入面（勾稽账户持仓/发行人身份/开个人税账）。
            // 持仓 StockId → 公司域 StockCode（目录互译；持仓只含目录内股票）。
            let positions = self
                .state
                .accounts
                .iter()
                .map(|(id, account)| {
                    (
                        *id,
                        account
                            .positions()
                            .iter()
                            .map(|(held_id, position)| {
                                (
                                    StockCode(
                                        self.state
                                            .stocks
                                            .code(*held_id)
                                            .expect("持仓股票必在目录内")
                                            .to_owned(),
                                    ),
                                    u64::from(position.qty()),
                                )
                            })
                            .collect(),
                    )
                })
                .collect();
            let issuers = self
                .state
                .companies
                .system_arc()
                .expect("调用前提：公司线在场")
                .issuers()
                .clone();
            let mut candidate = self
                .state
                .companies
                .corporate_actions()
                .cloned()
                .expect("公司局构造起点已初始化容器");
            candidate
                .configure_registry(registry.clone(), &positions, &issuers)
                .map_err(|_error| {
                    // fault1061: 开局自动名册装配失败（容器勾稽拒绝）。
                    // 槽0 待 C 批数值化（原文本为容器错误文本）。
                    SessionError::InvalidSetup(ValidationFault::new(1061, vec![0]))
                })?;
            if self.state.setup.dividend_tax_mode
                == Some(crate::company::cash_dividend_tax::CashDividendTaxMode::AShareIndividual)
            {
                let personal_accounts: Vec<AccountId> = registry
                    .holdings()
                    .iter()
                    .filter_map(|holding| {
                        let crate::company::share_registry::HolderId::Account(account) =
                            &holding.holder
                        else {
                            return None;
                        };
                        Some(*account)
                    })
                    .filter(|account| {
                        matches!(
                            corporate_actions::taxpayer_identity_of_kind(
                                self.state
                                    .accounts
                                    .get(account)
                                    .expect("configure_registry 已验证名册持有人账户存在")
                                    .kind()
                            ),
                            corporate_actions::TaxpayerIdentity::Personal
                        )
                    })
                    .collect();
                for account in personal_accounts {
                    candidate
                        .configure_cash_dividend_tax_book(
                            account,
                            registry.stock().clone(),
                            crate::company::cash_dividend_tax::DividendTaxProfile::IndividualPublicMarket,
                        )
                        .map_err(|_error| {
                            // fault1061: 个人税账自动开账失败。
                            // 槽0 待 C 批数值化（原文本为容器错误文本）。
                            SessionError::InvalidSetup(ValidationFault::new(1061, vec![0]))
                        })?;
                }
            }
            *self
                .state
                .companies
                .corporate_actions_mut()
                .expect("公司局已持有行为容器") = candidate;
        }
        // 名册全部就位后，按面值推定各发行人的注册资本法定事实（bind-once）。
        let system = std::sync::Arc::make_mut(
            self.state
                .companies
                .system_arc_mut()
                .expect("调用前提：公司线在场"),
        );
        let issuer_ids: Vec<crate::company::CompanyId> =
            system.issuers().iter().map(|(id, _)| *id).collect();
        for issuer in issuer_ids {
            let stock = system
                .issuers()
                .get(&issuer)
                .and_then(|issuer| issuer.listed_stock.clone())
                .ok_or_else(|| {
                    // fault1059: 发行人缺少上市证券，无法推定注册资本。
                    // ctx=[CompanyId]。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1059,
                        vec![u64::from(issuer.0)],
                    ))
                })?;
            let total_shares = self
                .state
                .setup
                .stocks
                .iter()
                .find(|spec| spec.code == stock)
                .map(|spec| spec.total_shares)
                .ok_or_else(|| {
                    // fault1059: 发行人的上市证券不在 setup 股票清单内。
                    // ctx=[CompanyId]。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1059,
                        vec![u64::from(issuer.0)],
                    ))
                })?;
            let registered_capital_cents = i128::from(par_cents)
                .checked_mul(i128::from(total_shares))
                .ok_or_else(|| {
                    // fault1057: 注册资本（面值×总股本）溢出（setup 校验已防御，
                    // 此处复验兜底）。ctx=[面值分, 总股本]。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1057,
                        vec![par_cents.unsigned_abs(), total_shares],
                    ))
                })?;
            system
                .define_dividend_legal_facts(
                    &issuer,
                    crate::accounting::AccountingAmount::from_cents(registered_capital_cents),
                    format!(
                        "session-auto:registered-capital:par-cents={par_cents}:shares={total_shares}"
                    ),
                )
                .map_err(|_error| {
                    // fault1062: 注册资本法定事实装配失败（bind-once 冲突等）。
                    // ctx=[CompanyId]；槽1 待 C 批数值化（原文本为域错误文本）。
                    SessionError::InvalidSetup(ValidationFault::new(
                        1062,
                        vec![u64::from(issuer.0)],
                    ))
                })?;
        }
        Ok(())
    }

    fn account_equity(&self, id: AccountId) -> Result<Money, MoneyError> {
        let account = self
            .state
            .accounts
            .get(&id)
            .expect("equity may only be computed for an existing account");
        account
            .positions()
            .iter()
            .try_fold(account.cash(), |total, (code, position)| {
                let price = self
                    .state
                    .markets
                    .get(code)
                    .unwrap_or_else(|| panic!("account {} holds unknown stock {}", id.0, code.0))
                    .last_price();
                total.add(price.mul_shares(position.qty())?)
            })
    }

    pub fn current_market_minute(&self) -> u64 {
        let day_start = u64::from(self.state.day)
            .checked_mul(u64::from(GAME_INTRADAY_MINUTES_PER_DAY))
            .expect("u32 session day times 240 fits u64");
        let day_tick = self.day_tick();
        let continuous_ticks_per_day = self
            .state
            .setup
            .ticks_per_day
            .saturating_sub(self.state.setup.auction_ticks)
            .saturating_sub(self.state.setup.closing_auction_ticks);
        let completed = completed_market_minute_count(
            day_tick
                .saturating_sub(self.state.setup.auction_ticks)
                .min(continuous_ticks_per_day),
            continuous_ticks_per_day,
        )
        .expect("validated session timing maps to market minutes");
        day_start + u64::from(completed)
    }

    fn initialize_retail_experience(&mut self) -> Result<(), SessionError> {
        let market_minute = self.current_market_minute();
        let moment = crate::experience::ExperienceMoment {
            civil_date: self.state.civil_clock.current_date(),
            market_minute,
            trading_day: u64::from(self.state.day),
        };
        let retail_ids: Vec<_> = self
            .state
            .accounts
            .iter()
            .filter_map(|(id, account)| (account.kind() == AccountKind::Retail).then_some(*id))
            .collect();
        for id in retail_ids {
            let equity = self.account_equity(id)?;
            let mut experience = if equity.cents() > 0 {
                RetailExperienceState::new(equity)?
            } else {
                RetailExperienceState::without_equity_reference()
            };
            let holdings: Vec<_> = self.state.accounts[&id]
                .positions()
                .iter()
                .map(|(code, position)| {
                    let current = self.state.markets[code].last_price();
                    (
                        *code,
                        position.cost_price().filter(|price| price.cents() > 0),
                        current,
                    )
                })
                .collect();
            for (code, reference, current) in holdings {
                experience.initialize_holding_dated(&code, reference, current, moment)?;
            }
            self.state.retail_experience.insert(id, experience);
        }
        Ok(())
    }

    fn reconcile_institutional_holdings(&mut self) -> Result<(), SessionError> {
        let account_ids: Vec<_> = self
            .state
            .belief_participants
            .iter()
            .filter_map(|(id, participant)| {
                matches!(
                    participant.belief().profile(),
                    StrategyProfile::Institution(_)
                )
                .then_some(*id)
            })
            .collect();
        let moment = crate::experience::ExperienceMoment {
            civil_date: self.state.civil_clock.current_date(),
            market_minute: self.current_market_minute(),
            trading_day: u64::from(self.state.day),
        };
        for account_id in account_ids {
            let held: Vec<_> = self.state.accounts[&account_id]
                .positions()
                .iter()
                .map(|(code, position)| {
                    (
                        *code,
                        position.cost_price().filter(|price| price.cents() > 0),
                        self.state.markets[code].last_price(),
                    )
                })
                .collect();
            let held_codes: BTreeSet<_> = held.iter().map(|(code, _, _)| *code).collect();
            let mut participant = self
                .state
                .belief_participants
                .remove(&account_id)
                .expect("collected institution experience account exists");
            let experience = participant.belief_mut().experience_mut();
            let stale_codes: BTreeSet<_> = experience
                .feedback
                .stocks
                .keys()
                .chain(experience.stocks.keys())
                .filter(|code| !held_codes.contains(*code))
                .cloned()
                .collect();
            for code in stale_codes {
                experience.clear_stale_institutional_holding(&code);
            }
            for (code, reference, current_price) in held {
                if experience.feedback.stocks.contains_key(&code) {
                    if experience.feedback.stocks[&code]
                        .institutional_fees_paid
                        .is_none()
                    {
                        // fault1029: 机构持仓缺乏费用史（institutional_fees_paid 缺失）。
                        // ctx[0] = AccountId，ctx[1] = StockId。
                        return Err(SessionError::InvalidSave(ValidationFault::new(
                            1029,
                            vec![account_id.0, u64::from(code.0)],
                        )));
                    }
                } else {
                    experience.initialize_institutional_holding_dated(
                        &code,
                        reference,
                        current_price,
                        moment,
                    )?;
                }
            }
            self.state
                .belief_participants
                .insert(account_id, participant);
        }
        Ok(())
    }

    #[cfg(test)]
    fn observe_retail_experience(&mut self, ids: &[AccountId]) -> Result<(), ExperienceError> {
        let market_minute = self.current_market_minute();
        let observations: Vec<_> = ids
            .iter()
            .filter(|id| self.state.retail_experience.contains_key(id))
            .map(|id| {
                let equity = self
                    .account_equity(*id)
                    .expect("validated account equity must remain representable");
                let positions: Vec<_> = self.state.accounts[id]
                    .positions()
                    .keys()
                    .map(|code| (*code, self.state.markets[code].last_price()))
                    .collect();
                (*id, equity, positions)
            })
            .collect();
        for (id, equity, positions) in observations {
            let experience = self
                .state
                .retail_experience
                .get_mut(&id)
                .expect("filtered retail experience must exist");
            if equity.cents() > 0 {
                experience.observe_equity(equity)?;
            }
            let held: BTreeSet<_> = positions.iter().map(|(code, _)| *code).collect();
            for (code, price) in positions {
                experience.observe_position(&code, price, market_minute)?;
            }
            experience.prune_watchlist(&held);
        }
        Ok(())
    }

    /// 当前是否处于可开始交易且尚未撮合的干净开盘前边界（非已收盘待日结、非休市日）。
    pub fn is_at_pre_open_boundary(&self) -> bool {
        if self.day_tick() != 0 {
            return false;
        }
        let Ok(day) = self.prepare_market_calendar_day() else {
            return false;
        };
        let model = day.day_model();
        model.shared_trading_on_date()
            && u64::from(self.state.day) == model.shared_sessions_before_date()
    }

    /// 在干净的开盘前边界（`is_at_pre_open_boundary()`、无活动日 K、无在途委托）动态挂牌一只新股（IPO）。
    ///
    /// 核心约束（不破坏既有 `StockId` 序与全市场守恒）：
    /// - 新证券代码必须严格大于既有全部证券代码，确保既有 `StockId` 永不漂移；
    /// - 暂不支持通过该入口动态挂牌 ETF（ETF 需托管专户与 PCF）；
    /// - 暂不支持限售股锁仓字段与 IPO 首 5 日无涨跌幅（首日起按所属板块常规涨跌幅撮合）；
    /// - 初始定向持仓（`initial_holders`）之和加上 `spec.float_shares` 不得超过 `spec.total_shares`；
    /// - `spec.float_shares` 按本局 `float_allocation` 规则分配给现有 NPC（散户/机构/游资），确保上市首日有真实撮合流动性。
    pub fn list_stock(
        &mut self,
        spec: StockSpec,
        initial_holders: &[(AccountId, u64)],
    ) -> Result<StockId, SessionError> {
        self.list_stock_with(spec, initial_holders, |_| Ok(()))
            .map(|(id, ())| id)
    }

    /// 在独立候选上完成配股、经历和调用方的只读投影。失败不改变名册、RNG、入口或旧 driver。
    fn list_stock_with<T>(
        &mut self,
        spec: StockSpec,
        initial_holders: &[(AccountId, u64)],
        project: impl FnOnce(&Self) -> Result<T, SessionError>,
    ) -> Result<(StockId, T), SessionError> {
        self.require_healthy()?;
        if self.state.setup.config.strategy_mode == crate::StrategyMode::Simple {
            // fault1077：此入口只给现有名册配股，无法为新股同时建立独立双户。
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1077)));
        }
        if self.has_current_external_runtime_authority() {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1036, vec![1])));
        }
        if !self.is_at_pre_open_boundary() || !self.state.candle_book.active().is_empty() {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1036, vec![2])));
        }
        if self
            .state
            .markets
            .values()
            .any(|m| !m.resting_orders().is_empty())
        {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1036, vec![3])));
        }
        if self.state.setup.stocks.len() >= (1usize << 21) - 1 {
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1035)));
        }
        // 新代码必须严格大于既有最大代码，确保 StockCatalog 按代码排序时既有 StockId 不发生位移。
        if self
            .state
            .setup
            .stocks
            .iter()
            .any(|existing| spec.code.0 <= existing.code.0)
        {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1016, vec![0])));
        }
        if spec.initial_price.cents() <= 0 {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1036, vec![4])));
        }
        if spec.tick != Money::from_cents(1) {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1017, vec![0])));
        }
        if spec.total_shares == 0 {
            return Err(SessionError::InvalidSetup(ValidationFault::new(1018, vec![0])));
        }
        if spec.float_shares > spec.total_shares {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1019,
                vec![0, spec.float_shares, spec.total_shares],
            )));
        }
        if spec.category.is_etf() {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1022,
                vec![0, spec.category as u64],
            )));
        }
        let inferred_exchange = StockExchange::from_a_share_code(&spec.code)
            .map_err(|_| SessionError::InvalidSetup(ValidationFault::new(1020, vec![0])))?;
        if spec.exchange != inferred_exchange {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1021,
                vec![0, spec.exchange as u64, inferred_exchange as u64],
            )));
        }
        let is_chinext_code = matches!(&spec.code.0[..3], "300" | "301");
        if (spec.category == SecurityCategory::ChiNext) != is_chinext_code {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1022,
                vec![0, spec.category as u64],
            )));
        }
        if (spec.limit_pct - spec.category.limit_pct()).abs() > f64::EPSILON {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1023,
                vec![0, spec.category as u64],
            )));
        }
        // 新股所属交易所必须已被本局冻结日历覆盖。
        let cal_exchange = session_calendar_exchange(spec.exchange);
        let exchange_covered = self.state.setup.stocks.iter().any(|s| s.exchange == spec.exchange);
        if !exchange_covered {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1021,
                vec![0, spec.exchange as u64, u64::from(u8::MAX)],
            )));
        }
        // 校验定向持仓账户均存在且总股本守恒。
        let mut holder_total: u64 = 0;
        for &(acc_id, qty) in initial_holders {
            if !self.state.accounts.contains_key(&acc_id) {
                return Err(SessionError::InvalidSetup(ValidationFault::new(
                    1036,
                    vec![5, u64::from(acc_id.0)],
                )));
            }
            holder_total = holder_total.checked_add(qty).ok_or_else(|| {
                SessionError::InvalidSetup(ValidationFault::new(1019, vec![0, qty, spec.total_shares]))
            })?;
        }
        let allocated_total = holder_total.checked_add(spec.float_shares).ok_or_else(|| {
            SessionError::InvalidSetup(ValidationFault::new(
                1019,
                vec![0, spec.float_shares, spec.total_shares],
            ))
        })?;
        if allocated_total > spec.total_shares {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1019,
                vec![0, allocated_total, spec.total_shares],
            )));
        }

        let mut candidate = self.clone_for_runtime_handover()?;
        let new_id = candidate.prepare_listing(spec, initial_holders, cal_exchange)?;
        let projection = project(&candidate)?;

        // 候选已就绪，退役旧 driver 后只移交已验证的状态。共享入口始终由原会话持有。
        if let Some(cell) = self.runtime_driver.take() {
            let (old, lock_poisoned) = match cell.into_inner() {
                Ok(driver) => (driver, false),
                Err(poison) => (poison.into_inner(), true),
            };
            let stopped = old.stop_prepared_without_drain();
            if lock_poisoned || stopped.is_err() {
                let description = match stopped {
                    Ok(()) => "IPO 挂牌前旧 driver 锁 poison；已回收全部旧 worker".to_owned(),
                    Err(error) => {
                        format!("IPO 挂牌前旧 driver 退役失败，锁 poison={lock_poisoned}：{error}")
                    }
                };
                return Err(self
                    .poison_runtime_step(StepFatal::InvariantViolation {
                        location: "GameSession::list_stock".to_owned(),
                        description,
                    })
                    .into());
            }
        }
        self.state = candidate.state;
        self.market_calendar_source = candidate.market_calendar_source;
        self.market_calendar_day = None;
        self.mark_external_mutation();
        Ok((new_id, projection))
    }

    fn prepare_listing(
        &mut self,
        spec: StockSpec,
        initial_holders: &[(AccountId, u64)],
        cal_exchange: crate::calendar::CalendarExchange,
    ) -> Result<StockId, SessionError> {
        self.state.runtime_information_authority = false;
        self.state.desk_book_mirror.clear();

        // 计算该交易所自 start_date 至 current_date 之前已完成的交易日会话数。
        let cal = self.state.civil_clock.calendar();
        let current_date = self.state.civil_clock.current_date();
        let mut listed_after: u64 = 0;
        let mut probe = self.state.setup.start_date;
        if !cal.is_trading_day(cal_exchange, probe)? {
            probe = cal.next_trading_day(cal_exchange, probe)?;
        }
        while probe < current_date {
            listed_after = listed_after
                .checked_add(1)
                .ok_or_else(|| SessionError::InvalidSetup(ValidationFault::bare(1036)))?;
            probe = cal.next_trading_day(cal_exchange, probe)?;
        }

        self.state.setup.stocks.push(spec.clone());
        self.state.setup.validate()?;
        let next_catalog = self.state.setup.stock_catalog()?;
        let new_id = next_catalog
            .id(&spec.code.0)
            .ok_or_else(|| SessionError::InvalidSetup(ValidationFault::bare(1002)))?;
        let next_calendar_source =
            Self::calendar_source_for(&self.state.setup, &next_catalog, &self.state.civil_clock)?;

        let (next_companies, next_library) = match &self.state.companies {
            SessionCompanies::LegacyOperations(legacy) => {
                let (next_registry, next_ops, next_closing, next_library) =
                    crate::company::operations::CompanyOperations::append_dynamic_listed_company(
                        &legacy.registry,
                        &legacy.operations,
                        &legacy.closing,
                        &self.state.library,
                        crate::company::assembly::IssuerFacts {
                            code: &spec.code,
                            total_shares: spec.total_shares,
                        },
                        self.state.setup.start_date,
                        self.state
                            .setup
                            .report_frequency
                            .unwrap_or(crate::information::ReportFrequency::Quarterly),
                        self.state.seed,
                        10_000,
                    )
                    .map_err(|source| SessionError::InvalidSetup(source.0))?;
                (
                    SessionCompanies::LegacyOperations(company_state::LegacyCompanyState {
                        registry: std::sync::Arc::new(next_registry),
                        operations: std::sync::Arc::new(next_ops),
                        closing: std::sync::Arc::new(next_closing),
                        groups: legacy.groups.clone(),
                    }),
                    std::sync::Arc::new(next_library),
                )
            }
            SessionCompanies::CompanySystem(_) => {
                return Err(SessionError::InvalidSetup(ValidationFault::new(1036, vec![6])));
            }
        };

        self.state.stocks = next_catalog;
        self.state.companies = next_companies;
        self.state.library = next_library;
        self.market_calendar_source = next_calendar_source;
        self.market_calendar_day = None;

        self.state.markets.insert(
            new_id,
            Market::new(new_id, spec.initial_price, spec.limit_pct, spec.tick)?,
        );
        self.state.price_history.insert(new_id, VecDeque::new());
        self.state.market_minute_closes.insert(new_id, Vec::new());
        self.state.market_minute_bars.insert(new_id, Vec::new());
        self.state.candle_book.insert_empty_history(new_id);
        self.state
            .ingress_receipt_cursors
            .next_stock_ordinal
            .insert(new_id, 0);
        self.state
            .runtime_desk_serial_cursors
            .resize(self.state.setup.stocks.len(), 0);
        self.state.dynamic_listings.insert(new_id, listed_after);

        // 发放创始人/定向持仓。
        for &(acc_id, qty) in initial_holders {
            if qty == 0 {
                continue;
            }
            let acc = self
                .state
                .accounts
                .get_mut(&acc_id)
                .expect("已校验定向持仓账户存在");
            acc.grant_position(new_id, qty, spec.initial_price)?;
        }

        // 将公众流通股按本局 float_allocation 分配给现有普通 NPC（排除玩家、做市商与平准基金）。
        if spec.float_shares > 0 {
            let npc_ids: Vec<AccountId> = self
                .state
                .accounts
                .iter()
                .filter(|(id, acc)| {
                    id.0 != 0
                        && matches!(
                            acc.kind(),
                            AccountKind::Retail | AccountKind::Inst | AccountKind::Hot
                        )
                })
                .map(|(id, _)| *id)
                .collect();
            if !npc_ids.is_empty() {
                let allocation = self.state.setup.float_allocation.clone();
                let alloc = self.split_float(spec.float_shares, &npc_ids, &allocation);
                let moment = crate::experience::ExperienceMoment {
                    civil_date: self.state.civil_clock.current_date(),
                    market_minute: self.current_market_minute(),
                    trading_day: u64::from(self.state.day),
                };
                for (id, qty) in alloc {
                    if qty == 0 {
                        continue;
                    }
                    let acc = self.state.accounts.get_mut(&id).expect("分配对象已入册");
                    acc.grant_position(new_id, qty, spec.initial_price)?;
                    if acc.kind() == AccountKind::Retail {
                        if let Some(experience) = self.state.retail_experience.get_mut(&id) {
                            experience.initialize_holding_dated(
                                &new_id,
                                Some(spec.initial_price),
                                spec.initial_price,
                                moment,
                            )?;
                        }
                    }
                }
                self.reconcile_institutional_holdings()?;
            }
        }

        Ok(new_id)
    }

    /// 分配流通盘给 NPC（按 setup.float_allocation）。float_shares==0 或无 NPC 则跳过。
    ///
    /// 筹码守恒：Σ NPC 持仓 == float_shares（最后一个 NPC/最后一类 拿余量）。玩家不分配（新进场）。
    /// 类间与类内各自按配置采用随机或等比例策略；玩家始终不分配。
    fn seed_float(&mut self) -> Result<(), SessionError> {
        let npc_ids: Vec<AccountId> = self
            .state
            .accounts
            .keys()
            .copied()
            .filter(|id| id.0 != 0)
            .collect();
        if npc_ids.is_empty() {
            return Ok(());
        }
        for spec in self.state.setup.stocks.clone() {
            if spec.float_shares == 0 {
                continue;
            }
            let code = self
                .state
                .stocks
                .id(&spec.code.0)
                .expect("流通盘分配的股票必须已入目录");
            // 扣除已定向分配给 ETF 做市商和平准基金专户的初始底仓，保证流通盘严格守恒。
            let reserved_special: u64 = self
                .state
                .accounts
                .values()
                .filter(|acc| {
                    matches!(
                        acc.kind(),
                        AccountKind::EtfMarketMaker | AccountKind::StabilizationFund
                    )
                })
                .filter_map(|acc| acc.position(&code))
                .map(|pos| pos.qty())
                .sum();
            let reserved_custody: u64 = self
                .state
                .etf_custody
                .as_ref()
                .and_then(|v| v.locked_constituents.get(&spec.code).copied())
                .unwrap_or(0);
            let remaining_float = spec
                .float_shares
                .saturating_sub(reserved_special)
                .saturating_sub(reserved_custody);
            if remaining_float == 0 {
                continue;
            }
            let allocation = self.state.setup.float_allocation.clone();
            let alloc = self.split_float(remaining_float, &npc_ids, &allocation);
            let costs =
                initial_allocation::OpeningCosts::new(&self.state.candle_book.histories()[&code]);
            // 独立抽样，不改变后续股票的分配或盘中决策序列。
            let mut rng = SplitMix64::new(self.state.seed ^ stock_code_hash(&spec.code));
            for (id, qty) in alloc {
                if qty == 0 {
                    continue;
                }
                let acc = self.state.accounts.get_mut(&id).expect("分配对象已入册");
                let strategy = acc
                    .strategy()
                    .expect("持仓 NPC 已装配策略")
                    .production_state()
                    .expect("开局已验证 NPC 策略");
                let cost = costs.sample(&strategy, qty, self.state.setup.ticks_per_day, &mut rng);
                acc.grant_position(code, qty, cost)?;
            }
        }
        Ok(())
    }

    /// 按类间与类内配置分配流通盘，整数股数严格守恒。
    ///
    /// 缺类（该种类无 NPC）自动剔除并重归一化（其比例分摊给剩余种类）。最后一类拿整体余量
    /// → 全局精确守恒。f64 仅用于「比例归一」（股数分配，非金额）；最终量 u32。
    fn split_float(
        &mut self,
        float: u64,
        npc_ids: &[AccountId],
        allocation: &FloatAllocation,
    ) -> Vec<(AccountId, u64)> {
        let mut by_kind: [(AccountKind, Vec<AccountId>); 3] = [
            (AccountKind::Retail, Vec::new()),
            (AccountKind::Inst, Vec::new()),
            (AccountKind::Hot, Vec::new()),
        ];
        for id in npc_ids.iter().copied() {
            let kind = self.state.accounts[&id].kind();
            for entry in by_kind.iter_mut() {
                if entry.0 == kind {
                    entry.1.push(id);
                    break;
                }
            }
        }
        let nonempty: Vec<usize> = by_kind
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.1.is_empty())
            .map(|(i, _)| i)
            .collect();

        let kind_budgets = match &allocation.between_kinds {
            BetweenKindDistribution::Random => {
                let slots: Vec<AccountId> = nonempty
                    .iter()
                    .map(|index| AccountId(*index as u64))
                    .collect();
                self.split_random(float, &slots)
                    .into_iter()
                    .map(|(_, qty)| qty)
                    .collect()
            }
            BetweenKindDistribution::Percentage { retail, inst, hot } => {
                let weights = [*retail, *inst, *hot];
                split_by_weights(
                    float,
                    &nonempty
                        .iter()
                        .map(|index| weights[*index])
                        .collect::<Vec<_>>(),
                )
            }
        };

        let mut out: Vec<(AccountId, u64)> = Vec::new();
        for (index, &kind_index) in nonempty.iter().enumerate() {
            let (kind, ids) = &by_kind[kind_index];
            let kind_float = kind_budgets[index];
            let parts = match allocation.within_kind {
                WithinKindDistribution::EqualPercentage => split_equally(kind_float, ids),
                WithinKindDistribution::Random => {
                    let eligible_ids: Vec<AccountId> = if *kind == AccountKind::Retail
                        && ids.len() > 1
                    {
                        let mut selected: Vec<AccountId> = ids
                            .iter()
                            .copied()
                            .filter(|_| self.state.rng.next_f64() < 0.40)
                            .collect();
                        if selected.is_empty() {
                            selected.push(
                                ids[self.state.rng.next_range_u32(0, ids.len() as u32) as usize],
                            );
                        }
                        selected
                    } else {
                        ids.clone()
                    };
                    let tail_exponent = match *kind {
                        AccountKind::Retail => 1.5,
                        AccountKind::Inst => 2.0,
                        AccountKind::Hot => 1.7,
                        AccountKind::Player
                        | AccountKind::IssuerRepurchase
                        | AccountKind::EtfMarketMaker
                        | AccountKind::StabilizationFund => 3.0,
                    };
                    self.split_random_with_tail(kind_float, &eligible_ids, tail_exponent)
                }
            };
            out.extend(parts);
        }
        out
    }

    /// 把 float 股随机分给 ids（权重随机归一，最后一个拿余量保 Σ==float）。
    ///
    /// f64 仅用于「权重归一」（股数分配，非金额）；最终量 u32。确定性（种子化 RNG）。
    fn split_random(&mut self, float: u64, ids: &[AccountId]) -> Vec<(AccountId, u64)> {
        self.split_random_with_tail(float, ids, 3.0)
    }

    fn split_random_with_tail(
        &mut self,
        float: u64,
        ids: &[AccountId],
        tail_exponent: f64,
    ) -> Vec<(AccountId, u64)> {
        let n = ids.len();
        if n == 0 || float == 0 {
            return ids.iter().map(|id| (*id, 0u64)).collect();
        }
        // Pareto 尾部让大量小持仓与少量大持仓共存；上限避免一个账户吞掉全部流通盘。
        let weights: Vec<f64> = (0..n)
            .map(|_| {
                (1.0 - self.state.rng.next_f64())
                    .max(1e-9)
                    .powf(-1.0 / tail_exponent)
                    .min(100.0)
            })
            .collect();
        let total_w: f64 = weights.iter().sum();
        let mut out: Vec<(AccountId, u64)> = Vec::with_capacity(n);
        let mut remaining = float;
        for i in 0..n {
            let q = if i == n - 1 {
                remaining // 最后一个 NPC 拿全部余量 → 精确守恒
            } else {
                let raw = (float as f64 * weights[i] / total_w).round() as u64;
                raw.min(remaining)
            };
            out.push((ids[i], q));
            remaining -= q;
        }
        out
    }

    /// 按 `kind` 生成 NPC 账户并注入策略。
    ///
    /// `next_id = accounts.keys().max() + 1`：保证 id 单调递增且不冲突。
    /// 策略参数非法时返回 [`SessionError::Strategy`]；不创建无策略 NPC。
    fn populate_npcs(
        &mut self,
        kind: AccountKind,
        pairs: Option<&[simple_opening::Pair]>,
    ) -> Result<(), SessionError> {
        let count = match kind {
            AccountKind::Retail => self.state.setup.npcs.retail_count,
            AccountKind::Inst => self.state.setup.npcs.inst_count,
            AccountKind::Hot => self.state.setup.npcs.hot_count,
            // 玩家与回购专户不批量生成（专户在 new_configured 显式开立）。
            AccountKind::Player
            | AccountKind::IssuerRepurchase
            | AccountKind::EtfMarketMaker
            | AccountKind::StabilizationFund => 0,
        };
        let first_id = self
            .state
            .accounts
            .keys()
            .next_back()
            .map_or(1, |id| id.0 + 1);
        let end_id = first_id.checked_add(u64::from(count)).ok_or_else(|| {
            // fault1030: NPC 账户 id 区间 u64 溢出。
            SessionError::InvalidSetup(ValidationFault::bare(1030))
        })?;
        for (ordinal, next_id) in (first_id..end_id).enumerate() {
            let id = AccountId(next_id);
            let mut acc = if let Some(pairs) = pairs {
                pairs[ordinal].account(
                    id,
                    kind,
                    StockId(ordinal as u32),
                    self.state.setup.npcs.retail_cash_median == Money::ZERO,
                )?
            } else {
                let initial_cash = sample_npc_cash(
                    kind,
                    self.state.setup.npcs.retail_cash_median,
                    self.state.seed,
                    id,
                )?;
                Account::new(id, kind, initial_cash)
            };
            if let Some(s) = StrategyFactory::build_for_market_day_with_ordinal(
                kind,
                &self.state.setup.strategy_params,
                self.state.setup.ticks_per_day,
                u32::try_from(ordinal).map_err(|_| {
                    // fault1031: NPC 序号超出 u32。
                    SessionError::InvalidSetup(ValidationFault::bare(1031))
                })?,
                &mut self.state.rng,
            )? {
                let base_probability = json_canonical_f64(s.base_observation_probability())?;
                if !(base_probability.is_finite()
                    && 0.0 < base_probability
                    && base_probability <= 1.0)
                {
                    return Err(SessionError::Strategy(StrategyError::InvalidParam {
                        param: "base_observation_probability",
                        reason: format!("{base_probability} not in (0,1]"),
                    }));
                }
                let mut strategy_state = crate::strategy::StrategyState::from_strategy(s.as_ref())
                    .map_err(|_error| {
                        // fault1032: 生成的 NPC 策略状态非法。槽0 待 C 批数值化（原文本为内层错误文本）。
                        SessionError::InvalidSetup(ValidationFault::new(1032, vec![0]))
                    })?;
                strategy_state.set_base_observation_probability(base_probability);
                let s = strategy_state.into_strategy().map_err(|_error| {
                    // fault1033: 规范化 NPC 策略状态非法。槽0 待 C 批数值化（原文本为内层错误文本）。
                    SessionError::InvalidSetup(ValidationFault::new(1033, vec![0]))
                })?;
                acc.set_strategy(s);
                // 计划型机构的决策链状态：分析档案 + 信念簿 +
                // 个人信息集 + 关注列表。RNG 纪律（extraction_replay 教训）：
                // 全部使用 seed ^ FNV1a(账户派生标签) 的独立流，绝不用 self.state.rng。
                let profile = acc.strategy().expect("just set").profile();
                let (information_cadence, next_information_check) =
                    NpcInformationCadence::initial_schedule(
                        &profile,
                        self.state.seed,
                        id,
                        self.state.civil_clock.current_date(),
                    )
                    .map_err(CivilClockError::CivilDate)?;
                if kind == AccountKind::Retail
                    || (kind == AccountKind::Inst
                        && matches!(
                            profile,
                            StrategyProfile::Institution(
                                crate::strategy::InstitutionStyle::DeepValue
                                    | crate::strategy::InstitutionStyle::Growth
                                    | crate::strategy::InstitutionStyle::Balanced
                                    | crate::strategy::InstitutionStyle::Defensive
                                    | crate::strategy::InstitutionStyle::ActiveTrader
                            )
                        ))
                {
                    let mut analysis_rng = SplitMix64::new(decision_chain::derived_stream(
                        self.state.seed,
                        "analysis-profile",
                        id,
                    ));
                    let analysis =
                        crate::strategy::derive_analysis_profile(&profile, id, &mut analysis_rng)
                            .map_err(SessionError::StrategyAnalysis)?;
                    let mut belief_rng = SplitMix64::new(decision_chain::derived_stream(
                        self.state.seed,
                        "belief-assumptions",
                        id,
                    ));
                    let mut belief =
                        crate::strategy::BeliefBook::new(id, profile, analysis, &mut belief_rng);
                    if kind == AccountKind::Inst {
                        let style = acc
                            .strategy()
                            .expect("institution strategy exists")
                            .institution_style()
                            .expect("institution belief strategy has a style");
                        // 个体执行参数使用独立随机流，不改变已有估值假设的六次采样纪律。
                        let mut policy_rng = SplitMix64::new(decision_chain::derived_stream(
                            self.state.seed,
                            "institution-experience-policy",
                            id,
                        ));
                        belief.set_institution_policy(
                            crate::strategy::InstitutionExperiencePolicy::sample(
                                style,
                                &mut policy_rng,
                            ),
                        );
                    }
                    self.state.belief_participants.insert(
                        id,
                        BeliefParticipantState::new(
                            crate::experience::PersonalWatchlist::new(),
                            crate::experience::PersonalPriceMemory::default(),
                            crate::information::NpcInformationState::new(id),
                            belief,
                        ),
                    );
                }
                let attention_seed = self.state.seed
                    ^ next_id.wrapping_mul(0x6A09_E667_F3BC_C908)
                    ^ 0xA77E_7710_D15C_A11E;
                let mut attention_rng = SplitMix64::new(attention_seed);
                let first_candidate_tick = sample_attention_wait(
                    maximum_observation_probability(kind, base_probability),
                    &mut attention_rng,
                ) - 1;
                // Simple 每拍按名册挑选交易者，不消费 Real 的注意力候选。
                // 会话与组投影均保留同一未调度值，保证跨日和存档时没有过期候选。
                let first_candidate_tick = match self.state.setup.config.strategy_mode {
                    crate::StrategyMode::Real => first_candidate_tick,
                    crate::StrategyMode::Simple => u64::MAX,
                };
                self.state.npc_attention.insert(
                    id,
                    NpcAttentionState {
                        information_cadence,
                        next_information_check,
                        base_probability,
                        next_attention_candidate_tick: first_candidate_tick,
                        rng_state: attention_rng.state,
                        discovery_rng_state: Some(attention_rng.state),
                    },
                );
                self.state
                    .attention_scheduler
                    .enqueue(first_candidate_tick, id);
            }
            self.state.accounts.insert(id, acc);
            self.state
                .history_reads
                .insert(id, crate::experience::PersonalHistoryReadLedger::default());
        }
        Ok(())
    }

    /// 股票数量。
    pub fn market_count(&self) -> usize {
        self.state.markets.len()
    }
    /// runtime 驱动器导出：确定性配置面副本（批 8d 纵切）。
    pub fn export_setup_for_runtime(&self) -> SessionSetup {
        self.state.setup.clone()
    }

    /// 每拍读取交易日 tick 数，避免仅为该标量克隆完整 SessionSetup。
    pub(crate) fn ticks_per_day(&self) -> u64 {
        self.state.setup.ticks_per_day
    }

    /// 公司系统 spine 只读面（B4b）：`None` = 本局无公司线。查询/协议面随
    /// B4e 在此基础上扩展。
    pub fn company_system(&self) -> Option<&crate::company::CompanySystem> {
        self.state.companies.company_system()
    }

    /// 公司行为状态容器只读面（B4b）：`None` = 本局无公司线。
    pub fn corporate_actions(&self) -> Option<&SessionCorporateActions> {
        self.state.companies.corporate_actions()
    }

    /// 账户数量（含玩家）。
    /// P2-4b 红证旋钮通道（cfg(test)）：常驻 runtime 驱动器的测试面
    /// 访问（跨模块测试驱动旋钮——字段私有，经此受控暴露）。
    #[cfg(test)]
    pub fn runtime_driver_for_test(
        &self,
    ) -> Option<&std::sync::Mutex<crate::runtime::drive::RuntimeDriver>> {
        self.runtime_driver.as_ref()
    }

    pub fn account_count(&self) -> usize {
        self.state.accounts.len()
    }
    /// 当前每个 NPC 的策略身份档案。诊断可用它归因成交参与度；玩家没有策略，故不在结果中。
    ///
    /// 档案只标识公开的策略种类/风格，不泄露账户现金、库存、成本或策略私有参数。
    pub fn account_strategy_profiles(&self) -> BTreeMap<AccountId, StrategyProfile> {
        self.state
            .accounts
            .iter()
            .filter_map(|(id, account)| {
                account.strategy().map(|strategy| (*id, strategy.profile()))
            })
            .collect()
    }
    /// 全账户名册（id 升序——NPC 与全部玩家经济成员）。B3 远程登录：
    /// runtime 世界名册投影（bridge::accounts_projection_from_session）
    /// 自此取全量账户；共享市场的动态加入成员（无策略 Player）也在册。
    pub fn account_roster(&self) -> Vec<AccountId> {
        self.state.accounts.keys().copied().collect()
    }
    /// 只读账户引用。
    pub fn account(&self, id: AccountId) -> Option<&Account> {
        self.state.accounts.get(&id)
    }
    /// 当前 tick（从 0 起，step 后自增）。
    pub fn tick(&self) -> u64 {
        self.state.tick
    }
    /// 当前交易日（0 起，日界自增）。
    pub fn day(&self) -> u32 {
        self.state.day
    }

    /// 当日开盘时的全局 tick 基准。
    pub fn day_start_tick(&self) -> u64 {
        self.state.day_start_tick
    }

    pub(in crate::session) fn day_actual_start_tick(&self) -> u64 {
        self.state.day_actual_start_tick
    }

    /// 当日收盘实际产出的日内帧数：未发生日内热切换时等于 `ticks_per_day`，
    /// 发生日内热切换时等于 `tick - day_actual_start_tick`，与 `ProtocolSession.intraday` 长度严格一致。
    pub(in crate::session) fn day_settled_frame_count(&self) -> u64 {
        let actual = self.state.tick.saturating_sub(self.state.day_actual_start_tick);
        if actual > 0 {
            actual
        } else {
            self.state.setup.ticks_per_day
        }
    }

    /// 当日已推进的日内 tick 偏移（`0..ticks_per_day`）。
    pub fn day_tick(&self) -> u64 {
        self.state.tick.saturating_sub(self.state.day_start_tick)
    }

    /// 判断给定的全局 tick 是否恰好到达当日收盘日界。
    pub(crate) fn is_day_end_tick(&self, tick: u64) -> bool {
        tick.checked_sub(self.state.day_start_tick) == Some(self.state.setup.ticks_per_day)
    }

    /// 当前快照应展示的日内 tick 布局与次日预约状态。
    pub fn snapshot_day_timing(&self) -> SnapshotDayTiming {
        SnapshotDayTiming {
            day_start_tick: self.state.day_start_tick,
            ticks_per_day: self.state.setup.ticks_per_day,
            auction_ticks: self.state.setup.auction_ticks,
            closing_auction_ticks: self.state.setup.closing_auction_ticks,
            pending_next_day: self.state.pending_day_timing,
        }
    }

    /// 预约次交易日生效的 tick 步长与竞价窗口配置（不改动当日进行中的时间轴与守恒）。
    pub fn schedule_next_day_timing(&mut self, timing: DayTickTiming) -> Result<(), SessionError> {
        self.require_healthy()?;
        if timing.ticks_per_day == 0 {
            return Err(SessionError::InvalidSetup(ValidationFault::bare(1007)));
        }
        if timing.auction_ticks >= timing.ticks_per_day {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1008,
                vec![timing.auction_ticks, timing.ticks_per_day],
            )));
        }
        if timing
            .auction_ticks
            .checked_add(timing.closing_auction_ticks)
            .is_none_or(|total| total >= timing.ticks_per_day)
        {
            return Err(SessionError::InvalidSetup(ValidationFault::new(
                1009,
                vec![
                    timing.auction_ticks,
                    timing.closing_auction_ticks,
                    timing.ticks_per_day,
                ],
            )));
        }
        let current = DayTickTiming {
            ticks_per_day: self.state.setup.ticks_per_day,
            auction_ticks: self.state.setup.auction_ticks,
            closing_auction_ticks: self.state.setup.closing_auction_ticks,
        };
        self.state.pending_day_timing = if timing == current { None } else { Some(timing) };
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 在自然日日结完成前应用已预约的次日 tick 布局；若发生切换则返回生效的配置。
    pub(in crate::session) fn apply_pending_day_timing(&mut self) -> Option<DayTickTiming> {
        let next = self.state.pending_day_timing.take()?;
        self.state.setup.ticks_per_day = next.ticks_per_day;
        self.state.setup.auction_ticks = next.auction_ticks;
        self.state.setup.closing_auction_ticks = next.closing_auction_ticks;
        self.state.day_start_tick = self.state.tick;
        Some(next)
    }

    /// 日内热切换 tick 粒度：在当前 tick 完成后、下一拍执行前，若已到达目标时间颗粒度的精确对齐边界
    /// （`elapsed_sec % new_step == 0`）且新 `day_start_tick` 非负，则立即热切换布局并懒重建 `runtime_driver`。
    /// - `1分/t → 1秒/t`、`1分/t → 10秒/t`、`10秒/t → 1秒/t` 每拍均对齐，下一拍立即生效；
    /// - `1秒/t → 1分/t`、`10秒/t → 1分/t` 在当前分钟结束（`:00`）时生效；`1秒/t → 10秒/t` 在下一个 10 秒边界生效；
    /// - 若首日极早期粗切细导致 `tick < new_completed_ticks`，则保持待生效状态并顺延至下一交易日开盘生效。
    pub(in crate::session) fn try_apply_intraday_hot_timing(&mut self) -> Option<DayTickTiming> {
        let next = self.state.pending_day_timing?;
        let cur_tpd = self.state.setup.ticks_per_day;
        let new_tpd = next.ticks_per_day;
        if cur_tpd == new_tpd
            && self.state.setup.auction_ticks == next.auction_ticks
            && self.state.setup.closing_auction_ticks == next.closing_auction_ticks
        {
            self.state.pending_day_timing = None;
            return None;
        }
        const STANDARD_DAY_SECONDS: u64 = 15_300;
        if cur_tpd == 0
            || new_tpd == 0
            || STANDARD_DAY_SECONDS % cur_tpd != 0
            || STANDARD_DAY_SECONDS % new_tpd != 0
        {
            return None;
        }
        if self.runtime_installed_market_close.is_some() {
            return None;
        }
        let day_tick = self.state.tick.checked_sub(self.state.day_start_tick)?;
        if day_tick >= cur_tpd {
            return None;
        }
        let cur_step = STANDARD_DAY_SECONDS / cur_tpd;
        let new_step = STANDARD_DAY_SECONDS / new_tpd;
        let elapsed_sec = day_tick.checked_mul(cur_step)?;
        if elapsed_sec % new_step != 0 {
            return None;
        }
        let new_completed_ticks = elapsed_sec / new_step;
        if new_completed_ticks >= new_tpd {
            return None;
        }
        let new_day_start_tick = self.state.tick.checked_sub(new_completed_ticks)?;
        self.state.pending_day_timing = None;
        self.state.setup.ticks_per_day = next.ticks_per_day;
        self.state.setup.auction_ticks = next.auction_ticks;
        self.state.setup.closing_auction_ticks = next.closing_auction_ticks;
        self.state.day_start_tick = new_day_start_tick;
        // 丢弃旧 RuntimeDriver，确保下一拍按新布局与新 day_start_tick 懒重建并无损迁入挂单与账户。
        self.runtime_driver = None;
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(next)
    }

    /// 当前交易阶段。`auction_ticks` 表示 09:15–09:30 的整段开盘时间；
    /// 前 2/3 接受集合竞价申报，后 1/3 为不接受申报的盘前窗口。
    pub fn phase(&self) -> TradingPhase {
        self.phase_at_tick(self.state.tick)
    }

    pub(in crate::session) fn phase_at_tick(&self, tick: u64) -> TradingPhase {
        let day_tick = if tick >= self.state.day_start_tick {
            (tick - self.state.day_start_tick) % self.state.setup.ticks_per_day
        } else {
            tick % self.state.setup.ticks_per_day
        };
        if day_tick < self.auction_entry_ticks() {
            TradingPhase::CallAuction
        } else if day_tick < self.state.setup.auction_ticks {
            TradingPhase::PreOpen
        } else if day_tick >= self.closing_auction_start_tick() {
            TradingPhase::ClosingAuction
        } else {
            TradingPhase::Continuous
        }
    }

    /// 把可配置的 15 分钟开盘窗口按 10:5 映射为申报期和盘前期。
    fn auction_entry_ticks(&self) -> u64 {
        self.state.setup.auction_ticks - self.state.setup.auction_ticks / 3
    }

    fn closing_auction_start_tick(&self) -> u64 {
        self.state.setup.ticks_per_day - self.state.setup.closing_auction_ticks
    }
    /// 最新事件 seq。
    pub fn seq(&self) -> u64 {
        self.state.seq
    }
    /// 自增并返回下一个事件 seq（单调）。
    fn next_seq(&mut self) -> u64 {
        self.state.seq += 1;
        self.state.seq
    }

    /// 当前自然日（冻结日历与双时钟：与交易日计数 `day` 分离；休市日推进只动这里）。
    pub fn civil_date(&self) -> crate::calendar::CivilDate {
        self.state.civil_clock.current_date()
    }

    /// Returns one host-safe page of reports visible at the current civil instant.
    pub fn query_public_reports(
        &self,
        query: &crate::company::PublicReportQuery,
    ) -> Result<crate::company::PublicReportPage, SessionError> {
        let as_of = self.observation_civil_instant();
        self.state
            .library
            .query_public_reports(query, as_of)
            .map_err(|error| SessionError::Information(Box::new(error)))
    }

    /// Returns one host-safe report visible at the current civil instant.
    pub fn public_report_by_id(
        &self,
        id: String,
    ) -> Result<crate::company::PublicReportSummary, SessionError> {
        let as_of = self.observation_civil_instant();
        self.state
            .library
            .public_report_by_id(id, as_of)
            .map_err(|error| SessionError::Information(Box::new(error)))
    }

    /// 自然日经营时钟只读访问（诊断/测试）。
    pub fn civil_clock(&self) -> &CivilClock {
        &self.state.civil_clock
    }

    /// 自然日经营时钟可变访问：注册到期业务、显式日期日结等高级用法。
    /// **绕过会话同步守卫**；宿主常规循环必须走 [`Self::end_civil_day`]。
    pub fn civil_clock_mut(&mut self) -> &mut CivilClock {
        &mut self.state.civil_clock
    }

    /// 自然日日结（冻结日历与双时钟）：当日经营终局窗口 →（月/年末封账）→ 18:00 披露 → 前进次日。
    ///
    /// 交易日必须先完成当日会话（`ticks_per_day` 个 step，`day` 已自增到位）；
    /// 休市日直接调用。先全量验证（会话同步 + 时钟规则）后原子应用，任何
    /// `Err` 不改变会话与时钟状态。step 的 tick 循环完全不变——日结是新接在
    /// 收盘之后的自然日权威推进，不是 tick 循环的一部分。
    ///
    /// 会话装配与执行接线（经营与信息披露顺序）：时钟日结（自然日推进 + 18:00 相位）→
    /// 经营终局（`CompanyOperations::advance_civil_day` 在单一 authority 调度器内
    /// 恰好一次派发当日公司到期）→ 月/年末封账（`close_accounting_periods`）→
    /// 披露派发（`DisclosureDispatch::run_day_end`，公告先于定期报告）。
    pub fn end_civil_day(&mut self) -> Result<CivilDayEndReport, SessionError> {
        let report = self.with_prepared_civil_day(|_, report| Ok(report))?;
        // B2 件 4：休市自然日补保留条目（交易日已由 step 的 ends_day 段
        // 冻结——末条日期==settled_date 时跳过；休市日无 tick，此处按
        // 每股日历如实补 Closed/NoTrades 条目并原子重发布）。仅 runtime
        // 形态（惰性构造驱动器与 step 同路由）。
        if self.uses_runtime_civil_authority() {
            self.freeze_closed_retained_day_if_needed(report.settled_date)?;
        } else {
            // B2 串行等价（W3 缺陷 1 修复）：无 runtime 驱动器（旧管线或
            // 未启用 runtime）——休市/未冻结自然日按每股日历补保留条目
            // （交易日已由 finalize 的 ends_day 段冻结，末条==settled 跳过）。
            self.freeze_serial_closed_retained_day_if_needed(report.settled_date)?;
        }
        Ok(report)
    }

    /// 串行资本行为仍拒绝；native 在 E 仅放行已接线税制，登记与资源交给后续候选校验。
    pub(super) fn validate_capital_civil_boundary(
        &self,
        _day: crate::CivilDate,
        next: crate::CivilDate,
        runtime: bool,
    ) -> Result<(), SessionError> {
        let Some(actions) = self.state.companies.corporate_actions() else {
            return Ok(());
        };
        if !runtime {
            if let Some(book) = actions.dividends.iter().find(|book| {
                book.status() != &crate::company::cash_dividend::CashDividendStatus::Paid
            }) {
                return Err(SessionError::UnsupportedCapitalBoundary(format!(
                    "串行宿主不支持现金分红 {}",
                    book.plan().plan_id
                )));
            }
        }
        for book in &actions.stock_distributions {
            if book.status()
                != &crate::company::stock_distribution::StockDistributionStatus::Credited
                && (!runtime || next > book.plan().ex_rights_on)
            {
                return Err(SessionError::UnsupportedCapitalBoundary(format!(
                    "送转事件 {} 的账户入账和除权未接通",
                    book.plan().event_id
                )));
            }
        }
        for book in &actions.share_splits {
            if book.status() != &crate::company::share_split::ShareSplitStatus::Settled
                && runtime
                && next == book.plan().ex_rights_on
                && self.state.setup.dividend_tax_mode
                    != Some(crate::company::cash_dividend_tax::CashDividendTaxMode::Exempt)
            {
                return Err(SessionError::UnsupportedCapitalBoundary(format!(
                    "拆缩股事件 {} 的盘前股份和除权仅支持 Exempt，当前税务模式 {:?}",
                    book.plan().event_id,
                    self.state.setup.dividend_tax_mode
                )));
            }
            if book.status() != &crate::company::share_split::ShareSplitStatus::Settled
                && (!runtime || next > book.plan().ex_rights_on)
            {
                return Err(SessionError::UnsupportedCapitalBoundary(format!(
                    "拆缩股事件 {} 的账户入账和除权未接通",
                    book.plan().event_id
                )));
            }
        }
        Ok(())
    }

    /// 配股除权参考价必须在除权日首拍之前安装；失败发行无需调整。
    pub(super) fn validate_capital_market_boundary(&self) -> Result<(), StepFatal> {
        let Some(actions) = self.state.companies.corporate_actions() else {
            return Ok(());
        };
        for book in &actions.rights_offerings {
            if book.status() != &crate::company::rights_offering::RightsOfferingStatus::Settled
                && self.civil_date() >= book.plan().ex_rights_on
            {
                let failed = if book.status()
                    == &crate::company::rights_offering::RightsOfferingStatus::Closed
                {
                    book.determine_failure()
                        .map_err(|error| StepFatal::InvariantViolation {
                            location: "GameSession::validate_capital_market_boundary".into(),
                            description: format!(
                                "配股事件 {} 失败判定错误：{error}",
                                book.plan().event_id
                            ),
                        })?
                } else {
                    false
                };
                let anchored = matches!(self.state.setup.dividend_tax_mode,
                    Some(crate::company::cash_dividend_tax::CashDividendTaxMode::Exempt | crate::company::cash_dividend_tax::CashDividendTaxMode::FlatWithholding))
                    && actions.dividend_tax_books.is_empty()
                    && book.status()
                        == &crate::company::rights_offering::RightsOfferingStatus::Closed
                    && actions.applied_ex_reference_groups.iter().any(|group| {
                        group.stock == book.plan().stock
                            && group.date == book.plan().ex_rights_on
                            && group.rights_event_ids == [book.plan().event_id.clone()]
                    });
                if !failed && !anchored {
                    return Err(StepFatal::InvariantViolation {
                        location: "GameSession::validate_capital_market_boundary".into(),
                        description: format!(
                            "配股事件 {} 的除权锚和成功发行未接通",
                            book.plan().event_id
                        ),
                    });
                }
            }
        }
        for book in &actions.stock_distributions {
            if self.civil_date() < book.plan().ex_rights_on {
                continue;
            }
            let plan = book.plan();
            let movement = format!("stock-distribution:{}", plan.event_id);
            let anchored = actions
                .applied_ex_reference_groups
                .iter()
                .filter(|group| {
                    group.stock == plan.stock
                        && group.date == plan.ex_rights_on
                        && group.stock_event_ids == [plan.event_id.clone()]
                        && group.cash_plan_ids.is_empty()
                        && group.rights_event_ids.is_empty()
                        && group.split_event_ids.is_empty()
                })
                .count()
                == 1;
            let bound = actions.registries.iter().any(|registry| registry.stock() == &plan.stock
                && (registry.pending_opening().is_some_and(|opening| opening.request.day == self.civil_date()
                    && opening.request.event_id == movement && opening.reference.registration_event_id == plan.event_id)
                    || registry.receipts().iter().any(|receipt| matches!(&receipt.request.scope,
                        crate::company::share_registry::MovementScope::SettlementDayMarket { binding }
                        if receipt.request.day == plan.ex_rights_on && binding.opening.iter().any(|opening|
                            opening.movement_event_id == movement && opening.registration_event_id == plan.event_id)))));
            if book.credited_on() != Some(plan.ex_rights_on) || !anchored || !bound {
                return Err(StepFatal::InvariantViolation {
                    location: "GameSession::validate_capital_market_boundary".into(),
                    description: format!(
                        "送转事件 {} 的股份、除权锚或 REG opening 不完整",
                        plan.event_id
                    ),
                });
            }
        }
        for book in &actions.share_splits {
            if self.civil_date() < book.plan().ex_rights_on {
                continue;
            }
            let plan = book.plan();
            let movement = format!("share-transform:{}", plan.event_id);
            let anchored = actions
                .applied_ex_reference_groups
                .iter()
                .filter(|group| {
                    group.stock == plan.stock
                        && group.date == plan.ex_rights_on
                        && group.split_event_ids == [plan.event_id.clone()]
                        && group.cash_plan_ids.is_empty()
                        && group.rights_event_ids.is_empty()
                        && group.stock_event_ids.is_empty()
                })
                .count()
                == 1;
            let bound = actions.registries.iter().any(|registry| registry.stock() == &plan.stock
                && (registry.pending_opening().is_some_and(|opening| opening.request.day == self.civil_date()
                    && opening.request.event_id == movement && opening.reference.registration_event_id == plan.event_id)
                    || registry.receipts().iter().any(|receipt| matches!(&receipt.request.scope,
                        crate::company::share_registry::MovementScope::SettlementDayMarket { binding }
                        if receipt.request.day == plan.ex_rights_on && binding.opening.iter().any(|opening|
                            opening.movement_event_id == movement && opening.registration_event_id == plan.event_id)))));
            if book.settled_on() != Some(plan.ex_rights_on) || !anchored || !bound {
                return Err(StepFatal::InvariantViolation {
                    location: "GameSession::validate_capital_market_boundary".into(),
                    description: format!(
                        "拆缩股事件 {} 的股份、除权锚或 REG opening 不完整",
                        plan.event_id
                    ),
                });
            }
        }
        Ok(())
    }

    /// 自然日与 market tick 一样先在同版 candidate 完成全部 publication callback，
    /// 成功后一次安装；失败不得先触发 observer 再靠 checkpoint 回滚。
    pub(in crate::session) fn with_prepared_civil_day<P>(
        &mut self,
        project: impl FnOnce(&GameSession, CivilDayEndReport) -> Result<P, SessionError>,
    ) -> Result<P, SessionError> {
        self.with_prepared_civil_day_classified(project)
            .map_err(protocol::CivilDayEndFailure::into_error)
    }

    pub(in crate::session) fn with_prepared_civil_day_classified<P>(
        &mut self,
        project: impl FnOnce(&GameSession, CivilDayEndReport) -> Result<P, SessionError>,
    ) -> Result<P, protocol::CivilDayEndFailure> {
        self.require_healthy()?;
        let expected_sessions = self
            .state
            .civil_clock
            .completed_trading_sessions_expected()
            .map_err(SessionError::from)?;
        if self.state.day != expected_sessions {
            return Err(
                SessionError::CivilClock(CivilClockError::MarketSessionOutOfSync {
                    date: self.state.civil_clock.current_date(),
                    completed_sessions: self.state.day,
                    expected_sessions,
                })
                .into(),
            );
        }
        // 确定性日期拒绝先于 civil 事务；真实收盘不能把未进入事务的上界拒绝变成 terminal。
        let planned_day = self
            .state
            .civil_clock
            .plan_day_end(self.next_civil_work_date()?)
            .map_err(SessionError::from)?;
        self.validate_capital_civil_boundary(
            self.civil_date(),
            planned_day.next_date,
            self.uses_runtime_civil_authority(),
        )?;
        if self.uses_runtime_civil_authority() {
            return self.with_prepared_runtime_civil_day_classified(project);
        }
        // 守卫与 `features::new_game_feature_support().rights_offering` 共用同一常量。
        if self.state.setup.rights_offering_enabled
            && !crate::features::RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED
            && (self.uses_runtime_civil_authority()
                || self.has_current_external_runtime_authority())
        {
            return Err(SessionError::UnsupportedCapitalBoundary(
                "runtime authority 的配股结算需要真实账户静点".into(),
            )
            .into());
        }
        let market_installed = self.has_current_external_runtime_authority()
            && self.runtime_installed_market_close
                == Some((self.runtime_authority_epoch, self.tick(), self.civil_date()));
        let mut correction_prepare_rejected = false;
        let mut new_due_horizon_rejected = false;
        let prepared: Result<_, SessionError> = (|| {
            let mut candidate = self.clone_for_tick_shadow().map_err(|_error| {
                // fault1034：自然日日终 candidate 捕获失败，保持数值错误契约。
                SessionError::InvalidSave(ValidationFault::new(1034, vec![0]))
            })?;
            let information_anchors = candidate.prepare_information_anchors()?;
            let report = candidate
                .prepare_civil_day_disclosures()
                .map_err(|failure| match failure {
                    CivilDayPreparationFailure::Ordinary(error) => error,
                    CivilDayPreparationFailure::NewlyScheduledDueBeyondHorizon(error) => {
                        new_due_horizon_rejected = true;
                        error
                    }
                })
                .map_err(|error| {
                    // 只标记真实更正 prepare 的业务拒绝；后续 project 同型错误仍须终止。
                    correction_prepare_rejected = self.poison_reason().is_none()
                        && matches!(&error, SessionError::ReportCorrectionDayEnd(cause)
                            if matches!(cause.classification(),
                                crate::company::CompanyErrorClass::InvalidInput
                                | crate::company::CompanyErrorClass::BusinessCondition));
                    if matches!(&error, SessionError::ReportCorrectionDayEnd(cause)
                        if cause.classification() == crate::company::CompanyErrorClass::SystemState)
                    {
                        // 外持 runtime 与串行分支也封存系统首错；首个返回仍保留原 typed cause。
                        self.poison_runtime_step(StepFatal::InvariantViolation {
                            location: "GameSession::with_prepared_civil_day".to_owned(),
                            description: format!("civil authority 无法继续运行：{error}"),
                        });
                    }
                    error
                })?;
            let market_closed =
                self.serial_committed_market_close == Some((self.tick(), report.settled_date));
            candidate.prepare_serial_cash_settlement(
                report.settled_date,
                report.next_date,
                market_closed,
            )?;
            candidate.serial_committed_market_close = None;
            candidate.deliver_public_information_with_anchors(
                report.disclosure_instant,
                &information_anchors,
            )?;
            candidate.prune_all_personal_memories();
            // 休市日没有 market tick，必须在投影前显式写入本日日终 retained 条目。
            candidate.freeze_serial_closed_retained_day_if_needed(report.settled_date)?;
            candidate.market_calendar_day = None;
            let applied_timing = candidate.apply_pending_day_timing();
            candidate.state.day_actual_start_tick = candidate.state.tick;
            let instant = report.disclosure_instant;
            let publication = project(&candidate, report)?;
            Ok((candidate, instant, applied_timing, publication))
        })();
        let (candidate, instant, applied_timing, publication) = match prepared {
            Ok(value) => value,
            Err(error) if correction_prepare_rejected => {
                // 外持 lease 只证明身份与 epoch，不能证明 World 健康；保留原健康拒绝但不授资格。
                if self.poison_reason().is_none() && !self.has_current_external_runtime_authority()
                {
                    return Err(protocol::CivilDayEndFailure::correction_prepare_rejected(
                        error,
                    ));
                }
                return Err(error.into());
            }
            Err(error)
                if new_due_horizon_rejected
                    && self.poison_reason().is_none()
                    && self.has_current_external_runtime_authority() =>
            {
                // 外持 lease 不授予 F2 恢复资格；保留本次真实 due 拒绝与健康状态。
                return Err(error.into());
            }
            Err(error) if market_installed => {
                return Err(self.poison_civil_authority(error).into())
            }
            Err(error) => return Err(error.into()),
        };
        self.commit_tick_shadow(candidate);
        if applied_timing.is_some() {
            // 次日 tick 粒度已切换，惰性重建 runtime_driver 以同步新 DeskSetup 与 day_start_tick。
            self.runtime_driver = None;
        }
        for observer in self.state.civil_clock.disclosure_observers() {
            observer(instant);
        }
        Ok(publication)
    }

    /// 公司工作日期与时钟日期使用同一只读选择，preflight 不派发经营或披露。
    fn next_civil_work_date(&self) -> Result<crate::CivilDate, SessionError> {
        let company_work_date = match &self.state.companies {
            SessionCompanies::LegacyOperations(legacy) => {
                let next = legacy.operations.next_expected_date();
                legacy
                    .operations
                    .next_due_date()
                    .map_or(next, |due| due.min(next))
            }
            SessionCompanies::CompanySystem(system) => system
                .system
                .advanced_through()
                .next()
                .map_err(crate::calendar::CalendarError::from)?,
        };
        Ok(company_work_date.min(self.state.civil_clock.next_civil_event_date()))
    }

    /// 公司经营与披露只形成候选；本人 INFO 与裁剪由对应 authority 的同次事务完成。
    fn prepare_civil_day_disclosures(
        &mut self,
    ) -> Result<CivilDayEndReport, CivilDayPreparationFailure> {
        let mut newly_scheduled_due_beyond_horizon = false;
        let result =
            self.prepare_civil_day_disclosures_inner(&mut newly_scheduled_due_beyond_horizon);
        match result {
            Ok(report) => Ok(report),
            Err(error) if newly_scheduled_due_beyond_horizon => Err(
                CivilDayPreparationFailure::NewlyScheduledDueBeyondHorizon(error),
            ),
            Err(error) => Err(CivilDayPreparationFailure::Ordinary(error)),
        }
    }

    fn prepare_civil_day_disclosures_inner(
        &mut self,
        newly_scheduled_due_beyond_horizon: &mut bool,
    ) -> Result<CivilDayEndReport, SessionError> {
        let next_work_date = self.next_civil_work_date()?;
        let mut report = self.state.civil_clock.end_day(next_work_date)?;
        // private candidate 已进入 next_date，后续 INFO 读视图不能继续复用 settled_date 的缓存。
        self.market_calendar_day = None;
        let correction_pending = self.has_pending_report_corrections();
        // pending 更正由同一完整包先入账再推进当日；零 pending 保留普通经营路径。
        let disclosures = if correction_pending {
            if matches!(
                self.state.setup.report_frequency,
                Some(crate::information::ReportFrequency::Monthly { .. })
            ) {
                report.disclosure_instant =
                    crate::calendar::CivilInstant::new(report.settled_date, 86_399)
                        .map_err(crate::calendar::CalendarError::from)?;
            }
            self.prepare_report_correction_day_end(&report)?
        } else {
            match &mut self.state.companies {
                SessionCompanies::LegacyOperations(legacy) => {
                    std::sync::Arc::make_mut(&mut legacy.operations)
                        .advance_civil_day(report.settled_date)?;
                    for due in legacy.operations.scheduler().pending() {
                        if let Err(error) =
                            self.state.civil_clock.validate_due_horizon(due.due_date)
                        {
                            *newly_scheduled_due_beyond_horizon = matches!(
                                error,
                                CivilClockError::Calendar(
                                    crate::calendar::CalendarError::AfterRuntimeCeiling { .. }
                                )
                            );
                            return Err(error.into());
                        }
                    }
                    std::sync::Arc::make_mut(&mut legacy.operations)
                        .close_accounting_periods(
                            report.settled_date,
                            &legacy.groups,
                            std::sync::Arc::make_mut(&mut legacy.closing),
                        )
                        .map_err(|source| match source {
                            crate::company::operations::CompanyCloseError::Date(date) => {
                                SessionError::CivilClock(CivilClockError::CivilDate(date))
                            }
                            crate::company::operations::CompanyCloseError::Closing(closing) => {
                                SessionError::Closing(*closing)
                            }
                            crate::company::operations::CompanyCloseError::Information(
                                information,
                            ) => SessionError::Information(information),
                            crate::company::operations::CompanyCloseError::Fault(fault) => {
                                SessionError::InvalidSetup(fault)
                            }
                        })?;
                    self.state.disclosures.run_day_end(DayEndDisclosureCtx {
                        report: &report,
                        ops: &legacy.operations,
                        groups: &legacy.groups,
                        closing: std::sync::Arc::make_mut(&mut legacy.closing),
                        library: std::sync::Arc::make_mut(&mut self.state.library),
                    })?
                }
                SessionCompanies::CompanySystem(system) => {
                    std::sync::Arc::make_mut(&mut system.system)
                        .advance_day(report.settled_date)?;
                    let frequency = self
                        .state
                        .setup
                        .report_frequency
                        .unwrap_or(crate::information::ReportFrequency::Quarterly);
                    if matches!(
                        frequency,
                        crate::information::ReportFrequency::Monthly { .. }
                    ) {
                        report.disclosure_instant =
                            crate::calendar::CivilInstant::new(report.settled_date, 86_399)
                                .map_err(crate::calendar::CalendarError::from)?;
                    }
                    let candidate = disclosures::candidate::prepare_disclosures(
                        disclosures::candidate::DisclosurePrepareCtx {
                            source: disclosures::candidate::DisclosureSourceRef::Simple(
                                &system.system,
                            ),
                            previous_dispatch: &self.state.disclosures,
                            previous_library: &self.state.library,
                            seed: self.state.seed,
                            report_frequency: frequency,
                            through: report.disclosure_instant,
                            prehistory_opening: None,
                            settled_announcements: Some(report.settled_date),
                            corporate_actions: Some(&system.corporate_actions),
                        },
                    )
                    .map_err(|error| {
                        SessionError::Step(StepFatal::InvariantViolation {
                            location: "GameSession::prepare_civil_day_disclosures".into(),
                            description: format!("Simple 披露准备失败：{error}"),
                        })
                    })?;
                    let mut output = DayEndDisclosures::default();
                    for publication in &candidate.publications {
                        match &publication.kind {
                            disclosures::candidate::DisclosurePublicationKind::Announcement => {
                                output.announcements_published.push(publication.id)
                            }
                            disclosures::candidate::DisclosurePublicationKind::Report {
                                ..
                            } => output.reports_published.push(publication.id),
                        }
                    }
                    self.state.disclosures = candidate.dispatch;
                    self.state.library = std::sync::Arc::new(candidate.library);
                    output
                }
            }
        };
        self.record_civil_day_events(&mut report, disclosures)?;
        Ok(report)
    }

    fn next_civil_seq(&mut self) -> Result<u64, SessionError> {
        self.state.seq = self
            .state
            .seq
            .checked_add(1)
            .filter(|seq| *seq <= crate::orderbook::js_safe_u64::MAX)
            .ok_or_else(|| StepFatal::InvariantViolation {
                location: "GameSession::record_civil_day_events".to_owned(),
                description: "civil event seq 超出可发布整数范围".to_owned(),
            })?;
        Ok(self.state.seq)
    }

    fn record_civil_day_events(
        &mut self,
        report: &mut CivilDayEndReport,
        disclosures: DayEndDisclosures,
    ) -> Result<(), SessionError> {
        for publication_id in disclosures.announcements_published {
            let (company, published_at) = self
                .state
                .library
                .announcement(publication_id, report.disclosure_instant)
                .map(|announcement| (announcement.company, announcement.published_at))
                .map_err(|error| SessionError::Information(Box::new(error)))?;
            report.events.push(Event::CompanyDisclosurePublished {
                seq: self.next_civil_seq()?,
                publication_id,
                company,
                published_at,
                kind: CompanyDisclosureKind::Announcement,
            });
        }
        for publication_id in disclosures.reports_published {
            let (company, published_at, report_revision) = self
                .state
                .library
                .report(publication_id, report.disclosure_instant)
                .map(|published| {
                    (
                        published.company,
                        published.published_at,
                        published.reports.version.sequence,
                    )
                })
                .map_err(|error| SessionError::Information(Box::new(error)))?;
            report.events.push(Event::CompanyDisclosurePublished {
                seq: self.next_civil_seq()?,
                publication_id,
                company,
                published_at,
                kind: CompanyDisclosureKind::Report { report_revision },
            });
        }
        report.events.push(Event::CivilDateAdvanced {
            seq: self.next_civil_seq()?,
            settled_date: report.settled_date,
            next_date: report.next_date,
            next_status: report.next_status.clone(),
        });
        Ok(())
    }

    /// 读取最近成功发布的市场批次目标仓位诊断；失败保留前批。
    /// Tick 成功替换本拍样本，manual Drain 成功发布空样本；不属于存档、委托或成交。
    pub fn last_retail_decisions(&self) -> &[RetailDecisionTrace] {
        &self.state.last_retail_decisions
    }

    /// 读取最近成功发布的市场批次散户生命周期；失败保留前批，不属于存档或撮合状态。
    pub fn last_retail_order_events(&self) -> &[RetailOrderDiagnosticEvent] {
        &self.state.last_retail_order_events
    }

    pub fn npc_decision_diagnostics(
        &self,
        account: AccountId,
    ) -> crate::diagnostics::NpcDecisionDiagnostics {
        #[cfg(not(feature = "simulation-diagnostics"))]
        let _ = account;
        #[cfg(feature = "simulation-diagnostics")]
        {
            self.npc_decision_trace(account)
                .map(|records| crate::diagnostics::NpcDecisionDiagnostics::Supported { records })
                .unwrap_or(crate::diagnostics::NpcDecisionDiagnostics::Supported {
                    records: Vec::new(),
                })
        }
        #[cfg(not(feature = "simulation-diagnostics"))]
        crate::diagnostics::NpcDecisionDiagnostics::Unsupported
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub fn npc_decision_trace(
        &self,
        account: AccountId,
    ) -> Option<Vec<crate::diagnostics::NpcDecisionTraceRecord>> {
        self.state
            .npc_decision_traces
            .records(account)
            .map(|records| {
                records
                    .iter()
                    .map(|record| record.as_ref().clone())
                    .collect()
            })
    }

    fn record_retail_order_canceled(
        &mut self,
        account: AccountId,
        code: StockId,
        order_id: OrderId,
        remaining_qty: u64,
    ) {
        if self.state.retail_experience.contains_key(&account) {
            self.state
                .last_retail_order_events
                .push(RetailOrderDiagnosticEvent::Canceled {
                    account,
                    code,
                    order_id,
                    remaining_qty,
                });
        }
    }

    fn reserved_cash_for_account(&self, account: AccountId) -> Result<Money, MoneyError> {
        self.state
            .markets
            .values()
            .flat_map(|market| market.resting_orders_for(account))
            .try_fold(Money::ZERO, |total, order| {
                let required = live_cash_reservation(
                    &self.state.setup.config,
                    order.side,
                    order.price,
                    order.qty,
                    order.filled_value,
                )?;
                total.add(required)
            })
    }

    /// 股票目录（ADR 0041）只读访问：id ↔ 代码/显示名翻译的权威来源。
    pub fn stock_catalog(&self) -> &StockCatalog {
        &self.state.stocks
    }

    /// 边界便捷：按代码查 id。未知代码返回 None，由调用方显式处理。
    pub fn stock_id(&self, code: &str) -> Option<StockId> {
        self.state.stocks.id(code)
    }

    fn register_npc_order_lifecycle_at_quote(
        &mut self,
        account: AccountId,
        code: &StockId,
        order: &Order,
        last_price: Money,
        best_bid: Option<Money>,
        best_ask: Option<Money>,
    ) {
        if self.phase() != TradingPhase::Continuous
            || self
                .state
                .accounts
                .get(&account)
                .is_none_or(|candidate| candidate.kind() == AccountKind::Player)
            || self.is_active_parent_child(account, code, order.id)
        {
            return;
        }
        pipeline::quote_expiry::NpcOrderLifecycleBook::new(&mut self.state.npc_order_lifecycles)
            .ensure_order_absent(order.id);
        let placed_market_minute = self
            .stock_calendar_minute(*code)
            .expect("NPC 报价本股分钟必须合法")
            .expect("closed 证券不得建立报价生命周期");
        let lifetime_minutes = self.npc_quote_lifetime_minutes_at_quote(
            account, code, order, last_price, best_bid, best_ask,
        );
        let day_end = self
            .stock_calendar_day(*code)
            .expect("NPC 报价本股交易日必须合法")
            .expect("closed 证券不得建立报价生命周期")
            .checked_add(1)
            .and_then(|day| day.checked_mul(u64::from(GAME_INTRADAY_MINUTES_PER_DAY)))
            .expect("session day plus one fits market-minute range");
        let expires_market_minute = placed_market_minute
            .checked_add(lifetime_minutes)
            .expect("NPC quote lifetime fits market-minute range")
            .min(day_end);
        pipeline::quote_expiry::NpcOrderLifecycleBook::new(&mut self.state.npc_order_lifecycles)
            .append_prepared(NpcOrderLifecycle {
                account,
                code: *code,
                order_id: order.id,
                placed_market_minute,
                expires_market_minute,
            });
    }

    #[cfg(test)]
    fn npc_quote_lifetime_minutes(&self, account: AccountId, code: &StockId, order: &Order) -> u64 {
        let market = self
            .state
            .markets
            .get(code)
            .expect("NPC quote requires a known market");
        self.npc_quote_lifetime_minutes_at_quote(
            account,
            code,
            order,
            market.last_price(),
            market.best_bid(),
            market.best_ask(),
        )
    }

    /// 用接受时盘口生成分散的、日内有效的 NPC 撤单时间。这里的期限是行为模型，
    /// 不替代交易所的日内有效委托规则；数值被写入存档，恢复后不会再次抽样。
    fn npc_quote_lifetime_minutes_at_quote(
        &self,
        account: AccountId,
        code: &StockId,
        order: &Order,
        last_price: Money,
        best_bid: Option<Money>,
        best_ask: Option<Money>,
    ) -> u64 {
        let kind = self
            .state
            .accounts
            .get(&account)
            .expect("lifecycle registration only accepts an existing account")
            .kind();
        let base = match kind {
            AccountKind::Retail => 18_u64,
            AccountKind::Inst => 36_u64,
            AccountKind::Hot => 8_u64,
            AccountKind::Player
            | AccountKind::IssuerRepurchase
            | AccountKind::EtfMarketMaker
            | AccountKind::StabilizationFund => {
                panic!("non-strategy accounts must not receive NPC quote lifecycles",)
            }
        };
        let code_str = self
            .state
            .stocks
            .code(*code)
            .expect("lifecycle registration only accepts a cataloged stock");
        let tick_cents = self
            .state
            .setup
            .stocks
            .iter()
            .find(|stock| stock.code.0 == *code_str)
            .expect("lifecycle registration only accepts a configured stock")
            .tick
            .cents();
        let spread_ticks = match (best_bid, best_ask) {
            (Some(bid), Some(ask)) => (ask.cents() - bid.cents()).max(0) / tick_cents,
            _ => 1,
        };
        let quote_distance_ticks = (order.price.cents() - last_price.cents()).unsigned_abs()
            / u64::try_from(tick_cents).expect("market tick is positive");
        let volatility_ticks = self
            .state
            .price_history
            .get(code)
            .map(|history| {
                let (low, high) = history
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(low, high), price| {
                        (low.min(price.cents()), high.max(price.cents()))
                    });
                if low == i64::MAX {
                    0
                } else {
                    (high - low) / tick_cents
                }
            })
            .unwrap_or(0);
        // 抖动种子按代码字符串派生（保持既有数值路径不变，ADR 0041）。
        let jitter_code = StockCode(
            self.state
                .stocks
                .code(*code)
                .expect("lifecycle registration only accepts a cataloged stock")
                .to_string(),
        );
        let deterministic_jitter = self.state.seed
            ^ account.0.rotate_left(17)
            ^ order.id.0.rotate_left(31)
            ^ stock_code_hash(&jitter_code);
        let jitter = deterministic_jitter % (base / 2 + 1);
        base.saturating_add(u64::try_from(spread_ticks).unwrap_or(u64::MAX).min(8))
            .saturating_add(quote_distance_ticks.min(12))
            .saturating_add(jitter)
            .saturating_sub(
                u64::try_from(volatility_ticks)
                    .unwrap_or(u64::MAX)
                    .min(base / 2),
            )
            .clamp(1, 60)
    }

    fn is_active_parent_child(
        &self,
        account: AccountId,
        code: &StockId,
        order_id: OrderId,
    ) -> bool {
        match self.state.plans.active_entry(account, code) {
            Some(crate::plans::PlanEntry::Investor(plan)) => {
                plan.active_child_order_id() == Some(order_id)
            }
            Some(crate::plans::PlanEntry::IssuerRepurchase(plan)) => {
                assert!(
                    plan.execution().is_none(),
                    "公司计划尚未接入真实子单来源：{:?}",
                    plan.plan_id()
                );
                false
            }
            None => false,
        }
    }

    fn remove_npc_order_lifecycle(
        &mut self,
        account: AccountId,
        code: &StockId,
        order_id: OrderId,
    ) {
        pipeline::quote_expiry::NpcOrderLifecycleBook::new(&mut self.state.npc_order_lifecycles)
            .remove(account, code, order_id);
    }

    ///
    /// 玩家账户不存在 → [`SessionError::UnknownPlayer`]（致命错误显式返回，铁律二）。
    pub fn enqueue_player_intent(
        &mut self,
        player_id: AccountId,
        intent: Intent,
    ) -> Result<(), SessionError> {
        self.require_player_ingress_policy()?;
        if let Some(binding) = &self.ingress {
            return binding.source.enqueue_player_intent(player_id, intent);
        }
        let account = self
            .state
            .accounts
            .get(&player_id)
            .ok_or(SessionError::UnknownPlayer(player_id))?;
        if account.kind() != AccountKind::Player {
            return Err(SessionError::NotPlayer(player_id));
        }
        let received = self
            .state
            .ingress_receipt_cursors
            .receive(player_id, intent)?;
        self.state.pending_player.push(received);
        Ok(())
    }

    /// 生成存档（精确到交易日）。
    /// 在 DayBoundary 后调用 → snapshot 含 end_of_day 后的状态（last_close 已更新）。
    fn save_snapshot_projection(&self) -> SaveSnapshot {
        SaveSnapshot {
            seq: self.state.seq,
            tick: self.state.tick,
            markets: self
                .state
                .markets
                .iter()
                .map(|(code, market)| {
                    (
                        *code,
                        SaveMarketSnap {
                            last_price: market.last_price(),
                            last_close: market.last_close(),
                        },
                    )
                })
                .collect(),
            accounts: self
                .state
                .accounts
                .iter()
                .map(|(id, account)| {
                    (
                        *id,
                        SaveAccountSnap {
                            cash: account.cash(),
                            positions: account
                                .positions()
                                .iter()
                                .map(|(code, position)| {
                                    (
                                        *code,
                                        PositionSnap {
                                            qty: position.qty(),
                                            t1_locked: position.t1_locked(),
                                            invested_cents: position.invested_cents(),
                                            recovered_cents: position.recovered_cents(),
                                        },
                                    )
                                })
                                .collect(),
                        },
                    )
                })
                .collect(),
            daily_candles: self
                .state
                .candle_book
                .histories()
                .iter()
                .map(|(code, history)| (*code, history.iter().cloned().collect()))
                .collect(),
            active_daily_candles: self.state.candle_book.active().clone(),
        }
    }

    fn current_session_event_index(&self) -> Option<u64> {
        self.published_session_index
            .filter(|(tick, _)| *tick == self.tick())
            .map(|(_, index)| index)
    }

    fn save_projection(&self, runtime_state: SavedRuntimeState) -> SaveSlot {
        SaveSlot {
            market_memberships: self.state.memberships.clone(),
            runtime_state,
            setup: self.state.setup.clone(),
            seed: self.state.seed,
            snapshot: self.save_snapshot_projection(),
            desk_mirrored_resting: !self.state.desk_book_mirror.is_empty(),
            resting_orders: if self.state.desk_book_mirror.is_empty() {
                self.state
                    .markets
                    .iter()
                    .map(|(code, market)| (*code, market.resting_orders()))
                    .collect()
            } else {
                // D5 fault1042 收口：runtime 形态的在场委托=desk 镜像
                //（session 旧簿恒空——计划在途子单的重建校验需要）。
                // filled 面置零（镜像不承载 desk 成交累计——审计面由
                // ledger（desk 事实）承载；置零使 Order 出生校验自洽）。
                self.state
                    .desk_book_mirror
                    .iter()
                    .map(|(code, mirror)| {
                        (
                            *code,
                            mirror
                                .orders
                                .iter()
                                .map(|(owner, side, price, qty, serial, fv, fq)| {
                                    // Sol 终审四审 A3→五审件 1 修正：
                                    // original=余量+**真实**成交量（desk
                                    // 权威计数——限价单允许价优成交，
                                    // 此前"成交额÷限价"换算在价优下
                                    // 失真：100@990 存成 99——判决反例）。
                                    Order {
                                        id: OrderId(*serial),
                                        owner: *owner,
                                        side: *side,
                                        price: *price,
                                        qty: *qty,
                                        original_qty: qty.saturating_add(*fq),
                                        filled_qty: *fq,
                                        filled_value: Money::from_cents(*fv),
                                        // 收官再复核建议 1：seq 保留**本地时间序**
                                        //（desk serial——"每股下一时间序"域，
                                        // orderbook.rs 恢复约束 seq<next_seq
                                        // 与游标链同基）；id 才是 wire 编码
                                        // 身份。此前写编码值使 seq≈2^32 域
                                        // 漂移。
                                        seq: crate::runtime::group::desk_order_serial(*serial),
                                    }
                                })
                                .collect::<Vec<Order>>(),
                        )
                    })
                    .collect()
            },
            // Sol 四轮修复：序号游标=三源逐股 max（只增不减——R26 空簿
            // 也保留已耗序号）：旧簿 book_next_sequence（旧管线/restore
            // 载入）、desk 镜像 next_serial（runtime 权威）、会话级
            // 缓存 runtime_desk_serial_cursors（镜像瞬态缺席的兜底）。
            book_next_sequences: self
                .state
                .markets
                .keys()
                .map(|code| (*code, self.runtime_book_next_sequence(code)))
                .collect(),
            filled_orders: self
                .state
                .markets
                .iter()
                .map(|(code, market)| {
                    (
                        *code,
                        market
                            .filled_orders()
                            .into_iter()
                            .map(|(id, owner)| FilledOrderSnap { id, owner })
                            .collect(),
                    )
                })
                .collect(),
            price_history: self
                .state
                .price_history
                .iter()
                .map(|(code, prices)| (*code, prices.iter().copied().collect()))
                .collect(),
            market_minute_closes: self.state.market_minute_closes.clone(),
            market_minute_bars: self.state.market_minute_bars.clone(),
            retained_market_days: self.state.retained_market_days.clone(),
            personal_trade_confirmations: self
                .state
                .personal_trade_confirmations
                .iter()
                .map(|(account, history)| (*account, history.iter().cloned().collect()))
                .collect(),
            session_event_index: self.current_session_event_index(),
            receipt_watermark: self.state.receipt_watermark,
            rng_state: self.state.rng.state,
            npc_attention: self.state.npc_attention.to_map(),
            retail_experience: self.state.retail_experience.to_map(),
            npc_order_lifecycles: self.state.npc_order_lifecycles.clone(),
            pending_player: self.state.pending_player.clone(),
            ingress_receipt_cursors: self.state.ingress_receipt_cursors.clone(),
            next_order_id: {
                // D5 fault2079：desk 镜像档的在场委托 id=desk serial——
                // next_order_id 须严格大于全部（session 域与 desk serial
                // 域取 max）。
                let mirror_max = self
                    .state
                    .desk_book_mirror
                    .values()
                    .flat_map(|mirror| {
                        mirror
                            .orders
                            .iter()
                            .map(|(_, _, _, _, serial, _, _)| *serial)
                    })
                    .max()
                    .unwrap_or(0);
                // Sol 五审复核收口→六审 v6 方案 A：desk 游标域（next_serial
                // >全部已耗序号——含已闭合单）与经历行/计划链的 desk 域
                // OrderId（`(stock<<32)|serial`——新编码域最大 2^53−2
                // 恒内含 js_safe wire 域，夹取退役）一并入下界——此前
                // 仅镜像在册 serial+1：闭合单 id 使 fault2044 显红。
                let mut floor = mirror_max.saturating_add(1);
                for (code, mirror) in &self.state.desk_book_mirror {
                    floor = floor.max(crate::runtime::group::desk_order_id(
                        code.0 as crate::runtime::StockIdx,
                        mirror.next_serial,
                    ));
                }
                for (idx, cursor) in self.state.runtime_desk_serial_cursors.iter().enumerate() {
                    floor = floor.max(crate::runtime::group::desk_order_id(
                        idx as crate::runtime::StockIdx,
                        *cursor,
                    ));
                }
                self.state.next_order_id.max(floor)
            },
            civil_clock: self.state.civil_clock.save(),
            // 权威状态连续性（完整存档）：公司域与个体决策链权威状态全量入档。
            company_state: self.state.companies.save(),
            report_correction_operations: self.state.report_corrections.completed.clone(),
            public_library: self.state.library.as_ref().clone(),
            disclosures: self.state.disclosures.clone(),
            plans: self.state.plans.clone(),
            urgency_policy: self.state.urgency_policy,
            information_states: self
                .state
                .belief_participants
                .iter()
                .map(|(id, participant)| (*id, participant.information().clone()))
                .collect(),
            belief_books: self
                .state
                .belief_participants
                .iter()
                .map(|(id, participant)| (*id, participant.belief().clone()))
                .collect(),
            watchlists: self
                .state
                .belief_participants
                .iter()
                .map(|(id, participant)| (*id, participant.watchlist().clone()))
                .collect(),
            price_memories: self
                .state
                .belief_participants
                .iter()
                .map(|(id, participant)| (*id, participant.price_memory().clone()))
                .collect(),
            history_reads: self.state.history_reads.to_map(),
            etf_market_maker: self.state.etf_market_maker.clone(),
            etf_custody: self.state.etf_custody.clone(),
            stabilization_state: self.state.stabilization_state.clone(),
            day_start_tick: Some(self.state.day_start_tick),
            day_index: Some(self.state.day),
            pending_day_timing: self.state.pending_day_timing,
            dynamic_listings: self.state.dynamic_listings.clone(),
        }
    }

    /// 从存档恢复权威账户、市场、日 K 与两种竞价阶段的未成交委托。
    ///
    /// 流程：
    /// 1. new(setup, seed) → 新建 session（含初始持仓分配）
    /// 2. 清空所有账户持仓 → 用快照精确覆盖（cash + positions invested/recovered/t1_locked）
    /// 3. 覆盖每只股票的 last_price/last_close
    /// 4. 重建连续竞价订单簿并校验深度；恢复 tick/day/seq 与集合竞价队列
    ///
    /// 不保留：前端派生的分时采样。策略价格窗口和 RNG 状态会被精确恢复。
    pub fn restore(save: &SaveSlot) -> Result<GameSession, SessionError> {
        Self::restore_with_compute(save, crate::compute::ComputeContext::shared_default()?)
    }

    /// 恢复路径与宿主计算资源显式绑定；restore 继续使用 direct-engine 默认上下文。
    pub fn restore_with_compute(
        save: &SaveSlot,
        compute: std::sync::Arc<crate::compute::ComputeContext>,
    ) -> Result<GameSession, SessionError> {
        // T3 批四·staged 决策槽防串扰（同 new_with_compute）。
        #[cfg(test)]
        crate::session::pipeline::staged_decision::clear();
        save.restore_runtime_topology()?;
        let mut sess = GameSession::new_with_compute(save.setup.clone(), save.seed, compute)?;
        if let Some(index) = save.session_event_index {
            if index > save.snapshot.seq || index > crate::orderbook::js_safe_u64::MAX {
                return Err(SessionError::InvalidSave(ValidationFault::bare(3018)));
            }
            sess.published_session_index = Some((save.snapshot.tick, index));
        }
        sess.fresh_initial_allocation = false;
        // B3 远程登录：恢复成员关系并为快照中的成员账户补建 Player 账户
        // （新局构造只带 local-owner 的账户 0 与 NPC 账户；多成员档的账户
        // 在快照精确覆盖之前补齐，见 validate 的账户集合恰好校验）。
        sess.state.memberships = save.market_memberships.clone();
        // 校验并恢复 ETF 做市商与平准基金运行态（与 setup 在场严格一致，缺席或多余显式拒绝）。
        if save.etf_market_maker.is_some() != save.setup.etf_market.is_some() {
            return Err(SessionError::InvalidSave(ValidationFault::bare(3021)));
        }
        if save.etf_custody.is_some() != save.setup.etf_market.is_some() {
            return Err(SessionError::InvalidSave(ValidationFault::bare(3025)));
        }
        if let Some(vault) = &save.etf_custody {
            if vault.basket_unit_shares == 0
                || vault.issued_shares % u64::from(vault.basket_unit_shares) != 0
            {
                return Err(SessionError::InvalidSave(ValidationFault::bare(3025)));
            }
            let baskets = vault.issued_baskets();
            for comp in &vault.pcf {
                let expected = baskets
                    .checked_mul(u64::from(comp.shares_per_basket))
                    .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(3025)))?;
                let locked = vault.locked_constituents.get(&comp.code).copied().unwrap_or(0);
                let substituted = vault
                    .substituted_constituents
                    .get(&comp.code)
                    .copied()
                    .unwrap_or(0);
                if locked.checked_add(substituted) != Some(expected) {
                    return Err(SessionError::InvalidSave(ValidationFault::bare(3025)));
                }
            }
        }
        if save.stabilization_state.is_some() != save.setup.stabilization_fund.is_some() {
            return Err(SessionError::InvalidSave(ValidationFault::bare(3022)));
        }
        sess.state.etf_market_maker = save.etf_market_maker.clone();
        sess.state.etf_custody = save.etf_custody.clone();
        sess.state.stabilization_state = save.stabilization_state.clone();
        if let Some(state) = &mut sess.state.stabilization_state {
            if state.turnover_day.is_none() {
                // 已归档的非玩家回单可能释放，旧版累计动作估算无法反推已成交金额。
                state.turnover_day = Some(save.civil_clock.current_date);
                state.partial_turnover = true;
                state.daily_buy_amount = Money::ZERO;
                state.daily_sell_amount = Money::ZERO;
                state.total_buy_amount = Money::ZERO;
                state.total_sell_amount = Money::ZERO;
            } else if state.turnover_day > Some(save.civil_clock.current_date)
                || state.daily_buy_amount < Money::ZERO
                || state.daily_sell_amount < Money::ZERO
                || state.daily_buy_amount > state.total_buy_amount
                || state.daily_sell_amount > state.total_sell_amount
            {
                return Err(SessionError::InvalidSave(ValidationFault::bare(3022)));
            }
        }
        sess.state.dynamic_listings = save.dynamic_listings.clone();
        for member in save.market_memberships.members.values() {
            if !sess.state.accounts.contains_key(&member.account_id) {
                sess.state.accounts.insert(
                    member.account_id,
                    Account::new(member.account_id, AccountKind::Player, Money::ZERO),
                );
            }
        }

        // 清空初始持仓分配 → 用快照精确覆盖
        for acc in sess.state.accounts.values_mut() {
            acc.restore_balances(acc.cash(), BTreeMap::new());
        }

        // 恢复账户状态（cash + positions 精确值）
        for (id, snap_acc) in &save.snapshot.accounts {
            let acc = sess
                .fixture_account_mut(id)
                .expect("validated save account set exactly matches setup");
            acc.restore_balances(
                snap_acc.cash,
                snap_acc
                    .positions
                    .iter()
                    .map(|(code, pos)| {
                        (
                            *code,
                            crate::account::Position::from_restored_parts(
                                pos.qty,
                                pos.t1_locked,
                                pos.invested_cents,
                                pos.recovered_cents,
                            ),
                        )
                    })
                    .collect(),
            );
        }

        // 恢复市场状态（last_price/last_close）
        for (code, snap_mkt) in &save.snapshot.markets {
            let market = sess
                .state
                .markets
                .get_mut(code)
                .expect("validated save market set exactly matches setup");
            market.restore_prices(snap_mkt.last_price, snap_mkt.last_close);
        }

        sess.state.tick = save.snapshot.tick;
        let restored_mode = pipeline::phase::PhasePolicy::capture(&sess).matching_mode();
        for (code, market) in &mut sess.state.markets {
            market.set_matching_mode(restored_mode).map_err(|_| {
                SessionError::InvalidSave(ValidationFault::new(1038, vec![u64::from(code.0), 0]))
            })?;
        }
        // 保留原始时间排序键与历史游标；空簿也可能已有已撤/已成交委托。
        // 在私有订单簿内验证，不允许恢复过程产生新的成交。
        for (code, market) in &mut sess.state.markets {
            if save.desk_mirrored_resting {
                // D5：desk 镜像档——在场委托权威=desk（ledger 种子恢复），
                // 旧簿装载跳过（镜像单重建会与 desk 双载且交叉簿形态
                // 使 set_matching_mode 显红 fault1038）；簿序游标仍装载
                // （save 对拍的 book_next_sequences 域一致性）。
                market
                    .restore_resting_orders(&[], save.book_next_sequences[code])
                    .map_err(|_error| {
                        SessionError::InvalidSave(ValidationFault::new(
                            1038,
                            vec![u64::from(code.0), 0],
                        ))
                    })?;
                // Sol 终审四审游标族：镜像档回装**携带在场委托**——
                // 此前空条目占位使 restore 静点（未 step）的 save 投影
                // resting_orders 丢失挂单（sparse FIFO key 族显红）；
                // desk 种子仍由首拍 install 重建权威，此处回填仅为
                // 静点读面/存档往返一致（filled_value 档面已按 A3 修
                // 复承载真实累计）。
                let orders = save
                    .resting_orders
                    .get(code)
                    .map(|orders| {
                        orders
                            .iter()
                            .map(|o| {
                                (
                                    o.owner,
                                    o.side,
                                    o.price,
                                    o.qty,
                                    o.id.0,
                                    o.filled_value.cents(),
                                    o.filled_qty,
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let next_serial = save.book_next_sequences[code];
                let last_price = market.last_price();
                sess.state.desk_book_mirror.insert(
                    *code,
                    std::sync::Arc::new(DeskBookMirror {
                        orders,
                        last_price,
                        public_cutoff_serial: save
                            .runtime_state
                            .book_public_cutoff_sequences
                            .get(code)
                            .copied()
                            .unwrap_or(0),
                        next_serial,
                    }),
                );
                continue;
            }
            let orders = save
                .resting_orders
                .get(code)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            market
                .restore_resting_orders(orders, save.book_next_sequences[code])
                .map_err(|_error| {
                    // fault1038: 恢复连续竞价挂单失败。ctx[0] = StockId；
                    // 槽1 待 C 批数值化（原文本为内层错误文本）。
                    SessionError::InvalidSave(ValidationFault::new(
                        1038,
                        vec![u64::from(code.0), 0],
                    ))
                })?;
        }
        for (code, filled) in &save.filled_orders {
            sess.state
                .markets
                .get_mut(code)
                .expect("validated filled-order market must exist")
                .restore_filled_orders(filled.iter().map(|order| (order.id, order.owner)))
                .map_err(|_error| {
                    // fault1039: 恢复已成交委托记录失败。ctx[0] = StockId；
                    // 槽1 待 C 批数值化（原文本为内层错误文本）。
                    SessionError::InvalidSave(ValidationFault::new(
                        1039,
                        vec![u64::from(code.0), 0],
                    ))
                })?;
        }
        // 恢复进度（兼容旧档：缺省 day_start_tick 时按等长交易日推导）
        sess.state.tick = save.snapshot.tick;
        sess.state.day = save.trading_day()?;
        sess.state.day_start_tick = match save.day_start_tick {
            Some(start) if start > save.snapshot.tick => {
                return Err(SessionError::InvalidSave(ValidationFault::bare(1040)));
            }
            Some(start) => start,
            None => u64::from(sess.state.day)
                .checked_mul(save.setup.ticks_per_day)
                .ok_or_else(|| SessionError::InvalidSave(ValidationFault::bare(1040)))?,
        };
        sess.state.day_actual_start_tick = sess.state.day_start_tick;
        sess.state.pending_day_timing = save.pending_day_timing;
        sess.state.seq = save.snapshot.seq;
        // 恢复自然日时钟；全量校验其自洽性，并使用随存档冻结的政策。
        sess.state.civil_clock = CivilClock::from_parts_for_exchanges(
            save.setup.start_date,
            &save.civil_clock,
            save.setup
                .stocks
                .iter()
                .map(|stock| session_calendar_exchange(stock.exchange)),
        )?;
        sess.market_calendar_source = Self::calendar_source_for(
            &sess.state.setup,
            &sess.state.stocks,
            &sess.state.civil_clock,
        )?;
        sess.market_calendar_day = None;
        validate_saved_order_state(&sess, save)?;
        sess.state.next_order_id = save.next_order_id;

        // 当前存档完整覆盖所有影响后续演进的确定性状态。
        sess.state.candle_book.replace_histories(
            save.snapshot
                .daily_candles
                .iter()
                .map(|(code, candles)| (*code, candles.clone().into()))
                .collect(),
        );
        sess.state
            .candle_book
            .replace_active(save.snapshot.active_daily_candles.clone());
        sess.state.price_history = save
            .price_history
            .iter()
            .map(|(code, prices)| (*code, prices.iter().copied().collect()))
            .collect();
        sess.state.market_minute_closes = save.market_minute_closes.clone();
        sess.state.market_minute_bars = save.market_minute_bars.clone();
        sess.state.retained_market_days = save.retained_market_days.clone();
        sess.state.personal_trade_confirmations = save
            .personal_trade_confirmations
            .iter()
            .map(|(account, rows)| {
                let mut history = crate::experience::AppendOnlyHistory::default();
                for row in rows {
                    history.push(row.clone());
                }
                (*account, history)
            })
            .collect();
        sess.state.receipt_watermark = save.receipt_watermark;
        sess.state.rng.state = save.rng_state;
        let mut restored_attention = BTreeMap::new();
        for (id, saved_state) in &save.npc_attention {
            let reconstructed = sess
                .state
                .npc_attention
                .get(id)
                .expect("validated attention account must exist after reconstruction");
            let probability_scale = reconstructed
                .base_probability
                .abs()
                .max(saved_state.base_probability.abs());
            let differs_beyond_json_roundtrip =
                (reconstructed.base_probability - saved_state.base_probability).abs()
                    > probability_scale * f64::EPSILON * 4.0;
            let variable_granularity = save.day_start_tick.is_some_and(|start| {
                u64::from(sess.state.day)
                    .checked_mul(save.setup.ticks_per_day)
                    .is_none_or(|uniform| uniform != start)
            });
            if differs_beyond_json_roundtrip && !variable_granularity {
                // fault1041: 恢复的 NPC 注意力基础概率与确定性重建值不符（超出 JSON 往返容差）。
                // ctx[0] = AccountId；ctx[1] = 存档值 f64 位模式，ctx[2] = 重建值 f64 位模式
                // （f64 以 IEEE-754 位模式入槽，C 批可改定点点表示）。
                return Err(SessionError::InvalidSave(ValidationFault::new(
                    1041,
                    vec![
                        id.0,
                        saved_state.base_probability.to_bits(),
                        reconstructed.base_probability.to_bits(),
                    ],
                )));
            }
            // 基础概率来自账户的确定性行为档案，不是随时间演进的状态。
            // 跨平台 libm（如 Linux glibc 与 Windows UCRT 的 exp_m1）或 JSON 往返可能造成
            // 末位 1~2 ULP 偏差；既已通过上方 4*EPSILON 容差校验，保留存档内与
            // runtime_state.strategy_states 一致的 saved_state.base_probability，
            // 避免用本机重算值覆盖后在 restore_runtime_state 触发 fault2210；
            // 若档内 attention 与 strategy 确实不一致，仍会由 fault2210 显式拒绝。
            let effective_base_probability = saved_state.base_probability;
            restored_attention.insert(
                *id,
                NpcAttentionState {
                    information_cadence: saved_state.information_cadence,
                    next_information_check: saved_state.next_information_check,
                    base_probability: effective_base_probability,
                    next_attention_candidate_tick: saved_state.next_attention_candidate_tick,
                    rng_state: saved_state.rng_state,
                    discovery_rng_state: saved_state.discovery_rng_state,
                },
            );
        }
        sess.state.npc_attention = restored_attention.into();
        sess.state.attention_scheduler = sess
            .state
            .npc_attention
            .iter()
            .map(|(id, state)| (state.next_attention_candidate_tick, *id))
            .collect();
        sess.state.retail_experience = save.retail_experience.clone().into();
        sess.state.npc_order_lifecycles = save.npc_order_lifecycles.clone();
        sess.state.pending_player = save.pending_player.clone();
        sess.state.ingress_receipt_cursors = save.ingress_receipt_cursors.clone();
        // 诊断缓存不属于存档事实，恢复后由实际 tick 重新生成。
        sess.state.last_retail_decisions.clear();

        // 权威状态连续性（完整存档）：公司域与个体决策链权威状态直接从档恢复——不再前史
        // 重放、不再复位信念/计划/信息集、不再剥离 linked_plan_id。new() 重建
        // 的 prehistory/时钟接线是确定性产物，被下列赋值整体覆盖。
        // 个体状态账户集合精确匹配确定性重建（populate_npcs 按 seed+ordinal
        // 重建信念机构集合）：缺失任一账户的个人状态 = 不完整存档。
        let expected_belief_accounts: BTreeSet<AccountId> =
            sess.state.belief_participants.keys().copied().collect();
        let saved_belief_accounts: BTreeSet<AccountId> =
            save.belief_books.keys().copied().collect();
        if expected_belief_accounts != saved_belief_accounts {
            // fault1045: 存档个人状态账户集合与确定性重建集合不一致。
            // 槽0/槽1 待 C 批数值化（原文本为两个 AccountId 集合的 Debug 文本——集合差异无数值槽）。
            return Err(SessionError::InvalidSave(ValidationFault::new(
                1045,
                vec![0, 0],
            )));
        }
        sess.state.companies = match (&sess.state.companies, &save.company_state) {
            (
                SessionCompanies::LegacyOperations(rebuilt),
                SavedSessionCompanies::LegacyOperations {
                    operations,
                    closing,
                    groups,
                },
            ) => {
                if rebuilt.operations.companies.keys().collect::<BTreeSet<_>>()
                    != operations.companies.keys().collect::<BTreeSet<_>>()
                {
                    return Err(SessionError::InvalidSave(ValidationFault::new(
                        1043,
                        vec![0, 0],
                    )));
                }
                for (id, company) in &operations.companies {
                    if company.spec() != rebuilt.operations.companies[id].spec() {
                        return Err(SessionError::InvalidSave(ValidationFault::new(
                            1044,
                            vec![u64::from(id.0)],
                        )));
                    }
                }
                SessionCompanies::LegacyOperations(company_state::LegacyCompanyState {
                    registry: rebuilt.registry.clone(),
                    operations: std::sync::Arc::new(operations.clone()),
                    closing: std::sync::Arc::new(closing.clone()),
                    groups: groups.clone(),
                })
            }
            (
                SessionCompanies::CompanySystem(rebuilt),
                SavedSessionCompanies::CompanySystem {
                    system,
                    corporate_actions,
                },
            ) => {
                if system.history_start() != rebuilt.system.history_start() {
                    return Err(crate::company::CompanySystemError::SystemState(
                        "公司前史起点与 setup 的结算周期/期数不一致".into(),
                    )
                    .into());
                }
                let committed_through = save
                    .civil_clock
                    .current_date
                    .prev()
                    .map_err(crate::calendar::CalendarError::from)?;
                company_capital_restore::validate_company_capital_restore(
                    company_capital_restore::CapitalRestoreInput {
                        setup_stocks: &save.setup.stocks,
                        setup_issuers: rebuilt.system.issuers(),
                        system,
                        actions: corporate_actions,
                        account_kinds: &sess
                            .state
                            .accounts
                            .iter()
                            .map(|(id, account)| (*id, account.kind()))
                            .collect(),
                        catalog: &sess.state.stocks,
                        calendar: sess.state.civil_clock.calendar(),
                        committed_through,
                        approved_through: save.civil_clock.current_date,
                        queue_current_day: save.civil_clock.current_date,
                        allow_pending_rights_queue: false,
                        initial_par: save
                            .setup
                            .auto_corporate_foundation
                            .then_some(save.setup.par_value_per_share)
                            .flatten(),
                    },
                )?;
                SessionCompanies::CompanySystem(Box::new(company_state::SystemCompanyState {
                    system: std::sync::Arc::new(system.export_state()),
                    corporate_actions: corporate_actions.clone(),
                }))
            }
            _ => return Err(SessionError::InvalidSave(ValidationFault::bare(1064))),
        };
        sess.state.library = std::sync::Arc::new(save.public_library.clone());
        sess.state.disclosures = save.disclosures.clone();
        company_correction_restore::validate_completed(
            &save.report_correction_operations,
            &sess.state.companies,
            &sess.state.library,
            sess.state.civil_clock.current_date(),
        )?;
        sess.state.report_corrections.completed = save.report_correction_operations.clone();
        for id in save.plans.plan_ids() {
            let entry = save.plans.entry(id).expect("计划迭代身份存在");
            let account = sess.state.accounts.get(&entry.account()).ok_or_else(|| {
                SessionError::InvalidSave(ValidationFault::new(2142, id.error_context()))
            })?;
            if matches!(entry, crate::plans::PlanEntry::Investor(_))
                && account.kind() == AccountKind::IssuerRepurchase
            {
                return Err(crate::company::CompanySystemError::SystemState(format!(
                    "回购专户 {:?} 不能持有 Investor 个人计划 {id:?}",
                    entry.account()
                ))
                .into());
            }
        }
        sess.state.plans = save.plans.clone();
        // 执行腿在途子单的剩余数量从真实订单簿/竞价队列重建（唯一 owner 的
        // restore 路径；旧 `parent_orders` 镜像已删除）。
        let active_plan_ids = sess.state.plans.active_plan_ids();
        for plan_id in active_plan_ids {
            if let crate::plans::PlanEntry::IssuerRepurchase(plan) =
                sess.state.plans.entry(plan_id).expect("活动计划身份存在")
            {
                if plan.execution().is_some() {
                    return Err(SessionError::InvalidSave(ValidationFault::new(
                        2183,
                        plan_id.error_context(),
                    )));
                }
                continue;
            }
            let (account, code, direction, active_id) = {
                let plan = sess
                    .state
                    .plans
                    .plan(plan_id)
                    .expect("active plan ids resolve");
                match plan.active_child_order_id() {
                    Some(active_id) => (plan.account(), *plan.code(), plan.direction(), active_id),
                    None => continue,
                }
            };
            let active_quantities = save
                .resting_orders
                .get(&code)
                .into_iter()
                .flatten()
                .filter(|order| {
                    order.id == active_id && order.owner == account && order.side == direction
                })
                .map(|order| order.qty)
                .collect::<Vec<_>>();
            let [remaining_qty] = active_quantities.as_slice() else {
                // fault1042: 计划在途子委托无法唯一重建（竞价/连续簿命中数 ≠ 1）。
                // ctx[0..4] = owner 高/低 u32、sequence 高/低 u32；ctx[4] = StockId。
                return Err(SessionError::InvalidSave(ValidationFault::new(
                    1042,
                    plan_id.error_context_with([u64::from(code.0)]),
                )));
            };
            // 以真实订单余量做 checked exposure 校验：恢复不得用簿上余量盖过
            // 计划份额目标（旧 fault2173 的语义迁移到唯一 owner）。
            let filled = sess
                .state
                .plans
                .plan(plan_id)
                .expect("active plan ids resolve")
                .filled_qty();
            let exposure = u64::from(filled)
                .checked_add(u64::from(*remaining_qty))
                .ok_or_else(|| {
                    // fault2185：执行腿在途风险敞口溢出或超目标；ctx[0..4]=PlanId 四槽，ctx[4]=StockId。
                    SessionError::InvalidSave(ValidationFault::new(
                        2185,
                        plan_id.error_context_with([u64::from(code.0)]),
                    ))
                })?;
            if let crate::plans::PlanTarget::ShareCount(target) = sess
                .state
                .plans
                .plan(plan_id)
                .expect("active plan ids resolve")
                .target()
            {
                if exposure > u64::from(target) {
                    // fault2185：执行腿在途风险敞口溢出或超目标；ctx[0..4]=PlanId 四槽，ctx[4]=StockId。
                    return Err(SessionError::InvalidSave(ValidationFault::new(
                        2185,
                        plan_id.error_context_with([u64::from(code.0)]),
                    )));
                }
            }
            sess.state
                .plans
                .restore_child_remaining_qty(plan_id, Some(*remaining_qty))
                .map_err(|_error| {
                    // fault1042：执行腿与真实订单簿不一致。
                    SessionError::InvalidSave(ValidationFault::new(
                        1042,
                        plan_id.error_context_with([u64::from(code.0)]),
                    ))
                })?;
        }
        sess.state.urgency_policy = save.urgency_policy;
        sess.state.belief_participants = save
            .belief_books
            .iter()
            .map(|(id, belief)| {
                (
                    *id,
                    BeliefParticipantState::new(
                        save.watchlists[id].clone(),
                        save.price_memories[id].clone(),
                        save.information_states[id].clone(),
                        belief.clone(),
                    ),
                )
            })
            .collect();
        sess.state.history_reads = save.history_reads.clone().into_iter().collect();
        sess.reconcile_institutional_holdings()?;
        // 与 new() 相同的进程内接线（观察者 hook 不入档，恢复后重装）。
        sess.state.disclosures.install(&mut sess.state.civil_clock);

        // 最后原子替换权威运行状态；账户、市场、订单、ID/seq 与 RNG 校验均已完成。
        // 计划/信念/信息域均已恢复，runtime 可以对完整 live-order 域做交叉校验。
        persistence::restore_runtime_state(&mut sess, &save.runtime_state)?;

        #[cfg(feature = "simulation-diagnostics")]
        sess.causal_record(crate::diagnostics::causal::CausalFactKind::ObservationRestart)?;
        let projections = sess.repurchase_restore_projections()?;
        if !projections.is_empty() {
            let mut cash = Money::ZERO;
            let mut shares = BTreeMap::<StockId, u64>::new();
            let owner = projections.values().next().expect("非空回购集合").account;
            for projection in projections.values() {
                cash = cash
                    .add(projection.funding_amount)
                    .and_then(|sum| sum.sub(projection.book_gross))
                    .and_then(|sum| sum.sub(projection.book_fees))
                    .and_then(|sum| sum.sub(projection.recycled))
                    .map_err(|error| SessionError::UnsupportedCapitalBoundary(error.to_string()))?;
                let slot = shares
                    .entry(StockId(u32::from(projection.stock)))
                    .or_default();
                *slot = slot
                    .checked_add(projection.inventory_shares)
                    .ok_or_else(|| {
                        SessionError::UnsupportedCapitalBoundary("回购恢复股数溢出".into())
                    })?;
            }
            if save
                .resting_orders
                .values()
                .flatten()
                .any(|order| order.owner == owner)
                || save
                    .runtime_state
                    .live_envelopes
                    .iter()
                    .any(|envelope| envelope.key.account == owner)
            {
                return Err(SessionError::UnsupportedCapitalBoundary(
                    "回购日终恢复仍有专户活动订单或 envelope".into(),
                ));
            }
            let account = sess.account(owner).ok_or_else(|| {
                SessionError::UnsupportedCapitalBoundary("回购恢复缺少专户".into())
            })?;
            if account.cash() != cash
                || (0..sess.state.setup.stocks.len())
                    .map(|index| StockId(index as u32))
                    .any(|stock| {
                        u64::from(account.position(&stock).map_or(0, |p| p.qty()))
                            != shares.get(&stock).copied().unwrap_or(0)
                    })
            {
                return Err(SessionError::UnsupportedCapitalBoundary(
                    "回购恢复专户与唯一公司 book 预算／库存不一致".into(),
                ));
            }
        }
        Ok(sess)
    }
}

/// 将有限浮点数投影为 JSON 跨语言边界实际保存和读取的值。
///
/// `NpcAttentionState` 会进入存档；若运行时直接保留原始计算结果，JSON 数字格式的
/// 舍入可能让恢复后静态概率的最低有效位不同，从而破坏后续确定性重放。
fn json_canonical_f64(value: f64) -> Result<f64, SessionError> {
    let encoded = serde_json::to_string(&value).map_err(|_error| {
        // fault1046: f64 JSON 编码失败。槽0 待 C 批数值化（原文本为内层 serde 错误文本）。
        SessionError::InvalidSetup(ValidationFault::new(1046, vec![0]))
    })?;
    serde_json::from_str(&encoded).map_err(|_error| {
        // fault1047: f64 JSON 解码失败。槽0 待 C 批数值化（原文本为内层 serde 错误文本）。
        SessionError::InvalidSetup(ValidationFault::new(1047, vec![0]))
    })
}

/// 已完成日 K 从近到远，最多取 20 日。无历史或同期预期量为零时，按无量能信号处理。
/// 封单强度另用当日累计量保底，不能把这个保底值用作量比的分母。
pub(crate) fn observe_volume(
    history: impl ExactSizeIterator<Item = u64>,
    volume_today: u64,
    elapsed_fraction: f64,
) -> (f64, f64) {
    let count = history.len().min(20);
    let average = if count == 0 {
        0.0
    } else {
        history.take(count).map(|qty| qty as f64).sum::<f64>() / count as f64
    };
    let expected = average * elapsed_fraction;
    let today = volume_today as f64;
    let relative_volume = if expected > 0.0 { today / expected } else { 0.0 };
    (relative_volume, average.max(today))
}

/// A 股日内成交通常在开盘和尾盘更活跃。集合竞价分配 5% 的日量预期，连续竞价
/// 使用平滑 U 型累计曲线；该函数只定义观测基准，不生成任何成交量。
pub(crate) fn intraday_expected_volume_fraction(
    elapsed_ticks: u64,
    ticks_per_day: u64,
    auction_ticks: u64,
) -> f64 {
    const U_SHAPE_STRENGTH: f64 = 0.60;
    let auction_share = if auction_ticks > 0 { 0.05 } else { 0.0 };
    if elapsed_ticks >= ticks_per_day {
        return 1.0;
    }
    let auction_entry_ticks = auction_ticks * 2 / 3;
    if auction_entry_ticks > 0 && elapsed_ticks <= auction_entry_ticks {
        return auction_share * elapsed_ticks as f64 / auction_entry_ticks as f64;
    }
    if elapsed_ticks <= auction_ticks {
        return auction_share;
    }
    let continuous_ticks = ticks_per_day - auction_ticks;
    let progress = (elapsed_ticks - auction_ticks) as f64 / continuous_ticks as f64;
    let u_shaped = progress
        + U_SHAPE_STRENGTH * (std::f64::consts::TAU * progress).sin() / std::f64::consts::TAU;
    auction_share + (1.0 - auction_share) * u_shaped
}

#[cfg(test)]
mod candle_open_tests;

#[cfg(test)]
mod intraday_volume_curve_tests;

#[cfg(test)]
impl GameSession {
    pub(crate) fn auction_order_projection_for_test(
        &self,
    ) -> BTreeMap<StockId, Vec<AuctionOrderSnap>> {
        self.state
            .markets
            .iter()
            .filter(|(_, market)| market.matching_mode() == crate::orderbook::MatchingMode::Auction)
            .filter_map(|(code, market)| {
                let orders = market
                    .resting_orders()
                    .into_iter()
                    .map(|order| AuctionOrderSnap {
                        owner: order.owner,
                        side: order.side,
                        limit: order.price,
                        qty: order.qty,
                        order_id: order.id.0,
                    })
                    .collect::<Vec<_>>();
                (!orders.is_empty()).then_some((*code, orders))
            })
            .collect()
    }

    /// cfg(test) fixture 辅助：直接改写 tick/setup 后，把每只股票的 book 模式
    /// 重新对齐当前 PhasePolicy，保持统一不变量（模式只由交易阶段决定）。
    pub(crate) fn fixture_sync_market_modes_for_test(&mut self) {
        let mode = pipeline::phase::PhasePolicy::capture(self).matching_mode();
        for market in self.state.markets.values_mut() {
            market
                .set_matching_mode(mode)
                .expect("测试跳时后的空/未交叉簿可以进入目标阶段模式");
        }
    }

    pub(crate) fn fixture_append_auction_orders(
        &mut self,
        code: StockId,
        orders: Vec<AuctionOrderSnap>,
    ) -> Result<Option<Vec<AuctionOrderSnap>>, crate::MarketError> {
        let previous = self.auction_order_projection_for_test().remove(&code);
        let market = self
            .state
            .markets
            .get_mut(&code)
            .expect("竞价fixture股票必须存在");
        market.set_matching_mode(crate::orderbook::MatchingMode::Auction)?;
        let mut restored = market.resting_orders();
        let mut next_seq = market.book_next_sequence();
        for order in orders {
            restored.push(Order {
                id: OrderId(order.order_id),
                side: order.side,
                price: order.limit,
                qty: order.qty,
                original_qty: order.qty,
                filled_qty: 0,
                filled_value: Money::ZERO,
                owner: order.owner,
                seq: next_seq,
            });
            next_seq = next_seq.checked_add(1).expect("竞价fixture序号不能溢出");
        }
        market.restore_resting_orders(&restored, next_seq)?;
        Ok(previous)
    }

    /// 在真实book中放置下游测试所需的被动单，不推进市场 tick。
    pub(crate) fn seed_order_for_test(
        &mut self,
        account: AccountId,
        intent: Intent,
        events: &mut Vec<Event>,
    ) {
        self.seed_order_in_book_for_test(account, intent, events, false);
    }

    pub(crate) fn seed_auction_order_for_test(
        &mut self,
        account: AccountId,
        intent: Intent,
        events: &mut Vec<Event>,
    ) {
        self.seed_order_in_book_for_test(account, intent, events, true);
    }

    fn seed_order_in_book_for_test(
        &mut self,
        account: AccountId,
        intent: Intent,
        events: &mut Vec<Event>,
        auction: bool,
    ) {
        // Sol 整改注入通道（cfg(test) 分流）：runtime 驱动器在位时挂单
        // 权威在组/desk——经 D2 意图注入路由进 runtime 世界（写旧
        // session book 在 runtime 模式下不可见——裁决"book fixture
        // 分别适配"）。Sol 二审修复集 5：首步前（驱动器不在位）的注入
        // 走旧簿+构造期迁移（RuntimeDriver::adopt_session_resting_orders
        // ——免全局分流破坏旧管线 fixture 面）。事件面：runtime 模式的
        // 受理事件由下一 step 产出（seed 调用方的 events 缓冲不在此
        // 伪造就地事件——如实空）。
        #[cfg(test)]
        if self.runtime_driver.is_some() {
            let mut intents = vec![crate::session::ReceiptBearingIntent {
                owner: account,
                intent: intent.clone(),
                account_ordinal: 0,
                stock_ordinal: 0,
            }];
            let _ = &mut intents;
            let upper: Vec<i64> = {
                let driver = self
                    .runtime_driver
                    .as_ref()
                    .and_then(|cell| cell.lock().ok())
                    .expect("runtime 驱动器在位（上方已判）");
                driver
                    .world_public_views()
                    .iter()
                    .map(|v| v.daily_upper_limit)
                    .collect()
            };
            let driver = self
                .runtime_driver
                .as_mut()
                .and_then(|cell| cell.get_mut().ok())
                .expect("runtime 驱动器在位（上方已判）");
            driver
                .inject_player_intents(&intents, &upper)
                .expect("runtime 意图注入（seed_order 分流）");
            intents.clear();
            let _ = events;
            return;
        }
        match intent {
            Intent::PlaceLimit {
                code,
                side,
                price: LimitPrice::Fixed(price),
                qty,
            } => {
                let id = OrderId(self.state.next_order_id);
                self.state.next_order_id = self
                    .state
                    .next_order_id
                    .checked_add(1)
                    .expect("fixture order IDs");
                let seq = self.next_seq();
                if auction {
                    self.fixture_append_auction_orders(
                        code,
                        vec![AuctionOrderSnap {
                            owner: account,
                            side,
                            limit: price,
                            qty,
                            order_id: id.0,
                        }],
                    )
                    .expect("fixture 竞价挂入不得重复身份");
                } else {
                    let (last_price, best_bid, best_ask) = {
                        let market = self.state.markets.get(&code).expect("fixture stock exists");
                        (market.last_price(), market.best_bid(), market.best_ask())
                    };
                    if self.state.accounts[&account].kind() != AccountKind::Player {
                        let working = self.state.markets[&code]
                            .resting_orders_for(account)
                            .into_iter()
                            .filter(|order| order.side == side)
                            .collect::<Vec<_>>();
                        for old in working {
                            self.state
                                .markets
                                .get_mut(&code)
                                .unwrap()
                                .cancel(old.id)
                                .unwrap();
                            self.remove_npc_order_lifecycle(account, &code, old.id);
                            events.push(Event::OrderCanceled {
                                seq: self.next_seq(),
                                account,
                                code,
                                id: old.id,
                                remaining_qty: old.qty,
                            });
                        }
                    }
                    let order = Order {
                        id,
                        side,
                        price,
                        qty,
                        original_qty: qty,
                        filled_qty: 0,
                        filled_value: Money::ZERO,
                        owner: account,
                        seq,
                    };
                    let result = self
                        .state
                        .markets
                        .get_mut(&code)
                        .expect("fixture stock exists")
                        .place(order)
                        .expect("fixture passive limit order is valid");
                    assert!(
                        result.trades.is_empty(),
                        "fixture orders must not match on insertion"
                    );
                    if let Some(resting) = result.resting {
                        self.register_npc_order_lifecycle_at_quote(
                            account, &code, &resting, last_price, best_bid, best_ask,
                        );
                    }
                }
                events.push(Event::OrderAccepted {
                    seq,
                    account,
                    code,
                    id,
                    side,
                    price,
                    remaining_qty: qty,
                });
            }
            Intent::PlaceLimit { price, .. } => {
                panic!("fixture order must have a fixed price, got {price:?}")
            }
            Intent::Cancel { code, id } => {
                if !auction {
                    let order = self
                        .state
                        .markets
                        .get_mut(&code)
                        .expect("fixture stock exists")
                        .cancel(id)
                        .expect("fixture cancellation succeeds");
                    self.remove_npc_order_lifecycle(account, &code, id);
                    self.record_parent_order_canceled(account, &code, id)
                        .expect("fixture plan cancellation succeeds");
                    events.push(Event::OrderCanceled {
                        seq: self.next_seq(),
                        account,
                        code,
                        id,
                        remaining_qty: order.qty,
                    });
                } else {
                    let order = self
                        .state
                        .markets
                        .get_mut(&code)
                        .expect("fixture stock exists")
                        .cancel(id)
                        .expect("fixture auction order exists");
                    events.push(Event::OrderCanceled {
                        seq: self.next_seq(),
                        account,
                        code,
                        id,
                        remaining_qty: order.qty,
                    });
                }
            }
            Intent::PlaceMarket { .. } => panic!("fixtures seed passive limit orders only"),
        }
        self.state.envelope_ledger = crate::session::pipeline::EnvelopeLedger::new(
            self.state.next_receipt_base,
            self.project_live_envelopes()
                .expect("fixture live envelopes are valid"),
        )
        .expect("fixture ledger is valid");
    }
}

#[cfg(test)]
/// B2 件 4：保留历史快照链（session 编排面——交易日冻结/休市补条目/
/// save-restore roundtrip）。
#[cfg(test)]
/// B2 复核阻断 1 回归：安装失败回滚后重试——当日分钟K桶零 ghost
/// （泄漏的镜像会经 from_session 重建播回 desk 与重试成交合并）。
#[cfg(test)]
mod bars_rollback_tests;

/// B2 件 5：查询契约测试（对照 18725d07 session 级契约——五态/分页
/// 游标/history_reads 副作用/个人分页快照）。
#[cfg(test)]
mod b2_query_contract_tests;

/// B2 件 5：个人成交确认累积（receipt_id=trade_seq*2+leg 派生——对照
/// 18725d07 旧收据语义：Continue 恰一次、Abort 零泄漏、恢复续号）。
#[cfg(test)]
mod personal_receipt_tests;

#[cfg(test)]
mod serial_b2_surface_tests;

#[cfg(test)]
mod retained_snapshot_tests;

#[cfg(test)]
mod npc_working_quote_tests;

#[cfg(test)]
mod strategy_mode_tests;

mod committable_state;

#[cfg(test)]
mod committable_state_tests;

mod desk_book_mirror;
pub use desk_book_mirror::DeskBookMirror;

#[cfg(test)]
mod company_source_runtime_tests;

#[cfg(all(test, libos_native))]
mod calendar_nonzero_plan_parity_tests;
