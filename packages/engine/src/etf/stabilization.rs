//! 平准基金（国家队）非对称三态滞回控制器。
//!
//! 核心不变量（直接解决“连续涨停抽干筹码”与“高位回补接盘”悖论）：
//! 1. **托底为主**：仅在宽基标的急跌或显著低于中期均价锚时进入 `Support` 分批买入。
//! 2. **降温有界**：仅在宽基标的急涨或显著高于中期均价锚且存在可卖库存时进入 `CoolDown` 分批卖出；
//!    **库存归零即自然停止卖出，绝不借券、绝不裸空**。
//! 3. **高位绝不回补**：在 `Idle` 状态下没有任何“按目标仓位补仓”逻辑；高位卖出所得现金全部沉淀为
//!    逆周期储备资金（Dry Powder），静待下次暴跌或深幅回调时再入场托底。

use crate::money::Money;
use crate::orderbook::Side;

use super::{
    StabilizationFundConfig, StabilizationInventoryPolicy, ETF_WEIGHT_TOTAL_BP,
    STABILIZATION_UNLIMITED_REFERENCE_CASH_CENTS,
};

/// 平准基金当前运行态。
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, ts_rs::TS,
)]
#[ts(export)]
pub enum StabilizationMode {
    /// 静默观望：正常波动区、或库存耗尽区。
    #[default]
    Idle,
    /// 托底买入：市场急跌或深度超跌时分批承接。
    Support,
    /// 过热降温：市场过快上涨且持有可卖底仓时分批减仓。
    CoolDown,
    /// 温和回补底仓：仅在 `RebalanceToTarget` 策略下、市场企稳且持仓低于目标底仓时触发。
    Rebalance,
}

/// 平准基金运行态（写入 `SaveSlot`，保证读档确定性）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct StabilizationState {
    /// 当前滞回状态。
    pub mode: StabilizationMode,
    /// 是否处于“过热但可卖库存已空”的提示标记（供 UI 显式反馈）。
    pub inventory_exhausted: bool,
    /// 中期滚动基准价（20 日 EMA，日终更新，单位：分）。
    pub anchor_price: Money,
    /// 当日开盘参考可用现金（用于计算当日最大预算上限，日初刷新）。
    pub day_start_cash: Money,
    /// 当日开盘参考可卖份数（用于计算当日最大卖出上限，日初刷新）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub day_start_sellable: u64,
    /// 当日已提交/消耗买入预算（分）。
    pub daily_buy_spent: Money,
    /// 当日已提交卖出预估金额（分）。
    pub daily_sell_amount: Money,
    /// 累计已执行买入额（分，供视图展示）。
    pub total_buy_amount: Money,
    /// 累计已执行卖出额（分，供视图展示）。
    pub total_sell_amount: Money,
    /// 下单节拍冷却剩余 tick 数（有限资金波段停顿观察窗口）。
    pub cooldown_ticks_remaining: u32,
    /// 当前波段连续发力剩余 tick 数（有限资金模式下“护几拍停几拍”，无限资金模式下每拍直出不受限）。
    #[serde(default)]
    pub wave_burst_remaining: u32,
}

impl StabilizationState {
    /// 开局初始化平准基金状态。
    pub fn new(initial_anchor: Money, initial_cash: Money, initial_shares: u64) -> Self {
        Self {
            mode: StabilizationMode::Idle,
            inventory_exhausted: false,
            anchor_price: initial_anchor,
            day_start_cash: initial_cash,
            day_start_sellable: initial_shares,
            daily_buy_spent: Money::ZERO,
            daily_sell_amount: Money::ZERO,
            total_buy_amount: Money::ZERO,
            total_sell_amount: Money::ZERO,
            cooldown_ticks_remaining: 0,
            wave_burst_remaining: 0,
        }
    }

    /// 日终结算：按 20 日 EMA（α = 2 / 21 ≈ 9.52%）更新中期锚定均价，并重置当日预算计数器。
    pub fn on_day_end(&mut self, day_close: Money, next_day_cash: Money, next_day_sellable: u64) {
        if day_close.cents() > 0 {
            let prev = i128::from(self.anchor_price.cents().max(1));
            let close = i128::from(day_close.cents());
            // EMA_new = round((prev * 19 + close * 2) / 21)
            let next_anchor = ((prev * 19 + close * 2 + 10) / 21).max(1) as i64;
            self.anchor_price = Money::from_cents(next_anchor);
        }
        self.day_start_cash = next_day_cash;
        self.day_start_sellable = next_day_sellable;
        self.daily_buy_spent = Money::ZERO;
        self.daily_sell_amount = Money::ZERO;
        self.cooldown_ticks_remaining = 0;
        self.wave_burst_remaining = 0;
        self.mode = StabilizationMode::Idle;
        self.inventory_exhausted = false;
    }
}

/// 平准基金单拍决策的只读观察输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StabilizationObservation {
    /// 观察价（宽基 ETF 的 IOPV 或最新价，分）。
    pub observed_price: Money,
    /// 目标标的前收盘价（分）。
    pub prev_close: Money,
    /// 目标标的当日涨跌停价。
    pub lower_limit: Money,
    pub upper_limit: Money,
    /// 盘口最优买一价 / 卖一价（可选）。
    pub best_bid: Option<Money>,
    pub best_ask: Option<Money>,
    /// 平准基金当前可用现金（分）。
    pub available_cash: Money,
    /// 平准基金当前总持仓份数（含 T+1 锁定，用于回补目标仓位比较）。
    pub total_shares: u64,
    /// 平准基金当前可卖份数（已扣 T+1 锁定与在途卖单）。
    pub sellable_shares: u64,
    /// 平准基金当前持仓均价（空仓为 None）。
    pub avg_cost: Option<Money>,
    /// 最小交易手数（100）。
    pub lot_size: u64,
    /// 下单后冷却 tick 数（根据 ticks_per_day 缩放）。
    pub cooldown_ticks: u32,
}

/// 平准基金单拍建议动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StabilizationAction {
    pub side: Side,
    pub price: Money,
    pub qty: u64,
}

/// 单拍评估结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StabilizationDecision {
    pub next_mode: StabilizationMode,
    pub inventory_exhausted: bool,
    pub action: Option<StabilizationAction>,
}

fn signed_change_bp(current: Money, base: Money) -> i32 {
    if base.cents() <= 0 {
        return 0;
    }
    let diff = i128::from(current.cents()) - i128::from(base.cents());
    let denom = i128::from(base.cents());
    let scaled = diff * i128::from(ETF_WEIGHT_TOTAL_BP);
    let rounded = if scaled >= 0 {
        (scaled + denom / 2) / denom
    } else {
        (scaled - denom / 2) / denom
    };
    rounded.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

/// 正常微幅波动死区下限（50 bp = 0.50%），避免在平盘附近无意义刷单。
const PROPORTIONAL_DEADBAND_BP: i32 = 50;

/// 满强度参考涨跌幅（1000 bp = 10.00%，对应宽基 ETF 涨跌停幅度）。
const FULL_INTENSITY_RANGE_BP: i32 = 1000;

/// 计算连续比例式干预强度（返回值范围 `0..=10000` bp）：
/// - 偏离不超过 `deadband_bp` 时返回 `0`（静默观望）；
/// - 超过 `deadband_bp` 后随偏离幅度线性连续放大，至 `full_scale_bp` 达到 100%（`10000` bp）。
/// - 不同预设（Mild / Standard / Strong）通过 `trigger_ref_bp` 调节灵敏度：
///   温和档满强度区间更宽（更克制），强力档满强度区间更窄（更积极）。
fn proportional_intensity_bp(deviation_bp: i32, trigger_ref_bp: i32) -> u32 {
    let ref_abs = trigger_ref_bp.abs().max(100);
    let deadband = (ref_abs / 5).clamp(PROPORTIONAL_DEADBAND_BP, 120);
    if deviation_bp <= deadband {
        return 0;
    }
    // 标准档（trigger=250bp）对应满强度 1000bp（跌停）；温和档（350bp）更平缓，强力档（150bp）更灵敏。
    let full_scale =
        (i64::from(FULL_INTENSITY_RANGE_BP) * i64::from(ref_abs) / 250).clamp(600, 1400) as i32;
    let span = (full_scale - deadband).max(1);
    let excess = (deviation_bp - deadband).min(span);
    let raw = (i64::from(excess) * i64::from(ETF_WEIGHT_TOTAL_BP) / i64::from(span)) as u32;
    raw.clamp(300, ETF_WEIGHT_TOTAL_BP)
}

/// 评估平准基金当前拍的连续比例式逆周期平抑动作，并推进状态机。
///
/// 连续比例式原则（无断档阶跃）：
/// - 跌得少买得少、跌得多买得多（直至跌停全速平抑，包括开盘跌停平抑）；
/// - 涨得少卖得少、涨得多卖得多（平滑斜率、不排斥涨停、不裸空、库存卖光自然停止）；
/// - 严格遵守 `CounterCyclicalHoldCash`（高位绝不回补）与 `RebalanceToTarget`（企稳温和回补）策略。
pub fn evaluate_stabilization_step(
    config: &StabilizationFundConfig,
    state: &mut StabilizationState,
    obs: StabilizationObservation,
) -> StabilizationDecision {
    let intraday_bp = signed_change_bp(obs.observed_price, obs.prev_close);
    let anchor_bp = signed_change_bp(obs.observed_price, state.anchor_price);

    // 计算下跌托底与上涨降温的连续比例强度（兼顾日内涨跌幅与中期均价锚偏离）
    let intraday_drop_intensity =
        proportional_intensity_bp((-intraday_bp).max(0), config.intraday_drop_trigger_bp);
    let anchor_drop_intensity = if anchor_bp <= config.anchor_drop_trigger_bp / 2 {
        proportional_intensity_bp(
            ((-anchor_bp) * 45 / 100).max(0),
            config.intraday_drop_trigger_bp,
        )
    } else {
        0
    };
    let buy_intensity_bp = intraday_drop_intensity.max(anchor_drop_intensity);

    let intraday_surge_intensity =
        proportional_intensity_bp(intraday_bp.max(0), config.intraday_surge_trigger_bp);
    let anchor_surge_intensity = if anchor_bp >= config.anchor_surge_trigger_bp / 2 {
        proportional_intensity_bp(
            (anchor_bp * 45 / 100).max(0),
            config.intraday_surge_trigger_bp,
        )
    } else {
        0
    };
    let sell_intensity_bp = intraday_surge_intensity.max(anchor_surge_intensity);

    let lot = obs.lot_size.max(1);
    let has_sellable = obs.sellable_shares >= lot;
    let cost_ok_to_sell = !config.protect_cost_on_sell
        || obs
            .avg_cost
            .is_none_or(|cost| obs.observed_price.cents() >= cost.cents());

    let wants_rebalance = config.inventory_policy
        == StabilizationInventoryPolicy::RebalanceToTarget
        && config.target_shares >= lot
        && obs.total_shares.saturating_add(lot) <= config.target_shares
        && obs.available_cash.cents() > 0;

    // 1. 状态迁移（连续比例驱动：不再死等 2.5%/3.0% 断档才介入）
    let mut inventory_exhausted = false;
    state.mode = if buy_intensity_bp > 0 && intraday_bp <= 0 {
        StabilizationMode::Support
    } else if sell_intensity_bp > 0 && intraday_bp >= 0 {
        if has_sellable && cost_ok_to_sell {
            StabilizationMode::CoolDown
        } else {
            if !has_sellable {
                inventory_exhausted = true;
            }
            StabilizationMode::Idle
        }
    } else if wants_rebalance {
        StabilizationMode::Rebalance
    } else {
        StabilizationMode::Idle
    };
    state.inventory_exhausted = inventory_exhausted;

    // 2. 波段式节拍控制：
    //    - 无限资金模式（unlimited_cash）：每拍均可直接护盘/压盘，不设机械冷却停顿；
    //    - 有限资金模式：采用自然的“波段放量 + 停顿观察”（连续发力 6 拍后停顿 obs.cooldown_ticks 拍，
    //      若市场仍未企稳再发起下一波；回到 Idle 时自动重置波段状态）。
    if matches!(state.mode, StabilizationMode::Idle) {
        state.wave_burst_remaining = 0;
    } else if !config.unlimited_cash && state.cooldown_ticks_remaining > 0 {
        state.cooldown_ticks_remaining -= 1;
        return StabilizationDecision {
            next_mode: state.mode,
            inventory_exhausted: state.inventory_exhausted,
            action: None,
        };
    }

    const WAVE_BURST_TICKS: u32 = 6;
    let advance_wave = |st: &mut StabilizationState, unlimited: bool, rest_ticks: u32| {
        if unlimited || rest_ticks == 0 {
            st.cooldown_ticks_remaining = 0;
            st.wave_burst_remaining = 0;
            return;
        }
        if st.wave_burst_remaining == 0 {
            st.wave_burst_remaining = WAVE_BURST_TICKS.saturating_sub(1);
        } else {
            st.wave_burst_remaining -= 1;
        }
        if st.wave_burst_remaining == 0 {
            st.cooldown_ticks_remaining = rest_ticks;
        }
    };

    // 3. 双向对称的连续比例动作（买盘按全部可用资金、卖盘按全部可卖持仓对称缩放；
    //    单边极端走势托不住/压不住时，达到对称努力上限或底仓保护线即自然收手，绝不死磕）。
    let action = match state.mode {
        StabilizationMode::Idle => None,
        StabilizationMode::Support => {
            let base_cash_cents = if config.unlimited_cash {
                STABILIZATION_UNLIMITED_REFERENCE_CASH_CENTS
            } else {
                obs.available_cash
                    .cents()
                    .max(state.day_start_cash.cents())
                    .max(0)
            };
            let daily_cap = (i128::from(base_cash_cents) * i128::from(config.max_daily_budget_bp)
                / i128::from(ETF_WEIGHT_TOTAL_BP)) as i64;
            let divisor = if config.unlimited_cash { 6 } else { 12 };
            let max_slice = (daily_cap / divisor).max(1);
            let proportional_slice = ((i128::from(max_slice) * i128::from(buy_intensity_bp))
                / i128::from(ETF_WEIGHT_TOTAL_BP))
            .max(1) as i64;
            let slice_budget = if config.unlimited_cash {
                proportional_slice.min(obs.available_cash.cents())
            } else {
                // 按实际现金净消耗（含在途冻结）核对单日预算，避免撤单未成交的历史挂单虚耗全日额度。
                let actual_spent = state
                    .day_start_cash
                    .cents()
                    .saturating_sub(obs.available_cash.cents())
                    .max(0);
                let remaining_daily = daily_cap.saturating_sub(actual_spent);
                proportional_slice
                    .min(remaining_daily)
                    .min(obs.available_cash.cents())
            };
            if slice_budget <= 0 {
                None
            } else {
                // 跌幅越大，买入出价越积极（跌停或深跌时允许向上提价最多 +3.5% 主动扫盘平抑）
                let lift_bp = i128::from(buy_intensity_bp) * 350 / i128::from(ETF_WEIGHT_TOTAL_BP);
                let target_buy =
                    (i128::from(obs.observed_price.cents().max(1)) * (10_000 + lift_bp) + 5_000)
                        / 10_000;
                let raw_price = obs
                    .best_ask
                    .map(|ask| ask.cents().min(target_buy as i64))
                    .unwrap_or(target_buy as i64)
                    .max(obs.observed_price.cents());
                let price_cents = raw_price.clamp(
                    obs.lower_limit.cents().max(1),
                    obs.upper_limit.cents().max(1),
                );
                let unit_with_fee = i128::from(price_cents) * 1005 / 1000 + 1;
                let qty = (((i128::from(slice_budget) / unit_with_fee)
                    .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                    as u64)
                    / lot)
                    * lot;
                if qty >= lot {
                    let est_spend = (i128::from(qty) * i128::from(price_cents))
                        .min(i128::from(i64::MAX)) as i64;
                    state.daily_buy_spent =
                        Money::from_cents(state.daily_buy_spent.cents().saturating_add(est_spend));
                    state.total_buy_amount =
                        Money::from_cents(state.total_buy_amount.cents().saturating_add(est_spend));
                    advance_wave(state, config.unlimited_cash, obs.cooldown_ticks);
                    Some(StabilizationAction {
                        side: Side::Buy,
                        price: Money::from_cents(price_cents),
                        qty,
                    })
                } else {
                    None
                }
            }
        }
        StabilizationMode::CoolDown => {
            // 与买盘严格对称的压盘纪律：
            // 1. 按日初可卖持仓的 max_daily_budget_bp 设对称单日减仓上限，且保留 20% 战略底仓；
            // 2. 按实际已卖出股数核对剩余额度，遇到极端逼空压不住时打完对称额度即自然收手。
            let base_sellable = state.day_start_sellable.max(obs.sellable_shares);
            let min_core_reserve = (base_sellable / 5 / lot) * lot;
            let available_above_reserve = obs.sellable_shares.saturating_sub(min_core_reserve);
            let daily_share_cap =
                ((u128::from(base_sellable) * u128::from(config.max_daily_budget_bp)
                    / u128::from(ETF_WEIGHT_TOTAL_BP))
                .min(u128::from(crate::orderbook::js_safe_u64::MAX)) as u64)
                    .max(lot);
            let actual_sold_today = state.day_start_sellable.saturating_sub(obs.sellable_shares);
            let remaining_daily_shares = daily_share_cap.saturating_sub(actual_sold_today);
            let max_slice = (daily_share_cap / 12).max(lot);
            let proportional_shares = ((u128::from(max_slice) * u128::from(sell_intensity_bp))
                / u128::from(ETF_WEIGHT_TOTAL_BP))
            .min(u128::from(crate::orderbook::js_safe_u64::MAX))
                as u64;
            let slice_shares = proportional_shares
                .max(lot)
                .min(remaining_daily_shares)
                .min(available_above_reserve);
            let qty = (slice_shares / lot) * lot;
            if qty >= lot {
                let raw_price = obs
                    .best_bid
                    .map(|bid| bid.cents().max(obs.observed_price.cents() - 2))
                    .unwrap_or(obs.observed_price.cents());
                let price_cents = raw_price.clamp(
                    obs.lower_limit.cents().max(1),
                    obs.upper_limit.cents().max(1),
                );
                let est_proceeds =
                    (i128::from(qty) * i128::from(price_cents)).min(i128::from(i64::MAX)) as i64;
                state.daily_sell_amount =
                    Money::from_cents(state.daily_sell_amount.cents().saturating_add(est_proceeds));
                state.total_sell_amount =
                    Money::from_cents(state.total_sell_amount.cents().saturating_add(est_proceeds));
                advance_wave(state, config.unlimited_cash, obs.cooldown_ticks);
                Some(StabilizationAction {
                    side: Side::Sell,
                    price: Money::from_cents(price_cents),
                    qty,
                })
            } else {
                None
            }
        }
        StabilizationMode::Rebalance => {
            // 温和回补至目标底仓：挂在买一或观察价附近，单拍最多动用日预算 1/10，且不超过持仓缺口。
            let deficit = config.target_shares.saturating_sub(obs.total_shares);
            let base_cash_cents = if config.unlimited_cash {
                STABILIZATION_UNLIMITED_REFERENCE_CASH_CENTS
            } else {
                state.day_start_cash.cents().max(0)
            };
            let daily_cap = (i128::from(base_cash_cents) * i128::from(config.max_daily_budget_bp)
                / i128::from(ETF_WEIGHT_TOTAL_BP)) as i64;
            let slice_budget = if config.unlimited_cash {
                (daily_cap / 10).max(1).min(obs.available_cash.cents())
            } else {
                let remaining_daily = daily_cap.saturating_sub(state.daily_buy_spent.cents());
                (daily_cap / 10)
                    .max(1)
                    .min(remaining_daily)
                    .min(obs.available_cash.cents())
            };
            if deficit < lot || slice_budget <= 0 {
                None
            } else {
                let raw_price = obs
                    .best_bid
                    .map(|bid| bid.cents().min(obs.observed_price.cents()))
                    .unwrap_or(obs.observed_price.cents());
                let price_cents = raw_price.clamp(
                    obs.lower_limit.cents().max(1),
                    obs.upper_limit.cents().max(1),
                );
                let unit_with_fee = i128::from(price_cents) * 1005 / 1000 + 1;
                let affordable = (i128::from(slice_budget) / unit_with_fee)
                    .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                    as u64;
                let qty = (affordable.min(deficit) / lot) * lot;
                if qty >= lot {
                    let est_spend = (i128::from(qty) * i128::from(price_cents))
                        .min(i128::from(i64::MAX)) as i64;
                    state.daily_buy_spent =
                        Money::from_cents(state.daily_buy_spent.cents().saturating_add(est_spend));
                    state.total_buy_amount =
                        Money::from_cents(state.total_buy_amount.cents().saturating_add(est_spend));
                    state.cooldown_ticks_remaining = obs.cooldown_ticks;
                    Some(StabilizationAction {
                        side: Side::Buy,
                        price: Money::from_cents(price_cents),
                        qty,
                    })
                } else {
                    None
                }
            }
        }
    };

    StabilizationDecision {
        next_mode: state.mode,
        inventory_exhausted: state.inventory_exhausted,
        action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::StockCode;
    use crate::etf::StabilizationPreset;

    fn sample_cfg() -> StabilizationFundConfig {
        StabilizationFundConfig::from_preset(
            StockCode("510300".to_string()),
            StabilizationPreset::Standard,
            Money::from_cents(100_000_000),
            100_000,
        )
    }

    fn base_obs(price: i64, prev_close: i64, cash: i64, sellable: u64) -> StabilizationObservation {
        StabilizationObservation {
            observed_price: Money::from_cents(price),
            prev_close: Money::from_cents(prev_close),
            lower_limit: Money::from_cents(prev_close * 9 / 10),
            upper_limit: Money::from_cents(prev_close * 11 / 10),
            best_bid: Some(Money::from_cents(price - 1)),
            best_ask: Some(Money::from_cents(price + 1)),
            available_cash: Money::from_cents(cash),
            total_shares: sellable,
            sellable_shares: sellable,
            avg_cost: Some(Money::from_cents(400)),
            lot_size: 100,
            cooldown_ticks: 0,
        }
    }

    #[test]
    fn finite_wave_bursts_continuously_then_pauses_while_unlimited_acts_every_tick() {
        // 1. 有限资金：连续发力 6 拍集中放量，随后停顿观察，避免机械“隔 2 拍打 1 下”
        let cfg = sample_cfg();
        let mut state = StabilizationState::new(Money::from_cents(400), cfg.initial_cash, 100_000);
        let mut obs = base_obs(380, 400, cfg.initial_cash.cents(), 100_000);
        obs.cooldown_ticks = 5;
        let mut actions = Vec::new();
        for _ in 0..8 {
            let d = evaluate_stabilization_step(&cfg, &mut state, obs.clone());
            actions.push(d.action.is_some());
        }
        assert_eq!(
            actions,
            vec![true, true, true, true, true, true, false, false]
        );

        // 2. 无限资金：忽略冷却停顿，每拍均可直接护盘
        let mut unlimited_cfg = sample_cfg();
        unlimited_cfg.unlimited_cash = true;
        let mut u_state = StabilizationState::new(
            Money::from_cents(400),
            Money::from_cents(crate::etf::STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS),
            100_000,
        );
        let mut u_obs = base_obs(
            380,
            400,
            crate::etf::STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS,
            100_000,
        );
        u_obs.cooldown_ticks = 10;
        for _ in 0..10 {
            let d = evaluate_stabilization_step(&unlimited_cfg, &mut u_state, u_obs.clone());
            assert!(d.action.is_some(), "无限资金模式每拍都应可护盘");
        }
    }

    #[test]
    fn cooldown_sell_respects_symmetric_daily_cap_and_core_reserve_floor() {
        let cfg = sample_cfg();
        let mut state = StabilizationState::new(Money::from_cents(400), cfg.initial_cash, 100_000);
        // 已经卖掉 25,000 股（触达 Standard max_daily_budget_bp = 25% 对称上限）→ 压不住就自然收手
        let d_capped = evaluate_stabilization_step(
            &cfg,
            &mut state,
            base_obs(430, 400, cfg.initial_cash.cents(), 75_000),
        );
        assert!(
            d_capped.action.is_none(),
            "达到对称单日压盘上限后应自然收手"
        );
    }

    #[test]
    fn cancelled_unfilled_bids_do_not_exhaust_daily_support_budget() {
        let cfg = sample_cfg();
        let mut state = StabilizationState::new(Money::from_cents(572), cfg.initial_cash, 100_000);
        // 即使历史记账 daily_buy_spent 已接近上限，但若之前挂单全部撤单未成交（available_cash 仍等于 day_start_cash），
        // 仍应继续按实际剩余预算托底护盘，不因虚耗额度而哑火。
        state.daily_buy_spent = Money::from_cents(cfg.initial_cash.cents());
        let obs = StabilizationObservation {
            observed_price: Money::from_cents(542), // -5.24%
            prev_close: Money::from_cents(572),
            lower_limit: Money::from_cents(515),
            upper_limit: Money::from_cents(629),
            best_bid: Some(Money::from_cents(542)),
            best_ask: Some(Money::from_cents(543)),
            available_cash: cfg.initial_cash,
            total_shares: 100_000,
            sellable_shares: 100_000,
            avg_cost: Some(Money::from_cents(572)),
            lot_size: 100,
            cooldown_ticks: 2,
        };
        let decision = evaluate_stabilization_step(&cfg, &mut state, obs);
        assert_eq!(decision.next_mode, StabilizationMode::Support);
        assert!(
            decision
                .action
                .is_some_and(|a| a.side == Side::Buy && a.qty >= 100),
            "撤单未成交后现金仍在，平准基金必须继续买入护盘"
        );
    }

    #[test]
    fn sharp_drop_triggers_support_buy() {
        let cfg = sample_cfg();
        let mut state =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        // 日内跌 -3.0%（400 -> 388，超过 -2.5% 阈值）
        let decision =
            evaluate_stabilization_step(&cfg, &mut state, base_obs(388, 400, 100_000_000, 100_000));
        assert_eq!(decision.next_mode, StabilizationMode::Support);
        let action = decision.action.expect("急跌必须触发托底买单");
        assert_eq!(action.side, Side::Buy);
        assert!(action.qty >= 100 && action.qty % 100 == 0);
    }

    #[test]
    fn sharp_surge_triggers_cooldown_sell_and_stops_cleanly_when_inventory_exhausted() {
        let cfg = sample_cfg();
        let mut state =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        // 日内涨 +4.0%（400 -> 416，超过 +3.0% 阈值）且有库存 -> 降温卖出
        let d1 =
            evaluate_stabilization_step(&cfg, &mut state, base_obs(416, 400, 100_000_000, 100_000));
        assert_eq!(d1.next_mode, StabilizationMode::CoolDown);
        assert_eq!(d1.action.expect("有库存时应降温卖出").side, Side::Sell);

        // 连续涨停后库存耗尽（sellable = 0） -> 必须自然停止卖出、标记 inventory_exhausted，绝不裸空
        let d2 = evaluate_stabilization_step(&cfg, &mut state, base_obs(440, 400, 140_000_000, 0));
        assert_eq!(d2.next_mode, StabilizationMode::Idle);
        assert!(d2.inventory_exhausted);
        assert!(d2.action.is_none());
    }

    #[test]
    fn high_plateau_with_zero_inventory_never_rebuy_at_top() {
        let cfg = sample_cfg();
        let mut state =
            StabilizationState::new(Money::from_cents(400), Money::from_cents(200_000_000), 0);
        // 股价暴涨后在高位（600）横盘企稳（昨收 600、现价 598，未触发急跌）
        state.anchor_price = Money::from_cents(580);
        let decision =
            evaluate_stabilization_step(&cfg, &mut state, base_obs(598, 600, 200_000_000, 0));
        assert_eq!(decision.next_mode, StabilizationMode::Idle);
        assert!(
            decision.action.is_none(),
            "高位横盘零持仓时绝不能为了恢复仓位而在高位接盘回补"
        );
    }

    #[test]
    fn protect_cost_prevents_selling_at_a_loss_during_rebound() {
        let cfg = sample_cfg();
        let mut state = StabilizationState::new(Money::from_cents(350), cfg.initial_cash, 100_000);
        // 成本 400，跌到 350 后反弹 +4% 到 364（低于成本 400）-> 成本保护生效，不亏本砸盘
        let decision =
            evaluate_stabilization_step(&cfg, &mut state, base_obs(364, 350, 100_000_000, 100_000));
        assert_eq!(decision.next_mode, StabilizationMode::Idle);
        assert!(decision.action.is_none());
    }

    #[test]
    fn day_end_updates_ema_anchor_and_resets_daily_counters() {
        let mut state = StabilizationState::new(
            Money::from_cents(400),
            Money::from_cents(100_000_000),
            100_000,
        );
        state.daily_buy_spent = Money::from_cents(5_000_000);
        state.mode = StabilizationMode::Support;
        state.on_day_end(
            Money::from_cents(421),
            Money::from_cents(95_000_000),
            112_000,
        );
        // (400 * 19 + 421 * 2 + 10) / 21 = 402
        assert_eq!(state.anchor_price, Money::from_cents(402));
        assert_eq!(state.daily_buy_spent, Money::ZERO);
        assert_eq!(state.mode, StabilizationMode::Idle);
    }

    #[test]
    fn rebalance_policy_gently_rebuys_to_target_at_high_plateau() {
        let mut cfg = sample_cfg();
        cfg.inventory_policy = StabilizationInventoryPolicy::RebalanceToTarget;
        cfg.target_shares = 100_000;
        let mut state =
            StabilizationState::new(Money::from_cents(580), Money::from_cents(200_000_000), 0);

        // 1. 高位企稳（600 -> 598，未触发暴跌也未触发过热）且当前持仓为 0 < 目标 100,000 -> 进入 Rebalance 温和回补
        let d1 = evaluate_stabilization_step(&cfg, &mut state, base_obs(598, 600, 200_000_000, 0));
        assert_eq!(d1.next_mode, StabilizationMode::Rebalance);
        let action = d1.action.expect("选择高位回补策略时，企稳期应分批买回底仓");
        assert_eq!(action.side, Side::Buy);
        assert!(action.qty >= 100 && action.qty <= 100_000);

        // 2. 持仓已回补至目标 100,000 后 -> 回到 Idle 停止买入
        let d2 =
            evaluate_stabilization_step(&cfg, &mut state, base_obs(598, 600, 150_000_000, 100_000));
        assert_eq!(d2.next_mode, StabilizationMode::Idle);
        assert!(d2.action.is_none());

        // 3. 若仍在过热急涨（+4%），绝不在过热态一边回补一边砸盘
        let d3 = evaluate_stabilization_step(&cfg, &mut state, base_obs(624, 600, 200_000_000, 0));
        assert_eq!(d3.next_mode, StabilizationMode::Idle);
        assert!(d3.inventory_exhausted);
        assert!(d3.action.is_none());
    }

    #[test]
    fn proportional_scaling_buys_and_sells_more_on_larger_moves_without_step_cliffs() {
        let cfg = sample_cfg();

        // 1. 跌得少买得少、跌得多买得多：-1.5% < -4.0% < -9.5%（跌停附近全速平抑）
        let mut s1 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_mild_drop =
            evaluate_stabilization_step(&cfg, &mut s1, base_obs(394, 400, 100_000_000, 100_000))
                .action
                .expect("-1.5% 应轻度比例买入");

        let mut s2 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_mid_drop =
            evaluate_stabilization_step(&cfg, &mut s2, base_obs(384, 400, 100_000_000, 100_000))
                .action
                .expect("-4.0% 应中度比例买入");

        let mut s3 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_crash =
            evaluate_stabilization_step(&cfg, &mut s3, base_obs(362, 400, 100_000_000, 100_000))
                .action
                .expect("-9.5% 跌停附近应大力度比例平抑");

        assert_eq!(a_mild_drop.side, Side::Buy);
        assert_eq!(a_mid_drop.side, Side::Buy);
        assert_eq!(a_crash.side, Side::Buy);
        assert!(
            a_mild_drop.qty < a_mid_drop.qty && a_mid_drop.qty < a_crash.qty,
            "买入量必须随跌幅单调递增：mild={}, mid={}, crash={}",
            a_mild_drop.qty,
            a_mid_drop.qty,
            a_crash.qty
        );

        // 2. 涨得少卖得少、涨得多卖得多：+1.5% < +5.0% < +10.0%
        let mut u1 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_mild_rise =
            evaluate_stabilization_step(&cfg, &mut u1, base_obs(406, 400, 100_000_000, 100_000))
                .action
                .expect("+1.5% 应轻度比例减仓");

        let mut u2 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_mid_rise =
            evaluate_stabilization_step(&cfg, &mut u2, base_obs(420, 400, 100_000_000, 100_000))
                .action
                .expect("+5.0% 应中度比例减仓");

        let mut u3 =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        let a_limit_up =
            evaluate_stabilization_step(&cfg, &mut u3, base_obs(440, 400, 100_000_000, 100_000))
                .action
                .expect("+10.0% 涨停应大力度比例平抑卖出");

        assert_eq!(a_mild_rise.side, Side::Sell);
        assert_eq!(a_mid_rise.side, Side::Sell);
        assert_eq!(a_limit_up.side, Side::Sell);
        assert!(
            a_mild_rise.qty < a_mid_rise.qty && a_mid_rise.qty < a_limit_up.qty,
            "卖出量必须随涨幅单调递增：mild={}, mid={}, limit_up={}",
            a_mild_rise.qty,
            a_mid_rise.qty,
            a_limit_up.qty
        );
    }

    #[test]
    fn unlimited_cash_mode_ignores_daily_budget_exhaustion_and_keeps_proportional_slices() {
        let mut cfg = sample_cfg();
        cfg.unlimited_cash = true;
        cfg.initial_cash =
            Money::from_cents(crate::etf::STABILIZATION_UNLIMITED_INITIAL_CASH_CENTS);
        let mut state =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, cfg.initial_shares);
        // 连续 30 拍满强度跌停托底：即使累计买入远超 100 亿 * 25% 参考日预算，仍持续出单不枯竭
        for step in 0..30 {
            let decision = evaluate_stabilization_step(
                &cfg,
                &mut state,
                base_obs(362, 400, cfg.initial_cash.cents(), cfg.initial_shares),
            );
            assert_eq!(decision.next_mode, StabilizationMode::Support);
            let action = decision
                .action
                .unwrap_or_else(|| panic!("无限资金模式第 {step} 拍不得因日预算耗尽而停止托底"));
            assert_eq!(action.side, Side::Buy);
            assert!(action.qty >= 100 && action.qty % 100 == 0);
        }
        assert!(
            state.daily_buy_spent.cents()
                > (STABILIZATION_UNLIMITED_REFERENCE_CASH_CENTS * 2500 / 10_000),
            "无限资金模式应允许突破参考日预算上限持续护盘"
        );
    }

    #[test]
    fn stabilization_cooldown_handles_inventory_above_u32_max() {
        let ten_billion: u64 = 10_000_000_000;
        let cfg = StabilizationFundConfig::from_preset(
            StockCode("510300".into()),
            StabilizationPreset::Standard,
            Money::from_cents(1_000_000_000_000),
            ten_billion,
        );
        let mut state =
            StabilizationState::new(Money::from_cents(400), cfg.initial_cash, ten_billion);
        // 急涨 +9% 触发 CoolDown，日预算 25% = 25 亿份，不因 u32 溢出
        let decision = evaluate_stabilization_step(
            &cfg,
            &mut state,
            base_obs(436, 400, cfg.initial_cash.cents(), ten_billion),
        );
        assert_eq!(decision.next_mode, StabilizationMode::CoolDown);
        let action = decision.action.expect("超 u32::MAX 持仓应正常触发降温卖出");
        assert_eq!(action.side, Side::Sell);
        assert!(action.qty > 100_000_000 && action.qty % 100 == 0);
    }
}
