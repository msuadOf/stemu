//! 编排信念机构账户的混合分析、方向迟滞与个人计划生命周期。
//!
//! 链条（每次 accepted 注意力触发，各账户的根观察可并行执行）：
//!
//! 1. **候选集**：持仓 ∪ 已有信念条目 ∪ 本次个体发现
//!    （[`NpcAttentionState::sample_discovery_stock`] 使用个体注意力随机流；
//!    发现接受时写入 [`PersonalWatchlist`]）。
//! 2. **本人信息**：对候选发行人调用 `information::discovery_candidates`
//!    （公共曝光面），未获知的公布经 `record_acquisition` 显式登记（新曝光
//!    ≠ 已读；未登记的公布对信念结构性不可读——「unpublished mutation ⇒
//!    同个人决策」的验收由此保证）。
//! 3. **信念更新**：新获知的**年报**触发 `BeliefCause::NewMaterial`（λ 修订 +
//!    按新事实重估）；既有预期到期触发 `HorizonExpired`。估值纯属个人：
//!    每股区间 = 归母整体估计 / 已发行总股本（个人估值的单位约束——绝不把整体权益
//!    量纲与市场报价直接比较）。
//! 4. **混合分析与方向迟滞 聚合**：五路信号（基本面/趋势/量价/技术/成本经历）按账户
//!    `AnalysisProfile` 权重混合（`plans::blend_candidate`）。机构经历事实独立
//!    保存；成本经历按个人参数形成候选，不直接生成订单或统一止损。
//!    基本面方法不可用 ⇒ 该路 `Unavailable` ⇒ 不开/不反向修订方向性计划
//!    （Watch/InsufficientInformation）。
//! 5. **持续计划**：方向 = 综合分符号；目标股数经
//!    `target_position_weight_bp` + `target_share_quantity`（A 股 100 股整手）
//!    换算；既有计划按复核阈值修订，方向翻转必须跨过 ±2000bp 迟滞门槛
//!    （`reverse_crosses_threshold`）。
//! 6. **预算**：`plans::allocate_soft_budgets` 在账户权威现金上做软预算
//!    （风险减仓→既有计划→新机会排序）。
//! 7. **紧迫度与报价**：`assess_urgency` + `decide_quote`（受保护限价取
//!    个人每股区间的乐观/悲观端；无估值时退到涨跌停带边界）。
//! 8. **执行**：计划动作作为带身份的请求进入本轮 AccountValidation/stock_processing；只有真实成交
//!    推进 `filled_qty`。账户级分配仍可能等待本账户其他股票的待反馈命令。
//!
//! 链内没有独立 RNG；交易请求的优先关系由实际资源冲突和订单簿决定。

use super::*;

use crate::compute::parallel::*;
use crate::information::{NpcObservationContext, PublicationId};
#[cfg(test)]
use crate::observation::{build_technical_observation, TechnicalDailyInput};
use crate::observation::{build_technical_observation_from_recent_trades, TechnicalObservation};
use crate::plans::allocate_child_quote_budgets;
#[cfg(test)]
use crate::plans::{allocate_soft_budgets, UrgencyPolicy};
use crate::plans::{
    assess_recovery, assess_urgency, blend_candidate, decide_quote, reverse_crosses_threshold,
    ActiveQuote, AllocationClass, AllocationExperience, AllocationFunds, AllocationRequest,
    AllocationResult, BookTop, CandidateAssessment, CandidateError, CandidateSignals,
    OpinionSource, PatienceStyle, PauseAssessment, PlanBook, PlanEvent, PlanId, PlanOpen,
    PlanOpinion, PlanRevision, PlanStatus, PlanTarget, QuoteDecisionInputs, RecoveryAssessment,
    RecoveryInputs, ResumeReason, RevisionReason, SignalContribution, SignalUnavailableReason,
    TerminationReason, TradingPlan, Urgency, UrgencyInputs,
};
use crate::session::plan_chain_candidates::PlanChainOperationBatch;
use crate::strategy::{BeliefBook, BeliefCause, BeliefInputs, PerShareRange, ValuationOutcome};
mod income;
mod lifecycle;
pub(in crate::session) mod personal_state;
mod quote;
pub(crate) mod retail_analysis;
mod roots;
mod urgency;
pub(crate) use personal_state::PlanPersonalState;
// D3a-2c 件4：开仓派生共享函数（lifecycle 提取——组线程消费同源）。
pub(crate) use lifecycle::PlanLifecycleReview;
pub(crate) use lifecycle::PlanReviewHost;
pub(crate) use lifecycle::{open_position_action, OpenPositionAssessment, OpenPositionPolicy};
pub(crate) use roots::{InstitutionDecisionRoot, RootReadContext};

/// 同批账户 root 使用同一市场、路径、技术、时刻与曝光观察。
pub(crate) struct DecisionChainObservation {
    pub(crate) market: MarketView,
    pub(crate) paths: BTreeMap<StockId, crate::observation::PricePathObservation>,
    pub(crate) technical: BTreeMap<StockId, TechnicalObservation>,
    pub(crate) now: crate::calendar::CivilInstant,
    pub(crate) exposed: BTreeSet<StockId>,
}

impl DecisionChainObservation {
    fn capture_for_roots(session: &GameSession, market: MarketView) -> Result<Self, StepFatal> {
        Self::capture_for_roots_on(&session.read_view(), market)
    }

    /// 读视图版本（queue 链转换目标形态）；T1·两阶段：queue 共享输入捕获
    /// 复用（协调线程捕获一次，账户任务共享只读借用）。
    pub(in crate::session) fn capture_for_roots_on(
        view: &crate::session::pipeline::npc_split::SessionReadView,
        market: MarketView,
    ) -> Result<Self, StepFatal> {
        let now = view.observation_civil_instant();
        Ok(Self {
            market,
            paths: crate::session::views::market_price_path_observations_on(view).map_err(
                |error| StepFatal::InvariantViolation {
                    description: error.to_string(),
                    location: "decision_chain::capture_decision_chain_roots_with_market".to_owned(),
                },
            )?,
            technical: Self::build_technical_on(view)?,
            now,
            exposed: Self::exposed_stocks_on(view, now),
        })
    }
    fn build_technical(
        session: &GameSession,
    ) -> Result<BTreeMap<StockId, TechnicalObservation>, StepFatal> {
        Self::build_technical_on(&session.read_view())
    }

    /// 读视图版本（与 build_technical 逐行同源）。
    fn build_technical_on(
        view: &crate::session::pipeline::npc_split::SessionReadView,
    ) -> Result<BTreeMap<StockId, TechnicalObservation>, StepFatal> {
        let stocks = view.candle_book.histories().iter().collect::<Vec<_>>();
        let prepared = view.compute.parallel(|| {
            stocks
                .into_par_iter()
                .map(|(code, candles)| {
                    view.compute.record(crate::compute::ComputeWork::Analyse);
                    let invariant = |description: String| StepFatal::InvariantViolation {
                        description,
                        location: "decision_chain::build_chain_technical_observations".to_owned(),
                    };
                    let observation = (|| {
                        u32::try_from(candles.len()).map_err(|_| {
                            invariant(format!("daily candle count exceeds u32 for {code:?}"))
                        })?;
                        let bars: Vec<crate::strategy::TechnicalDailyBar> = candles
                            .recent_traded()
                            .iter()
                            .map(|candle| crate::strategy::TechnicalDailyBar {
                                high: candle.high,
                                low: candle.low,
                                close: candle.close,
                            })
                            .collect();
                        Ok(build_technical_observation_from_recent_trades(
                            &bars,
                            candles.traded_count(),
                        ))
                    })();
                    (*code, observation)
                })
                .collect::<Vec<_>>()
        });
        // 股票任务完成顺序可不同；仍按 StockId 选择首个错误并构造规范结果 map。
        prepared
            .into_iter()
            .map(|(code, result)| Ok((code, result?)))
            .collect()
    }
    fn exposed_stocks_on(
        view: &crate::session::pipeline::npc_split::SessionReadView,
        now: crate::calendar::CivilInstant,
    ) -> BTreeSet<StockId> {
        exposed_stocks_shared(view.library, &view.company_facts, now)
    }
}

struct CandidateObservations<'a> {
    stock: &'a StockView,
    price_path: Option<&'a crate::observation::PricePathObservation>,
    technical: Option<&'a TechnicalObservation>,
}

fn apply_institution_experience_feedback(
    belief: &mut BeliefBook,
    anchors: &BTreeMap<StockId, crate::observation::information_clock::InformationTradingAnchor>,
) {
    let experience = belief.experience().clone();
    apply_personal_experience_feedback(belief, &experience, anchors)
        .unwrap_or_else(|error| panic!("institution experience confidence failed: {error}"));
}

fn apply_personal_experience_feedback(
    belief: &mut BeliefBook,
    experience: &crate::RetailExperienceState,
    anchors: &BTreeMap<StockId, crate::observation::information_clock::InformationTradingAnchor>,
) -> Result<(), crate::strategy::BeliefError> {
    belief.validate_information_anchors(|stock| anchors.get(&stock).copied())?;
    let feedback = &experience.feedback;
    let mut cursor = belief.feedback_cursor;
    if cursor.failures > feedback.failure_events.len() || cursor.exits > feedback.exit_records.len()
    {
        cursor = Default::default();
    }
    let failures = feedback
        .failure_events
        .iter_rev()
        .take(feedback.failure_events.len() - cursor.failures)
        .filter_map(|event| {
            event
                .order_id
                .map(|order| (event.moment, event.code, OrderId(order), false))
        });
    let profits = feedback
        .exit_records
        .iter_rev()
        .take(feedback.exit_records.len() - cursor.exits)
        .filter(|exit| exit.realized_profit)
        .filter_map(|exit| {
            exit.order_id
                .map(|order| (exit.moment, exit.code, OrderId(order), true))
        });
    let mut events: Vec<_> = failures
        .chain(profits)
        .filter(|(_, code, order, _)| {
            belief
                .entry(code)
                .is_some_and(|entry| !entry.applied_experience_orders.contains(&order.0))
        })
        .collect();
    events.sort_by_key(|(moment, _, order, _)| {
        (
            moment.civil_date,
            moment.market_minute,
            moment.trading_day,
            *order,
        )
    });
    for (_, code, order, profitable) in events {
        if belief
            .entry(&code)
            .is_some_and(|entry| !entry.applied_experience_orders.contains(&order.0))
        {
            let cause = if profitable {
                BeliefCause::ProfitableExit { order }
            } else {
                BeliefCause::ExperienceFailure { order }
            };
            belief.apply_experience(
                &code,
                cause,
                order,
                if profitable { 500 } else { -1_000 },
                *anchors.get(&code).ok_or(
                    crate::strategy::BeliefError::MissingInformationAnchor { stock: code },
                )?,
            )?;
        }
    }
    belief.feedback_cursor.failures = feedback.failure_events.len();
    belief.feedback_cursor.exits = feedback.exit_records.len();
    Ok(())
}

#[cfg(feature = "simulation-diagnostics")]
pub(crate) struct PlanRootDiagnostics {
    facts: Vec<crate::diagnostics::causal::CausalFactKind>,
    reports: Vec<(StockId, PublicationId)>,
    candidates: BTreeSet<StockId>,
}

#[cfg(feature = "simulation-diagnostics")]
impl PlanRootDiagnostics {
    pub(crate) fn take_runtime_facts(&mut self) -> Vec<crate::diagnostics::causal::CausalFactKind> {
        std::mem::take(&mut self.facts)
    }

    /// 仅消费当次真实 observe；不从 Session 的旧个人态补报告或方法。
    pub(crate) fn into_runtime_trace(
        self,
        account: AccountId,
        tick: u64,
        belief: &BeliefBook,
        plan_ids: Vec<PlanId>,
        plan_changes: Vec<String>,
        budget_constraints: Vec<String>,
    ) -> crate::diagnostics::NpcDecisionTraceRecord {
        let expectation_method = self
            .candidates
            .iter()
            .find_map(|code| belief.entry(code))
            .and_then(|entry| entry.method)
            .map(|method| format!("{method:?}"));
        let mut reports: BTreeSet<_> = self
            .reports
            .iter()
            .map(|(_, report)| report.value().to_string())
            .collect();
        for code in &self.candidates {
            if let Some(entry) = belief.entry(code) {
                reports.extend(
                    entry
                        .used_report_ids
                        .iter()
                        .map(|id| id.value().to_string()),
                );
            }
        }
        crate::diagnostics::NpcDecisionTraceRecord {
            account,
            tick,
            source_report_ids: reports.into_iter().collect(),
            expectation_method,
            plan_ids,
            plan_changes,
            budget_constraints,
            order_ids: Vec::new(),
            codes: self.candidates.into_iter().collect(),
        }
    }
}

#[cfg(not(feature = "simulation-diagnostics"))]
pub(crate) struct PlanRootDiagnostics;

/// FNV-1a(tag + account id) → 与 seed 混合的独立流种子（分析档案/信念假设等
/// per-NPC 一次性抽样专用；绝不与 self.state.rng 或注意力流共用）。
pub(crate) fn derived_stream(seed: u64, tag: &str, id: AccountId) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in tag.bytes().chain(id.0.to_le_bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    seed ^ hash
}

/// 公告曝光新鲜度窗口（自然日）：公布日落在本窗口内的股票获得发现权重
/// 公告发现加成（版本化游戏假设；消费 ANNOUNCEMENT_BOOST）。
const EXPOSURE_FRESHNESS_DAYS: u32 = 2;

/// 曝光股票集合（Sol 中点整改 5 提取共享：session 读视图与组线程
/// DecisionChainObservation 组装同一函数——发现权重的披露曝光面
/// 不得分叉）。输入：公开库、同源数值发行人事实、观察时刻。
pub(crate) fn exposed_stocks_shared(
    library: &std::sync::Arc<crate::information::PublicLibrary>,
    company_facts: &crate::company::CompanyReadFacts,
    now: crate::calendar::CivilInstant,
) -> BTreeSet<StockId> {
    let mut threshold = now.date();
    for _ in 0..EXPOSURE_FRESHNESS_DAYS {
        threshold = threshold
            .prev()
            .expect("runtime window stays above the civil floor");
    }
    let mut exposed = BTreeSet::new();
    for (id, company) in company_facts.issuers() {
        let fresh = library
            .reports_for_company(company, now)
            .iter()
            .any(|report| report.published_at.date() >= threshold)
            || library
                .announcements_for_company(company, now)
                .iter()
                .any(|announcement| announcement.published_at.date() >= threshold);
        if fresh {
            exposed.insert(*id);
        }
    }
    exposed
}

/// 决策链只读诊断（验收测试面）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DecisionChainDiagnostics {
    pub plan_count: usize,
    pub plans_per_stock: BTreeMap<StockId, usize>,
    pub belief_accounts: usize,
    pub acquired_publications: usize,
    pub library_publications: usize,
    pub available_valuation_entries: BTreeMap<StockId, usize>,
}

/// 信念条目概览（诊断/测试面）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BeliefDebugSummary {
    pub method: Option<String>,
    #[serde(serialize_with = "crate::money::cents_decimal::serialize")]
    pub per_share_pessimistic_cents: i64,
    #[serde(serialize_with = "crate::money::cents_decimal::serialize")]
    pub per_share_optimistic_cents: i64,
    pub confidence_bp: u16,
    pub unavailable_reason: Option<String>,
}

/// f64 收益率 → 整数 bp（None 透传）。D3b 件 4 起组线程复评共用
///（session/组两侧价格路径→紧迫度输入的字段等式，不得分叉）。
pub(crate) fn ratio_to_bp(ratio: Option<f64>) -> Option<i32> {
    ratio.map(|value| (value * 10_000.0).round() as i32)
}

/// 方向目标 → 净变动股数。买入按整手向下取整（不足一手无动作）；卖出
/// 允许零股（路由守卫按 A 股零股规则校验）。无净变动 ⇒ None。
/// 报价决策输入（D3a-3 件4b 提取共享：session `generate_next_plan_quote`
/// 与组线程首子单报价组装同一结构——字段不得分叉）。
pub(crate) struct PlanQuoteInputs<'a> {
    pub account: AccountId,
    pub plan: &'a TradingPlan,
    pub price: Money,
    pub best_bid: Option<Money>,
    pub best_ask: Option<Money>,
    pub phase: TradingPhase,
    pub band_up: Money,
    pub band_down: Money,
    pub legal_bound: Money,
    pub apply_price_cage: bool,
    pub per_share: Option<&'a crate::strategy::PerShareRange>,
    pub urgency: Urgency,
    pub deadline_only: bool,
    pub pause: PauseAssessment,
    pub remaining: u64,
    pub order_size: u64,
    pub lot: u32,
    pub max_order_qty: u32,
    pub sellable: u64,
    pub active_child: Option<ActiveQuote>,
    pub cancellable_now: bool,
    pub tick_size: Money,
    pub allocation_cash: Money,
    pub config: &'a crate::config::GameConfig,
}

/// 报价决策共享核心（D3a-3 件4b）：book_top 组装（含竞价回退）→
/// protection_limit（个人每股区间 ∩ 合法界）→ 可路由数量 → decide_quote
/// → 买入 affordable 复核。`None`=无子单（desired_qty 为零）。
pub(crate) fn decide_plan_quote(
    inputs: PlanQuoteInputs<'_>,
) -> Option<crate::plans::QuoteDecision> {
    let PlanQuoteInputs {
        account,
        plan,
        price,
        best_bid,
        best_ask,
        phase,
        band_up,
        band_down,
        legal_bound,
        apply_price_cage,
        per_share,
        urgency,
        deadline_only,
        pause,
        remaining,
        order_size,
        lot,
        max_order_qty,
        sellable,
        active_child,
        cancellable_now,
        tick_size,
        allocation_cash,
        config,
    } = inputs;
    let mut book_top = BookTop { best_bid, best_ask };
    if book_top.best_bid.is_none()
        && book_top.best_ask.is_none()
        && matches!(
            phase,
            TradingPhase::CallAuction | TradingPhase::ClosingAuction
        )
    {
        // 仅供本计划选择限价，绝不发布到市场。开盘时按信号强度让出一部分
        // 复核前可接受的价格变化，收盘沿用最新成交。个人估值保护仍由 decide_quote 执行。
        let reference = if phase == TradingPhase::CallAuction {
            let conviction = f64::from(plan.opinion().signal_score_bp) / 10_000.0;
            let review_move = f64::from(plan.review().min_price_change_bp) / 10_000.0;
            let offset = price
                .apply_rate(conviction * review_move)
                .expect("计划开盘偏移折算为分");
            Money::from_cents(price.cents().saturating_add(offset.cents()))
                .clamp(band_down, band_up)
        } else {
            price
        };
        book_top.best_bid = Some(reference);
        book_top.best_ask = Some(reference);
    } else if phase == TradingPhase::Continuous
        && (book_top.best_bid.is_none() != book_top.best_ask.is_none())
    {
        // 连续竞价单边盘口被扫空时，为缺失侧构造仅用于本计划的内部参考锚，
        // 避免耐心/普通机构因 IncompleteBook 集体撤单观望导致买盘或卖盘长期真空。
        let tick_cents = tick_size.cents().max(1);
        if book_top.best_bid.is_none()
            && book_top
                .best_ask
                .is_some_and(|ask| ask > band_down)
        {
            let ask_anchor = book_top
                .best_ask
                .map(|ask| Money::from_cents(ask.cents().saturating_sub(tick_cents)))
                .unwrap_or(price);
            book_top.best_bid = Some(ask_anchor.min(price).clamp(band_down, band_up));
        }
        if book_top.best_ask.is_none()
            && book_top
                .best_bid
                .is_some_and(|bid| bid < band_up)
        {
            let bid_anchor = book_top
                .best_bid
                .map(|bid| Money::from_cents(bid.cents().saturating_add(tick_cents)))
                .unwrap_or(price);
            book_top.best_ask = Some(bid_anchor.max(price).clamp(band_down, band_up));
        }
    }
    // 连续竞价封死涨跌停时：对手盘完全为空且同侧封死在涨跌停价，机构不因 Urgent
    // 强行砸涨停封单（卖飞）或接跌停飞刀，而是退回 Normal 观望等待开板或次日溢价/低开。
    let effective_urgency = if phase == TradingPhase::Continuous
        && urgency == Urgency::Urgent
        && ((plan.direction() == Side::Sell && best_ask.is_none() && best_bid == Some(band_up))
            || (plan.direction() == Side::Buy
                && best_bid.is_none()
                && best_ask == Some(band_down)))
    {
        Urgency::Normal
    } else {
        urgency
    };
    let cage_bound = apply_price_cage.then_some(legal_bound);
    let protection_limit = match plan.direction() {
        Side::Buy => per_share.map_or(legal_bound, |range| range.optimistic.min(legal_bound)),
        Side::Sell => per_share.map_or(legal_bound, |range| range.pessimistic.max(legal_bound)),
    };
    // 游戏假设：普通减仓不愿仅因买一远离卖一就支付过大的价差。
    // 以观察价和卖一较低者估计等待价值，按计划信心让出复核幅度的一部分。
    // 双边整体下移时跟随卖一，保留至少一个报价单位的让价空间。
    let protection_limit = match (phase, urgency, plan.direction(), best_bid, best_ask) {
        (TradingPhase::Continuous, Urgency::Normal, Side::Sell, Some(bid), Some(ask))
            if bid < ask && tick_size > Money::ZERO =>
        {
            let anchor = i128::from(price.min(ask).cents());
            let tick = i128::from(tick_size.cents());
            let ticks = anchor * i128::from(plan.review().min_price_change_bp)
                * i128::from(plan.confidence_bp())
                / 100_000_000
                / tick;
            let floor = ((anchor + tick - 1) / tick - ticks.max(1)).max(0) * tick;
            protection_limit.max(Money::from_cents(floor as i64))
        }
        _ => protection_limit,
    };
    // 跨日计划仅因临期而着急时，按本次真实可见的对手一档报价。对手缺席时，
    // 只肯在本人观察价及保护范围内等待，不能把上面补出的内部参考档当作真实深度。
    // 仍按 Urgent 决定子单数量。报价到达市场之前，原有对手可能已成交或撤单。
    let protection_limit = if effective_urgency == Urgency::Urgent
        && deadline_only
        && plan.horizon_trading_days() > 1
    {
        match plan.direction() {
            Side::Buy => protection_limit.min(best_ask.unwrap_or(price)),
            Side::Sell => protection_limit.max(best_bid.unwrap_or(price)),
        }
    } else {
        protection_limit
    };
    let desired_qty = match plan.direction() {
        Side::Buy => {
            next_routable_buy_qty_for_urgency(
                remaining,
                order_size,
                effective_urgency,
                lot,
                max_order_qty,
            )
            .unwrap_or_default()
        }
        Side::Sell => next_routable_sell_qty_for_urgency(
            remaining,
            sellable,
            order_size,
            effective_urgency,
            lot,
            max_order_qty,
        )
        .unwrap_or_default(),
    };
    if desired_qty == 0 {
        return None;
    }
    let mut quote_inputs = QuoteDecisionInputs {
        side: plan.direction(),
        urgency: effective_urgency,
        pause,
        book: book_top,
        protection_limit,
        band_down,
        band_up,
        tick: tick_size,
        cage_bound,
        desired_qty,
        lot_size: lot,
        max_order_qty: u64::from(max_order_qty),
        available_sell_qty: sellable,
        active_order: active_child,
        cancellable_now,
    };
    let mut decision = decide_quote(&quote_inputs)
        .unwrap_or_else(|error| panic!("quote decision failed for {account:?}: {error}"));
    if plan.direction() == Side::Buy {
        if let crate::plans::QuoteAction::Submit { price, qty }
        | crate::plans::QuoteAction::Replace { price, qty, .. } = decision.action
        {
            match crate::strategy::affordable_buy_qty(qty, price, allocation_cash, config) {
                Some(funded_qty) => {
                    quote_inputs.desired_qty = funded_qty;
                    decision = decide_quote(&quote_inputs).unwrap_or_else(|error| {
                        panic!("funded quote decision failed for {account:?}: {error}")
                    });
                }
                None => {
                    decision = crate::plans::QuoteDecision {
                        action: match active_child {
                            Some(active) => crate::plans::QuoteAction::Keep {
                                order_id: active.order_id,
                            },
                            None => crate::plans::QuoteAction::Wait,
                        },
                        reason: crate::plans::QuoteReason::InsufficientBudget,
                    };
                }
            }
        }
    }
    Some(decision)
}

/// D3b 件 4：session 宿主（PlanReviewHost 的会话实现——全部委托
/// 既有方法，行为不变）。
struct SessionReviewHost<'a> {
    session: &'a GameSession,
    account: AccountId,
}

impl lifecycle::PlanReviewHost for SessionReviewHost<'_> {
    fn urgency_at_view(
        &self,
        plan: &TradingPlan,
        return_30min_bp: Option<i32>,
        return_1min_bp: Option<i32>,
    ) -> (
        crate::plans::UrgencyAssessment,
        crate::plans::urgency::risk::RiskUrgencyAssessment,
    ) {
        self.session.plan_execution_urgency_at_view(
            plan,
            return_30min_bp,
            return_1min_bp,
            &self.session.build_market_view(),
        )
    }
    fn review_facts(&self, account: AccountId, code: &StockId) -> (Money, u32) {
        self.session
            .plan_review_facts(account, code, &self.session.build_market_view())
    }
    fn review_resources(
        &self,
        account: AccountId,
        code: &StockId,
    ) -> crate::plans::ReviewResources {
        self.session.plan_review_resources(account, code)
    }
    fn child_cancellable_now(&self) -> bool {
        self.session.plan_child_is_cancellable_now()
    }
    fn initial_urgency(&self, direction: Side, confidence_bp: u32, horizon: u32) -> Urgency {
        self.session
            .initial_plan_urgency(self.account, direction, confidence_bp, horizon)
    }
    fn minute_closes(&self, code: &StockId) -> &[crate::observation::MarketMinuteClose] {
        self.session
            .state
            .market_minute_closes
            .get(code)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
    fn belief_style(&self) -> Option<crate::strategy::InstitutionStyle> {
        self.session.belief_style(self.account)
    }
    fn phase_continuous(&self) -> bool {
        self.session.phase() == TradingPhase::Continuous
    }
    fn urgency_policy(&self) -> &crate::plans::UrgencyPolicy {
        &self.session.state.urgency_policy
    }
    fn institution_behavior(
        &self,
        belief: &crate::strategy::BeliefBook,
        code: &StockId,
        paused: Option<crate::plans::PauseReason>,
    ) -> super::institutional_behavior::InstitutionBehavior {
        self.session.institution_behavior(
            self.account,
            belief,
            code,
            &self.session.build_market_view(),
            paused,
        )
    }
    fn max_holdable_shares(&self, code: &StockId) -> u64 {
        let (_, spec) = self
            .session
            .state
            .company_spec_of_stock(*code)
            .unwrap_or_else(|error| panic!("策略发行人股本读取失败：{error}"));
        let issued_shares = spec.issued_shares;
        issued_shares.min(u64::from(u32::MAX))
    }
}

pub(crate) fn desired_delta_shares(
    direction: Side,
    target_qty: u64,
    held_qty: u64,
    lot: u32,
) -> Option<u64> {
    let lot_u64 = u64::from(lot.max(1));
    let delta = match direction {
        Side::Buy => target_qty.saturating_sub(held_qty),
        Side::Sell => held_qty.saturating_sub(target_qty),
    };
    let delta = match direction {
        Side::Buy => delta - delta % lot_u64,
        Side::Sell => delta,
    };
    (delta > 0).then_some(delta)
}

fn root_candidate_codes(
    account: AccountId,
    held: &BTreeSet<StockId>,
    watchlist: &crate::experience::PersonalWatchlist,
    plans: &PlanBook,
    discovered: Option<StockId>,
) -> BTreeSet<StockId> {
    let mut candidates = held.clone();
    candidates.extend(watchlist.stocks.keys().cloned());
    candidates.extend(plans.active_investor_codes(account).cloned());
    candidates.extend(discovered);
    candidates
}

#[cfg(feature = "simulation-diagnostics")]
pub(crate) fn plan_trace_states(account: AccountId, plans: &PlanBook) -> BTreeMap<PlanId, String> {
    plans
        .active_investor_plan_ids_for_account(account)
        .into_iter()
        .map(|plan_id| {
            let plan = plans.plan(plan_id).expect("active diagnostic plan exists");
            (plan_id, plan_trace_state(plan))
        })
        .collect()
}

#[cfg(feature = "simulation-diagnostics")]
pub(crate) fn plan_trace_state(plan: &TradingPlan) -> String {
    format!(
        "{:?}/v{}/{:?}/{}/{:?}/{:?}/{:?}",
        plan.status(),
        plan.version(),
        plan.target(),
        plan.filled_qty(),
        plan.active_child_order_id(),
        plan.urgency(),
        plan.opinion()
    )
}

/// 生命周期决策在调用方应用前不写 PlanBook；当前调用方立即应用。
/// 这些动作不携带状态 version。未来若跨越 AccountValidation/StockProcessing 边界，
/// 必须重新观察当前事实并再次收集。
pub(crate) enum PlanLifecycleAction {
    ExecutionState {
        plan_id: PlanId,
        event: PlanEvent,
    },
    Terminate {
        plan_id: PlanId,
        code: StockId,
        child_order_id: Option<OrderId>,
        reason: TerminationReason,
        trading_day: u64,
    },
    Observe {
        plan_id: PlanId,
        trading_day: u64,
    },
    Revise {
        plan_id: PlanId,
        revision: PlanRevision,
    },
    Restructure {
        account: AccountId,
        plan_id: PlanId,
        code: StockId,
        child_order_id: Option<OrderId>,
        terminating: bool,
        revision: PlanRevision,
    },
    Create {
        open: PlanOpen,
    },
}

pub(in crate::session) fn apply_plan_lifecycle_actions(
    actions: Vec<PlanLifecycleAction>,
    session: &GameSession,
    market: &MarketView,
    plans: &mut PlanBook,
    operations: &mut PlanChainOperationBatch,
) {
    for action in actions {
        let existing = match &action {
            PlanLifecycleAction::ExecutionState { plan_id, .. }
            | PlanLifecycleAction::Terminate { plan_id, .. }
            | PlanLifecycleAction::Observe { plan_id, .. }
            | PlanLifecycleAction::Revise { plan_id, .. }
            | PlanLifecycleAction::Restructure { plan_id, .. } => Some(*plan_id),
            PlanLifecycleAction::Create { .. } => None,
        };
        if let Some(plan_id) = existing {
            let plan = plans
                .plan(plan_id)
                .expect("lifecycle action must name a plan");
            let (price, acquired) = session.plan_review_facts(plan.account(), plan.code(), market);
            let resources = session.plan_review_resources(plan.account(), plan.code());
            plans
                .record_review(
                    plan_id,
                    session
                        .stock_calendar_day(*plan.code())
                        .expect("复审本股 Calendar 合法")
                        .expect("closed 证券不得复审"),
                    price,
                    acquired,
                )
                .unwrap_or_else(|error| panic!("plan review failed for {plan_id:?}: {error}"));
            plans
                .record_resource_review(plan_id, resources)
                .unwrap_or_else(|error| {
                    panic!("plan resource review failed for {plan_id:?}: {error}")
                });
        }
        match action {
            PlanLifecycleAction::Terminate {
                plan_id,
                child_order_id,
                reason,
                trading_day,
                ..
            } => {
                operations.push_termination(plan_id, child_order_id, reason, trading_day);
            }
            PlanLifecycleAction::ExecutionState { plan_id, event } => {
                let account = plans
                    .plan(plan_id)
                    .expect("execution state plan exists")
                    .account();
                let paused = matches!(event, PlanEvent::Paused { .. });
                plans.apply(plan_id, event).unwrap_or_else(|error| {
                    panic!("execution state failed for {plan_id:?}: {error}")
                });
                if paused {
                    operations.push_account_execution(account, market.clone());
                }
            }
            PlanLifecycleAction::Observe {
                plan_id,
                trading_day,
            } => {
                GameSession::observe_plan(plans, plan_id, trading_day);
            }
            PlanLifecycleAction::Revise { plan_id, revision } => {
                plans
                    .apply(plan_id, PlanEvent::Revised { revision })
                    .unwrap_or_else(|error| {
                        panic!("plan revision failed for {plan_id:?}: {error}")
                    });
            }
            PlanLifecycleAction::Restructure {
                account,
                plan_id,
                code,
                child_order_id,
                terminating,
                revision,
            } => operations.push_restructure(
                account,
                plan_id,
                code,
                child_order_id,
                terminating,
                revision,
            ),
            PlanLifecycleAction::Create { open } => {
                let account = open.account;
                let code = open.code;
                let Some(stock_day) = session
                    .stock_calendar_day(code)
                    .expect("开仓本股 Calendar 合法")
                else {
                    continue;
                };
                let plan_id = plans.create(open).unwrap_or_else(|error| {
                    panic!("plan creation failed for {account:?} {code:?}: {error}")
                });
                let (price, acquired) = session.plan_review_facts(account, &code, market);
                let resources = session.plan_review_resources(account, &code);
                plans
                    .record_review(plan_id, stock_day, price, acquired)
                    .unwrap_or_else(|error| {
                        panic!("new plan review failed for {plan_id:?}: {error}")
                    });
                plans
                    .record_resource_review(plan_id, resources)
                    .unwrap_or_else(|error| {
                        panic!("new plan resource review failed for {plan_id:?}: {error}")
                    });
                let plan = plans.plan(plan_id).expect("newly created plan exists");
                let path = crate::observation::build_price_path_observation(
                    session
                        .state
                        .market_minute_closes
                        .get(&code)
                        .expect("new plan stock has minute history"),
                    &[],
                    None,
                )
                .expect("new plan public path is valid");
                let (assessment, _) = session.plan_execution_urgency_at_view(
                    plan,
                    ratio_to_bp(path.thirty_minute.return_ratio),
                    ratio_to_bp(path.one_minute.return_ratio),
                    market,
                );
                if let PauseAssessment::PauseAndRequestCancel(reason) = assessment.pause {
                    plans
                        .apply(
                            plan_id,
                            PlanEvent::Paused {
                                reason,
                                trading_day: stock_day,
                            },
                        )
                        .unwrap_or_else(|error| {
                            panic!("new institution plan pause failed: {error}")
                        });
                }
            }
        }
    }
}

impl GameSession {
    /// runtime 驱动器翻转面（D3b 件 1）：同拍成交后的个人记忆裁剪——
    /// 复用 session 语义原语（保护集=positions∪活跃计划股；组内 prune
    /// 在下一 Start 才落，同拍交付经此入口对齐旧管线时点）。
    pub fn runtime_prune_personal_memory(&mut self, account: AccountId) {
        // 无个人态的账户（玩家惯例位等）无裁剪面——跳过（不构成失败）。
        if !self.state.belief_participants.contains_key(&account) {
            return;
        }
        let plans = self.state.plans.clone();
        self.prune_plan_personal_memory(account, &plans);
    }

    pub(in crate::session) fn prune_plan_personal_memory(
        &mut self,
        account: AccountId,
        plans: &PlanBook,
    ) {
        let protected: BTreeSet<StockId> = self.state.accounts[&account]
            .positions()
            .keys()
            .cloned()
            .chain(plans.active_investor_codes(account).cloned())
            .collect();
        let participant = self
            .state
            .belief_participants
            .get(&account)
            .unwrap_or_else(|| {
                panic!("plan account {account:?} has no personal state for memory retention")
            });
        let unprotected = |codes: &mut dyn Iterator<Item = &StockId>| {
            codes
                .filter(|code| !protected.contains(*code))
                .take(crate::MAX_UNHELD_WATCHLIST_STOCKS + 1)
                .count()
        };
        if unprotected(&mut participant.watchlist().stocks.keys())
            <= crate::MAX_UNHELD_WATCHLIST_STOCKS
            && unprotected(&mut participant.price_memory().stocks.keys())
                <= crate::MAX_UNHELD_WATCHLIST_STOCKS
        {
            return;
        }
        let mut participant = self
            .state
            .belief_participants
            .remove(&account)
            .expect("checked personal state remains installed");
        participant.prune_memory(&protected);
        assert!(
            self.state
                .belief_participants
                .insert(account, participant)
                .is_none(),
            "personal memory owner was installed twice"
        );
    }

    pub(in crate::session) fn prune_all_personal_memories(&mut self) {
        let accounts: Vec<_> = self.state.belief_participants.keys().copied().collect();
        let plans = self.state.plans.clone();
        for account in accounts {
            self.prune_plan_personal_memory(account, &plans);
        }
    }

    fn plan_review_resources(
        &self,
        account: AccountId,
        code: &StockId,
    ) -> crate::plans::ReviewResources {
        let own = &self.state.accounts[&account];
        let position = own.positions().get(code);
        crate::plans::ReviewResources {
            cash: own.cash(),
            frozen_cash: self
                .reserved_cash_for_account(account)
                .unwrap_or_else(|error| panic!("personal review frozen cash failed: {error}")),
            held_qty: position.map_or(0, |holding| holding.qty()),
            t1_locked: position.map_or(0, |holding| holding.t1_locked()),
        }
    }

    /// 首次 StockProcessing operation 前捕获完整根域；batch 按需生产。
    /// 仅当私有 coordinator 访问该根时，才运行账户发现、生命周期与报价。
    #[cfg(test)]
    pub(in crate::session) fn capture_decision_chain_roots(
        &self,
        accepted_due_npc_ids: &[AccountId],
        snapshot: &crate::session::pipeline::DecisionSnapshot,
    ) -> Result<PlanChainOperationBatch, StepFatal> {
        let invariant = |description: String| StepFatal::InvariantViolation {
            description,
            location: "decision_chain::capture_decision_chain_roots".to_owned(),
        };
        if snapshot.tick() != self.state.tick
            || snapshot.market_minute() != self.current_market_minute()
            || snapshot.phase() != self.phase()
        {
            return Err(invariant(
                "计划链的 SealAllocationSnapshot 观察时钟与 tick 不一致".to_owned(),
            ));
        }
        // 用户已授权放宽：计划链根账户不要求按 ID 排序，只要求唯一不重复。
        let mut seen = std::collections::HashSet::new();
        if accepted_due_npc_ids
            .iter()
            .any(|account| !seen.insert(*account))
        {
            return Err(invariant(
                "plan-chain root accounts are not unique".to_owned(),
            ));
        }
        for id in accepted_due_npc_ids {
            snapshot
                .account(*id)
                .map_err(|error| invariant(error.to_string()))?;
        }
        self.capture_decision_chain_roots_with_market(accepted_due_npc_ids, || {
            snapshot.market().clone()
        })
    }

    pub(in crate::session) fn capture_ready_decision_chain_roots(
        &self,
        observed_accounts: &[AccountId],
    ) -> Result<PlanChainOperationBatch, StepFatal> {
        if observed_accounts.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(StepFatal::InvariantViolation {
                description: "observed NPC accounts are not unique".to_owned(),
                location: "decision_chain::capture_ready_decision_chain_roots".to_owned(),
            });
        }
        let mut ready = observed_accounts.iter().copied().collect::<BTreeSet<_>>();
        if self.is_open_review_tick() {
            ready.extend(self.state.accounts.iter().filter_map(|(id, account)| {
                account.strategy().and_then(|strategy| {
                    strategy
                        .belief_chain_params()
                        .and_then(|params| params.daily_plan_review.then_some(*id))
                })
            }));
        }
        for account in self.state.plans.active_investor_accounts() {
            if self.active_plan_requires_review(account) {
                ready.insert(account);
            }
        }
        let ready = ready.into_iter().collect::<Vec<_>>();
        self.capture_decision_chain_roots_with_market(&ready, || self.build_market_view())
    }

    fn plan_review_facts(
        &self,
        account: AccountId,
        code: &StockId,
        market: &MarketView,
    ) -> (crate::Money, u32) {
        let price = market
            .stocks
            .get(code)
            .unwrap_or_else(|| panic!("reviewed stock {code:?} has no market view"))
            .last_price;
        let acquired = self
            .state
            .issuer_of_stock(*code)
            .and_then(|company| {
                self.state
                    .belief_participants
                    .get(&account)
                    .map(|participant| participant.information())
                    .map(|known| known.company_acquired_count(&company))
            })
            .unwrap_or(0);
        (
            price,
            u32::try_from(acquired).expect("publication ids fit in u32"),
        )
    }

    fn active_plan_requires_review(&self, account: AccountId) -> bool {
        let Some(strategy) = self
            .state
            .accounts
            .get(&account)
            .and_then(|owner| owner.strategy())
        else {
            return false;
        };
        if strategy.belief_chain_params().is_none() {
            return false;
        }
        self.state
            .plans
            .active_investor_plan_ids_for_account(account)
            .into_iter()
            .any(|id| {
                let plan = self
                    .state
                    .plans
                    .plan(id)
                    .expect("active index must resolve");
                let Some(stock_day) = self
                    .stock_calendar_day(*plan.code())
                    .expect("复审调度本股 Calendar 合法")
                else {
                    return false;
                };
                if stock_day > plan.last_valid_trading_day() {
                    return false;
                }
                let Some(market) = self.state.markets.get(plan.code()) else {
                    return false;
                };
                let price = market.last_price();
                if plan.review().last_review_price.is_none_or(|baseline| {
                    (i128::from(price.cents()) - i128::from(baseline.cents())).abs() * 10_000
                        >= i128::from(baseline.cents())
                            * i128::from(plan.review().min_price_change_bp)
                }) {
                    return true;
                }
                let known = self
                    .state
                    .issuer_of_stock(*plan.code())
                    .and_then(|company| {
                        self.state
                            .belief_participants
                            .get(&account)
                            .map(|participant| participant.information())
                            .map(|state| state.company_acquired_count(&company))
                    })
                    .unwrap_or(0);
                known > plan.review().last_review_acquired_count as usize
            })
    }

    fn is_open_review_tick(&self) -> bool {
        self.day_tick() == self.state.setup.auction_ticks
    }

    fn capture_decision_chain_roots_with_market(
        &self,
        observed_accounts: &[AccountId],
        market: impl FnOnce() -> MarketView,
    ) -> Result<PlanChainOperationBatch, StepFatal> {
        let invariant = |description: String| StepFatal::InvariantViolation {
            description,
            location: "decision_chain::capture_decision_chain_roots_with_market".to_owned(),
        };
        if observed_accounts.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(invariant("observed NPC accounts are not unique".to_owned()));
        }
        let mut accounts = Vec::new();
        for id in observed_accounts {
            let account =
                self.state.accounts.get(id).ok_or_else(|| {
                    invariant(format!("plan-chain root account {id:?} is absent"))
                })?;
            if account
                .strategy()
                .is_some_and(|strategy| strategy.belief_chain_params().is_some())
            {
                accounts.push(*id);
            }
        }
        if accounts.is_empty() {
            return Ok(PlanChainOperationBatch::empty());
        }
        Ok(PlanChainOperationBatch::from_observation(
            accounts,
            DecisionChainObservation::capture_for_roots(self, market())?,
        ))
    }

    /// step 串行段的决策链入口：对本次 accepted 注意力中的信念机构账户执行
    /// 完整链条。事件（成交/接受/撤销/拒绝）按链内顺序追加进 step 事件流。
    #[cfg(test)]
    pub(super) fn run_decision_chain(&mut self, npc_ids: &[AccountId]) -> PlanChainOperationBatch {
        // 能力探针是唯一入口判据：只有暴露链参数的信念机构策略进链（测试
        // 替身换掉策略后即退出链，状态面不单独驱动行为）。
        let belief_ids: Vec<AccountId> = npc_ids
            .iter()
            .filter(|id| {
                self.state
                    .accounts
                    .get(id)
                    .and_then(|account| account.strategy())
                    .is_some_and(|strategy| strategy.belief_chain_params().is_some())
            })
            .copied()
            .collect();
        if belief_ids.is_empty() {
            return PlanChainOperationBatch::empty();
        }
        let market_view = self.build_market_view();
        let price_paths = self
            .market_price_path_observations()
            .unwrap_or_else(|error| panic!("decision chain price paths failed: {error}"));
        let technical = self
            .build_chain_technical_observations()
            .unwrap_or_else(|error| {
                panic!("decision chain technical observations failed: {error}")
            });
        let now = self.chain_observation_instant();
        let exposed = self.chain_exposed_stocks(now);
        let mut operations = PlanChainOperationBatch::accounts(
            belief_ids,
            market_view,
            price_paths,
            technical,
            now,
            exposed,
        );
        while matches!(
            operations
                .prepare_ready_accounts(self, true)
                .expect("test plan roots must prepare"),
            crate::session::plan_chain_candidates::PrepareReady::Progress(true)
        ) {}
        operations
    }

    /// 技术指标只读取最近所需的有效日 K。完整日 K 已在建局、读档和每日追加时
    /// 保留；指标只依赖最后 60 个有成交样本，不随多年历史重复扫描。
    fn build_chain_technical_observations(
        &self,
    ) -> Result<BTreeMap<StockId, TechnicalObservation>, StepFatal> {
        DecisionChainObservation::build_technical(self)
    }

    /// 技术面观察只读（D3a-2：runtime 组线程观察同源校验用——与
    /// build_chain_technical_observations 同一构建器）。
    #[cfg(test)]
    pub(crate) fn technical_observations_read(
        &self,
    ) -> Result<BTreeMap<StockId, TechnicalObservation>, StepFatal> {
        DecisionChainObservation::build_technical(self)
    }

    #[cfg(test)]
    fn chain_observation_instant(&self) -> crate::calendar::CivilInstant {
        self.observation_civil_instant()
    }

    /// 曝光股票集合：公布或公告落在新鲜度窗口内的发行人股票（发现
    /// 权重的公告加成输入；公司 ↔ 股票映射 = 发行人注册表）。
    #[cfg(test)]
    fn chain_exposed_stocks(&self, now: crate::calendar::CivilInstant) -> BTreeSet<StockId> {
        DecisionChainObservation::exposed_stocks_on(&self.read_view(), now)
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub(in crate::session) fn record_plan_root_diagnostics(
        &mut self,
        id: AccountId,
        diagnostics: PlanRootDiagnostics,
        plans: &PlanBook,
    ) -> Result<(), StepFatal> {
        let time = self.causal_time()?;
        for (index, kind) in diagnostics.facts.iter().enumerate() {
            let sequence = u64::try_from(self.state.causal.fact_count())
                .ok()
                .and_then(|count| {
                    u64::try_from(index)
                        .ok()
                        .and_then(|index| count.checked_add(index))
                })
                .ok_or_else(|| StepFatal::InvariantViolation {
                    location: "causal::root".to_owned(),
                    description: "root sequence 溢出".to_owned(),
                })?;
            crate::diagnostics::causal::CausalFact {
                sequence,
                time,
                kind: kind.clone(),
            }
            .validate_stock_clock()
            .map_err(|error| StepFatal::InvariantViolation {
                location: "causal::root".to_owned(),
                description: error.to_string(),
            })?;
        }
        self.state
            .causal
            .record_plan_root(time, id, diagnostics.facts);
        self.record_npc_decision_trace(
            id,
            &diagnostics.reports,
            &diagnostics.candidates,
            plans,
            &[],
        );
        Ok(())
    }

    #[cfg(feature = "simulation-diagnostics")]
    fn record_npc_decision_trace(
        &mut self,
        account: AccountId,
        reports: &[(StockId, PublicationId)],
        candidates: &BTreeSet<StockId>,
        plans: &PlanBook,
        events: &[Event],
    ) {
        use crate::diagnostics::NpcDecisionTraceRecord;

        let plan_ids = plans.active_investor_plan_ids_for_account(account);
        let expectation_method = self
            .state
            .belief_participants
            .get(&account)
            .map(|participant| participant.belief())
            .and_then(|belief| candidates.iter().find_map(|code| belief.entry(code)))
            .and_then(|entry| entry.method)
            .map(|method| format!("{method:?}"));
        let order_ids = events
            .iter()
            .filter_map(|event| match event {
                Event::OrderAccepted {
                    account: owner, id, ..
                } if *owner == account => Some(*id),
                Event::OrderCanceled {
                    account: owner, id, ..
                } if *owner == account => Some(*id),
                _ => None,
            })
            .collect();
        let budget_constraints = Vec::new();
        let mut source_report_ids: BTreeSet<_> = reports
            .iter()
            .map(|(_, report)| report.value().to_string())
            .collect();
        if let Some(participant) = self.state.belief_participants.get(&account) {
            for code in candidates {
                if let Some(entry) = participant.belief().entry(code) {
                    source_report_ids.extend(
                        entry
                            .used_report_ids
                            .iter()
                            .map(|report| report.value().to_string()),
                    );
                }
            }
        }
        self.state
            .npc_decision_traces
            .record(NpcDecisionTraceRecord {
                account,
                tick: self.state.tick,
                source_report_ids: source_report_ids.into_iter().collect(),
                expectation_method,
                plan_ids,
                plan_changes: Vec::new(),
                budget_constraints,
                order_ids,
                codes: candidates.iter().cloned().collect(),
            });
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub(in crate::session) fn record_plan_trace_changes(
        &mut self,
        account: AccountId,
        before: &BTreeMap<PlanId, String>,
        plans: &PlanBook,
    ) {
        let ids: BTreeSet<_> = before
            .keys()
            .copied()
            .chain(plans.active_investor_plan_ids_for_account(account))
            .collect();
        let changed: Vec<_> = ids
            .into_iter()
            .filter_map(|plan_id| {
                let current =
                    plan_trace_state(plans.plan(plan_id).expect("diagnostic plan persists"));
                (before.get(&plan_id) != Some(&current)).then(|| {
                    (
                        plan_id,
                        format!(
                            "{plan_id:?}: {} -> {current}",
                            before
                                .get(&plan_id)
                                .map(String::as_str)
                                .unwrap_or("Created")
                        ),
                    )
                })
            })
            .collect();
        let (plan_ids, changes): (Vec<_>, Vec<_>) = changed.into_iter().unzip();
        self.state
            .npc_decision_traces
            .enrich(account, self.state.tick, [], plan_ids, changes, []);
    }

    /// 计划生命周期驱动：新开/修订/平静观察。需要基本面的策略在
    /// 个人估值不可用时不产生新方向性动作；零基本面权重的策略用其他信号。
    ///
    /// 日中终止或反向修订前必须先真实撤销在途子单：
    /// 见 [`Self::cancel_in_flight_child_before_restructure`]。
    pub(crate) fn collect_plan_lifecycle_actions(
        &self,
        id: AccountId,
        assessments: &BTreeMap<StockId, CandidateAssessment>,
        market_view: &MarketView,
        plans: &PlanBook,
    ) -> Vec<PlanLifecycleAction> {
        lifecycle::PlanLifecycleReview::capture(self, id, market_view, plans).map_or_else(
            Vec::new,
            |review| {
                review.collect(
                    &SessionReviewHost {
                        session: self,
                        account: id,
                    },
                    assessments,
                )
            },
        )
    }

    /// 平静观察（信息/风险/约束无变化）：仅推进最近事件日。
    pub(in crate::session) fn observe_plan(
        plans: &mut PlanBook,
        plan_id: PlanId,
        trading_day: u64,
    ) {
        plans
            .apply(plan_id, PlanEvent::ObservedNoChange { trading_day })
            .unwrap_or_else(|error| panic!("plan observation failed for {plan_id:?}: {error}"));
    }

    /// 信念机构的链参数（能力探针；非信念策略在调用方已被过滤）。
    fn chain_strategy_params(&self, id: AccountId) -> crate::strategy::BeliefChainParams {
        self.state
            .accounts
            .get(&id)
            .and_then(|account| account.strategy())
            .and_then(|strategy| strategy.belief_chain_params())
            .unwrap_or_else(|| panic!("belief account {id:?} must expose chain params"))
    }

    /// 为本账户的非终止 ShareCount 计划计算软预算和报价输入。
    /// 调用方先应用已经收到的计划事实；这里仅观察会话并返回账户私有游标。
    #[cfg(test)]
    pub(in crate::session) fn prepare_plan_quotes_for_account(
        &self,
        id: AccountId,
        market_view: &MarketView,
        plans: &PlanBook,
    ) -> Option<super::plan_chain_candidates::QuotePlans> {
        self.prepare_classified_plan_quotes_for_account(
            id,
            market_view,
            plans,
            &plans
                .active_investor_plan_ids_for_account(id)
                .into_iter()
                .collect(),
        )
    }

    pub(in crate::session) fn prepare_classified_plan_quotes_for_account(
        &self,
        id: AccountId,
        market_view: &MarketView,
        plans: &PlanBook,
        existing_plan_ids: &BTreeSet<PlanId>,
    ) -> Option<super::plan_chain_candidates::QuotePlans> {
        let active_plans: Vec<TradingPlan> = plans
            .active_investor_plan_ids_for_account(id)
            .into_iter()
            .map(|plan_id| {
                plans
                    .plan(plan_id)
                    .expect("collected plan ids must resolve")
                    .clone()
            })
            .collect();
        if active_plans.is_empty() {
            return None;
        }
        let chain_params = self.chain_strategy_params(id);
        // 账户事实先取局部值，供此账户的预算与报价游标共用。
        let account_cash = self.state.accounts[&id].cash();
        let sellable_by_code: BTreeMap<StockId, u64> = self.state.accounts[&id]
            .positions()
            .keys()
            .map(|code| (*code, self.state.accounts[&id].sellable_qty(code)))
            .collect();
        // 6. 软预算（权威现金 = 账户现金；在途冻结单独传入，不由分配器重复计）。
        let frozen = self
            .reserved_cash_for_account(id)
            .unwrap_or_else(|error| panic!("reserved cash for {id:?} failed: {error}"));
        let funds = AllocationFunds {
            cash: account_cash,
            frozen_cash: frozen,
        };
        let requests: Vec<AllocationRequest> = active_plans
            .iter()
            .filter(|plan| matches!(plan.status(), PlanStatus::Active))
            .filter_map(|plan| {
                let remaining = plan.remaining_share_qty()?;
                match plan.direction() {
                    Side::Buy => {
                        let plan_code = self
                            .state
                            .stocks
                            .code(*plan.code())
                            .expect("plan stock must be cataloged");
                        let stock = self
                            .state
                            .setup
                            .stocks
                            .iter()
                            .find(|stock| stock.code.0 == *plan_code)
                            .unwrap_or_else(|| {
                                panic!("plan stock {:?} must have a spec", plan_code)
                            });
                        // Quotes may move to any legal buy limit up to the daily upper band.
                        // Reserve against that upper bound, but only for the next routable child;
                        // the remaining parent target is not a live order or a fee obligation.
                        let reservation_price = self
                            .state
                            .markets
                            .get(plan.code())
                            .unwrap_or_else(|| {
                                panic!("plan stock {:?} must have a market", plan.code())
                            })
                            .up_stop()
                            .unwrap_or_else(|error| {
                                panic!("up stop failed for {:?}: {error}", plan.code())
                            });
                        buy_allocation_request(
                            &self.state.setup.config,
                            plan.plan_id(),
                            *plan.code(),
                            plan.confidence_bp(),
                            reservation_price,
                            remaining,
                            u64::from(chain_params.order_size),
                            plan.urgency(),
                            self.state.setup.config.lot_size,
                            stock.category.max_order_qty(false),
                        )
                    }
                    Side::Sell => {
                        let sellable = sellable_by_code.get(plan.code()).copied().unwrap_or(0);
                        let plan_code = self
                            .state
                            .stocks
                            .code(*plan.code())
                            .expect("plan stock must be cataloged");
                        let stock = self
                            .state
                            .setup
                            .stocks
                            .iter()
                            .find(|stock| stock.code.0 == *plan_code)
                            .unwrap_or_else(|| {
                                panic!("plan stock {:?} must have a spec", plan_code)
                            });
                        let qty = next_routable_sell_qty_for_urgency(
                            remaining,
                            sellable,
                            u64::from(chain_params.order_size),
                            plan.urgency(),
                            self.state.setup.config.lot_size,
                            stock.category.max_order_qty(false),
                        )?;
                        Some(AllocationRequest {
                            plan_id: plan.plan_id(),
                            code: *plan.code(),
                            side: Side::Sell,
                            class: AllocationClass::ExistingPlan,
                            confidence_bp: plan.confidence_bp(),
                            requested_cash: Money::ZERO,
                            fee_reserve: Money::ZERO,
                            requested_sell_qty: qty,
                            sellable_qty: sellable,
                            experience: AllocationExperience::default(),
                        })
                    }
                }
            })
            .map(|mut request| {
                request.class = if request.side == Side::Sell {
                    AllocationClass::RiskReduction
                } else if existing_plan_ids.contains(&request.plan_id) {
                    AllocationClass::ExistingPlan
                } else {
                    AllocationClass::NewOpportunity
                };
                request
            })
            .collect();
        let grants: Option<AllocationResult> = if requests.is_empty() {
            None
        } else {
            Some(
                allocate_child_quote_budgets(
                    &funds,
                    &requests,
                    self.state.setup.config.commission_min,
                )
                .unwrap_or_else(|error| panic!("allocation failed for {id:?}: {error}")),
            )
        };
        // 报价游标逐计划使用这些预算；真实路由由候选批协调。
        let one_minute_bp: BTreeMap<StockId, Option<i32>> = self
            .market_price_path_observations()
            .expect("price paths must build for urgency inputs")
            .iter()
            .map(|(code, path)| (*code, ratio_to_bp(path.one_minute.return_ratio)))
            .collect();
        let thirty_minute_bp: BTreeMap<StockId, Option<i32>> = self
            .market_price_path_observations()
            .expect("price paths must build for urgency inputs")
            .iter()
            .map(|(code, path)| (*code, ratio_to_bp(path.thirty_minute.return_ratio)))
            .collect();
        Some(super::plan_chain_candidates::QuotePlans {
            account: id,
            market: market_view.clone(),
            plans: active_plans
                .into_iter()
                .map(|plan| plan.plan_id())
                .collect(),
            grants,
            sellable: sellable_by_code,
            one_minute_bp,
            thirty_minute_bp,
        })
    }

    /// 账户的机构风格（信念壳身份）。
    fn belief_style(&self, id: AccountId) -> Option<crate::strategy::InstitutionStyle> {
        self.state
            .accounts
            .get(&id)
            .and_then(|account| account.strategy())
            .and_then(|strategy| strategy.institution_style())
    }

    /// 集合竞价委托快照（诊断/测试）：(side, price_cents, qty, owner) 列表。
    pub fn auction_orders_debug(&self, code: &StockId) -> Vec<(Side, i64, u64, AccountId)> {
        self.state
            .markets
            .get(code)
            .into_iter()
            .filter(|market| market.matching_mode() == crate::orderbook::MatchingMode::Auction)
            .flat_map(|market| market.resting_orders())
            .map(|order| (order.side, order.price.cents(), order.qty, order.owner))
            .collect()
    }

    /// 单个机构的混合分析与方向迟滞评估（诊断/测试）。
    pub fn assessment_debug(
        &self,
        account: AccountId,
        code: &StockId,
    ) -> Result<Option<String>, String> {
        let market_view = self.build_market_view();
        let price_paths = self
            .market_price_path_observations()
            .map_err(|error| error.to_string())?;
        let technical = self
            .build_chain_technical_observations()
            .map_err(|error| error.to_string())?;
        let belief = self
            .state
            .belief_participants
            .get(&account)
            .map(|participant| participant.belief())
            .ok_or_else(|| format!("no belief book for {account:?}"))?;
        if !matches!(belief.profile(), crate::strategy::StrategyProfile::Institution(_))
            || belief.institution_policy().is_none()
        {
            return Err(format!(
                "assessment_debug 仅支持已配置机构经历策略的机构账户，收到 {account:?}"
            ));
        }
        let weights = belief.analysis().weights();
        let Some(view) = market_view.stocks.get(code) else {
            return Ok(None);
        };
        let signals = RootReadContext::capture(self)
            .map_err(|error| error.to_string())?
            .build_candidate_signals(
                account,
                belief,
                code,
                &market_view,
                CandidateObservations {
                    stock: view,
                    price_path: price_paths.get(code),
                    technical: technical.get(code),
                },
            )
            .map_err(|error| error.to_string())?;
        let assessment = blend_candidate(&weights, &signals);
        Ok(Some(format!(
            "fund={:?} trend={:?} pv={:?} tech={:?} cost={:?} weights={:?}x5 -> {assessment:?}",
            signals.fundamental.score().map(|s| s.value()),
            signals.trend.score().map(|s| s.value()),
            signals.price_volume.score().map(|s| s.value()),
            signals.technical.score().map(|s| s.value()),
            signals.experience.score().map(|s| s.value()),
            [
                weights.fundamental_bp(),
                weights.trend_bp(),
                weights.price_volume_bp(),
                weights.technical_bp(),
                weights.experience_cost_bp()
            ],
        )))
    }

    /// 单账户信念条目概览（诊断/测试）：(method, per_share_pessimistic_cents,
    /// per_share_optimistic_cents, confidence_bp, unavailable_reason)。
    pub fn belief_debug(&self, account: AccountId, code: &StockId) -> Option<BeliefDebugSummary> {
        let belief = self
            .state
            .belief_participants
            .get(&account)
            .map(|participant| participant.belief())?;
        let entry = belief.entry(code)?;
        let (pessimistic, optimistic) = match &entry.valuation {
            ValuationOutcome::Available { per_share, .. } => {
                (per_share.pessimistic.cents(), per_share.optimistic.cents())
            }
            ValuationOutcome::Unavailable { .. } => (-1, -2),
        };
        Some(BeliefDebugSummary {
            method: entry.method.map(|method| format!("{method:?}")),
            per_share_pessimistic_cents: pessimistic,
            per_share_optimistic_cents: optimistic,
            confidence_bp: entry.confidence_bp,
            unavailable_reason: match &entry.valuation {
                ValuationOutcome::Unavailable { reason } => Some(format!("{reason:?}")),
                ValuationOutcome::Available { .. } => None,
            },
        })
    }

    /// 个人计划概览（诊断/测试）：公司条目通过 plan_entries_debug 查询。
    pub fn investor_plans_debug(&self) -> Vec<(AccountId, StockId, Side, u64, u64, String)> {
        self.state
            .plans
            .investor_plans()
            .map(|plan| {
                (
                    plan.account(),
                    *plan.code(),
                    plan.direction(),
                    match plan.target() {
                        crate::plans::PlanTarget::ShareCount(qty) => qty,
                        crate::plans::PlanTarget::PositionFractionBp(_) => 0,
                    },
                    plan.filled_qty(),
                    format!("{:?}", plan.status()),
                )
            })
            .collect()
    }

    /// 全来源诊断保留明确 origin，不以个人字段表达公司授权。
    pub fn plan_entries_debug(&self) -> Vec<crate::plans::PlanEntry> {
        self.state
            .plans
            .plan_ids()
            .map(|id| {
                self.state
                    .plans
                    .entry(id)
                    .expect("计划迭代身份存在")
                    .clone()
            })
            .collect()
    }

    /// 决策链诊断（只读；验收测试与离线对账用——不泄露任何隐藏市场信息，
    /// 共同 V 已不存在，这里只有链自身的状态计数与个人估值概览）。
    pub fn decision_chain_diagnostics(&self) -> DecisionChainDiagnostics {
        let mut per_stock: BTreeMap<StockId, usize> = BTreeMap::new();
        let mut plan_count = 0_usize;
        for plan_id in self.state.plans.plan_ids() {
            let entry = self.state.plans.entry(plan_id).expect("计划迭代身份存在");
            plan_count += 1;
            *per_stock.entry(*entry.code()).or_default() += 1;
        }
        let available_valuations: BTreeMap<StockId, usize> = self
            .state
            .belief_participants
            .values()
            .map(|participant| participant.belief())
            .flat_map(|belief| belief.entry_stocks())
            .fold(BTreeMap::new(), |mut acc, code| {
                *acc.entry(*code).or_default() += 1;
                acc
            });
        DecisionChainDiagnostics {
            plan_count,
            plans_per_stock: per_stock,
            belief_accounts: self.state.belief_participants.len(),
            acquired_publications: self
                .state
                .belief_participants
                .values()
                .map(|participant| participant.information())
                .map(|state| state.acquired_count())
                .sum(),
            library_publications: self.state.library.report_count()
                + self.state.library.announcement_count(),
            available_valuation_entries: available_valuations,
        }
    }

    /// 个人每股估值区间（无条目/不可用 ⇒ None）。
    fn belief_per_share(&self, id: AccountId, code: &StockId) -> Option<PerShareRange> {
        let entry = self
            .state
            .belief_participants
            .get(&id)
            .map(|participant| participant.belief())?
            .entry(code)?;
        match &entry.valuation {
            ValuationOutcome::Available { per_share, .. } => Some(*per_share),
            ValuationOutcome::Unavailable { .. } => None,
        }
    }
}

/// Builds one buy-side soft-budget request for the next child that the quote policy may route.
///
/// A `TradingPlan` records a parent target and can span many child orders. Funds and fees are
/// therefore reserved only for the next board-lot child, at the greatest legal buy limit, never
/// for the complete unsubmitted parent remainder.
#[allow(
    clippy::too_many_arguments,
    reason = "keeps the existing child-order cash calculation explicit without changing plan routing"
)]
pub(crate) fn buy_allocation_request(
    config: &crate::config::GameConfig,
    plan_id: PlanId,
    code: StockId,
    confidence_bp: u32,
    reservation_price: Money,
    remaining: u64,
    order_size: u64,
    urgency: Urgency,
    lot_size: u32,
    max_order_qty: u32,
) -> Option<AllocationRequest> {
    let qty =
        next_routable_buy_qty_for_urgency(remaining, order_size, urgency, lot_size, max_order_qty)?;
    let requested_cash = reservation_price
        .mul_shares(qty)
        .unwrap_or_else(|error| panic!("plan child cash failed: {error}"));
    let total_reservation = buy_order_reservation(config, reservation_price, qty, Money::ZERO)
        .unwrap_or_else(|error| panic!("plan child reservation failed: {error}"));
    let fee_reserve = total_reservation
        .sub(requested_cash)
        .unwrap_or_else(|error| panic!("plan child fee extraction failed: {error}"));
    Some(AllocationRequest {
        plan_id,
        code,
        side: Side::Buy,
        class: AllocationClass::ExistingPlan,
        confidence_bp,
        requested_cash,
        fee_reserve,
        requested_sell_qty: 0,
        sellable_qty: 0,
        experience: AllocationExperience::default(),
    })
}

/// 按紧迫度计算机构买入计划的下一笔合法子单数量（`order_size` 为单笔子单上限）：
/// - `Urgency::Patient`（收集筹码）：拆成 1/4 小单（至少 1 手）慢慢买，减少对股价的冲击；
/// - `Urgency::Normal`（常规建仓）：拆成 1/2 中单（至少 1 手）分批推进；
/// - `Urgency::Urgent`（急迫拉升）：使用完整 `order_size` 上限大单形成脉冲（为吸筹小单的 4 倍）。
///
/// 显式不足一手的策略规模始终返回 `None`，绝不静默放大。
pub(crate) fn next_routable_buy_qty_for_urgency(
    remaining: u64,
    order_size: u64,
    urgency: Urgency,
    lot_size: u32,
    max_order_qty: u32,
) -> Option<u64> {
    assert!(
        lot_size > 0,
        "session configuration requires a positive lot size"
    );
    let lot_u64 = u64::from(lot_size);
    if order_size < lot_u64 {
        return None;
    }
    let effective_size = match urgency {
        Urgency::Patient => (order_size / 4).max(lot_u64),
        Urgency::Normal => (order_size / 2).max(lot_u64),
        Urgency::Urgent => order_size,
    };
    next_routable_buy_qty(remaining, effective_size, lot_size, max_order_qty)
}

pub(crate) fn next_routable_buy_qty(
    remaining: u64,
    order_size: u64,
    lot_size: u32,
    max_order_qty: u32,
) -> Option<u64> {
    assert!(
        lot_size > 0,
        "session configuration requires a positive lot size"
    );
    // An explicit sub-board-lot strategy size cannot be silently enlarged into an
    // executable A-share order. It instead has no routable child this tick.
    let lot_u64 = u64::from(lot_size);
    let capped = remaining.min(order_size).min(u64::from(max_order_qty));
    let qty = capped - capped % lot_u64;
    (qty > 0).then_some(qty)
}

/// 按紧迫度计算机构卖出计划的下一笔合法子单数量（`order_size` 为单笔子单上限）：
/// - `Urgency::Patient`（慢慢派发）：拆成 1/4 小单（至少 1 手）减少砸盘冲击；
/// - `Urgency::Normal`（常规减仓）：拆成 1/2 中单（至少 1 手）分批派发；
/// - `Urgency::Urgent`（急迫出逃/砸盘）：使用完整 `order_size` 上限大单形成脉冲。
///
/// 仍严格遵守可卖股数、T+1 与 A 股清仓零股规则。
pub(crate) fn next_routable_sell_qty_for_urgency(
    remaining: u64,
    sellable: u64,
    order_size: u64,
    urgency: Urgency,
    lot_size: u32,
    max_order_qty: u32,
) -> Option<u64> {
    assert!(
        lot_size > 0,
        "session configuration requires a positive lot size"
    );
    let lot_u64 = u64::from(lot_size);
    let effective_size = match urgency {
        Urgency::Patient => {
            if order_size < lot_u64 {
                order_size
            } else {
                (order_size / 4).max(lot_u64)
            }
        }
        Urgency::Normal => {
            if order_size < lot_u64 {
                order_size
            } else {
                (order_size / 2).max(lot_u64)
            }
        }
        Urgency::Urgent => order_size,
    };
    next_routable_sell_qty(remaining, sellable, effective_size, lot_size, max_order_qty)
}

/// Returns the next legal A-share sell child.  A partial reduction cannot split or carry an
/// odd-lot remainder; the sole exception is an order that disposes of the entire available
/// sellable balance, which may carry its odd lot exactly once.
pub(crate) fn next_routable_sell_qty(
    remaining: u64,
    sellable: u64,
    order_size: u64,
    lot_size: u32,
    max_order_qty: u32,
) -> Option<u64> {
    assert!(
        lot_size > 0,
        "session configuration requires a positive lot size"
    );
    let lot_u64 = u64::from(lot_size);
    let capped = remaining
        .min(sellable)
        .min(order_size)
        .min(u64::from(max_order_qty));
    if capped == sellable {
        return (capped > 0).then_some(capped);
    }
    let qty = capped - capped % lot_u64;
    (qty > 0).then_some(qty)
}

#[cfg(test)]
mod chain_restructure_tests;
