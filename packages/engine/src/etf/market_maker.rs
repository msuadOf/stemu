//! 宽基 ETF 基金公司（`AccountKind::EtfMarketMaker`）纯逻辑：只做有真实盘口依据的无风险套利。
//!
//! 设计原则（零库存、零风险）：
//! - 基金公司没有自有现金与自有库存，所有成份股和 ETF 都是代持，涨跌差价由 ETF 持有人承担；
//! - 不做两边常驻报价（价差报价必然持仓）：只有 ETF 盘口出现真实溢价买单才铸整篮并卖出，
//!   只有出现真实折价卖单才买入整篮并赎回；
//! - 只做纯函数决策与可序列化状态推进，不直接碰订单簿或现金账务，
//!   实际挂单/撤单、资金预留（purse）和股份守恒由引擎交易通道严格执行。

use crate::account::StockCode;
use crate::money::Money;
use crate::orderbook::Side;

use super::EtfMarketConfig;

/// 基金公司运行态（写入 `SaveSlot`，保证读档确定性）。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfMarketMakerState {
    /// 上次重报时的 IOPV（用于避免 IOPV 未变动时频繁撤挂）。
    #[ts(optional)]
    pub last_quoted_iopv: Option<Money>,
    /// 上次发出双边报价时的买一价/卖一价。
    #[ts(optional)]
    pub last_bid_price: Option<Money>,
    #[ts(optional)]
    pub last_ask_price: Option<Money>,
    /// 对冲冷却剩余 tick 数（防每拍连续发小额碎单）。
    pub hedge_cooldown_ticks: u32,
}

impl EtfMarketMakerState {
    /// 构造初始运行态（无任何库存）。
    pub fn new() -> Self {
        Self::default()
    }
}

/// 基金公司单次报价计划：仅在盘口存在真实套利单时才有值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketMakerQuotePlan {
    /// 折价套利买单价格与份数（盘口无折价卖单或凑不满一整篮时为 None）。
    pub bid: Option<(Money, u64)>,
    /// 溢价套利卖单价格与份数（盘口无溢价买单或无可卖份额时为 None）。
    pub ask: Option<(Money, u64)>,
}

/// 基金公司向成份股发出的对冲意图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HedgeIntent {
    /// 目标成份股代码。
    pub code: StockCode,
    /// 买卖方向。
    pub side: Side,
    /// 对冲限价（分）。
    pub price: Money,
    /// 对冲数量（100 股整数倍）。
    pub qty: u64,
}

/// 套利触发最小价差阈值（基点）：1 bp 即代表只要盘口存在任意 >= 1 分钱的无风险价差（买一 > IOPV 或卖一 < IOPV），
/// 基金公司即立刻按真实盘口深度吃掉套利空间，不设人为高门槛。
pub const ARB_TRIGGER_BP: i32 = 1;

/// 按现行大 A 连续竞价 2% 有效申报价格范围（价格笼子，兼顾 0.10 元最小跳档）计算买单最高合法价。
pub(crate) fn a_share_buy_cage_ceil(ref_cents: i64, low: i64, high: i64) -> i64 {
    let base = ref_cents.max(1);
    let pct_ceil = (i128::from(base) * 102) / 100;
    let abs_ceil = i128::from(base) + 10;
    pct_ceil
        .max(abs_ceil)
        .clamp(i128::from(low), i128::from(high)) as i64
}

/// 按现行大 A 连续竞价 2% 有效申报价格范围（价格笼子，兼顾 0.10 元最小跳档）计算卖单最低合法价。
fn a_share_sell_cage_floor(ref_cents: i64, low: i64, high: i64) -> i64 {
    let base = ref_cents.max(1);
    // 向上取整 98%（+99/100）确保严格满足 >= 基准价 * 98%
    let pct_floor = (i128::from(base) * 98 + 99) / 100;
    let abs_floor = (i128::from(base) - 10).max(1);
    pct_floor
        .min(abs_floor)
        .clamp(i128::from(low), i128::from(high)) as i64
}

/// 计算基金公司在当前盘口上的套利报价计划（只吃真实盘口深度，不做常驻双边报价）。
///
/// - 盘口买一高于 IOPV（溢价）：在 IOPV + 1 分（不超涨停、遵守卖出价格笼子）挂卖单，
///   数量 = min(溢价买单深度 `arb_bid_depth`, 可卖 ETF `sellable_inventory`)；
/// - 盘口卖一低于 IOPV（折价）：在 IOPV - 1 分（不低于跌停、遵守买入价格笼子）挂买单，
///   数量 = min(折价卖单深度 `arb_ask_depth`, 现金可承受份数)，允许按整手（`lot_size`）承接零碎折价买盘；
///   零头暂存通道账户（与 `substituted_constituents` 等额对冲），攒满 1 个最小篮子后即刻实物赎回。
/// - 其余情况不报价。
#[allow(clippy::too_many_arguments)]
pub fn compute_market_maker_quotes_with_book(
    iopv: Money,
    sellable_inventory: u64,
    available_cash: Money,
    lower_limit: Money,
    upper_limit: Money,
    etf_best_bid: Option<Money>,
    etf_best_ask: Option<Money>,
    arb_bid_depth: u64,
    arb_ask_depth: u64,
    basket_unit_shares: u64,
    lot_size: u64,
) -> MarketMakerQuotePlan {
    let iopv_cents = i128::from(iopv.cents().max(1));
    let low = lower_limit.cents().max(1);
    let high = upper_limit.cents().max(low);
    let lot = lot_size.max(1);

    let bid_premium_bp: i32 = etf_best_bid
        .filter(|b| b.cents() > iopv.cents())
        .map(|b| {
            let diff = i128::from(b.cents()) - iopv_cents;
            ((diff * 10_000) / iopv_cents).clamp(1, i128::from(i32::MAX)) as i32
        })
        .unwrap_or(0);
    let ask_discount_bp: i32 = etf_best_ask
        .filter(|a| a.cents() > 0 && a.cents() < iopv.cents())
        .map(|a| {
            let diff = iopv_cents - i128::from(a.cents());
            ((diff * 10_000) / iopv_cents).clamp(1, i128::from(i32::MAX)) as i32
        })
        .unwrap_or(0);

    // 溢价套利卖单：IOPV + 1 分，严格遵守大 A 2% 卖出价格笼子（基准为买一价）。
    let ask = if bid_premium_bp >= ARB_TRIGGER_BP {
        let iopv_ask = (iopv.cents().saturating_add(1)).clamp(low, high);
        let cage_floor = etf_best_bid
            .map(|b| a_share_sell_cage_floor(b.cents(), low, high))
            .unwrap_or(low);
        let ask_cents = iopv_ask.max(cage_floor);
        let qty = (arb_bid_depth.min(sellable_inventory) / lot) * lot;
        (qty >= lot).then(|| (Money::from_cents(ask_cents), qty))
    } else {
        None
    };

    // 折价套利买单：IOPV - 1 分，严格遵守大 A 2% 买入价格笼子（基准为卖一价）。
    let bid = if ask_discount_bp >= ARB_TRIGGER_BP {
        let iopv_bid = (iopv.cents().saturating_sub(1)).clamp(low, high);
        let cage_ceil = etf_best_ask
            .map(|a| a_share_buy_cage_ceil(a.cents(), low, high))
            .unwrap_or(high);
        let bid_cents = iopv_bid.min(cage_ceil);
        let unit_cost_with_buffer = i128::from(bid_cents) * 1005 / 1000 + 1;
        let max_affordable = if available_cash.cents() > 0 && bid_cents > 0 {
            (i128::from(available_cash.cents()) / unit_cost_with_buffer)
                .min(i128::from(crate::orderbook::js_safe_u64::MAX)) as u64
        } else {
            0
        };
        let qty = if basket_unit_shares > 0 {
            // 允许零碎折价买盘（按整手向下取整）：凑满 1 个最小篮子后由控制器实物赎回，未满部分净零敞口暂存。
            (arb_ask_depth.min(max_affordable) / lot) * lot
        } else {
            0
        };
        (qty >= lot && bid_cents > 0).then(|| (Money::from_cents(bid_cents), qty))
    } else {
        None
    };

    MarketMakerQuotePlan { bid, ask }
}

/// 单只成份股用于 PCF 精确双向套利对冲的行情与持仓快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstituentPcfSnap {
    pub code: StockCode,
    /// 每申购/赎回 1 个标准篮子所需的精确成份股股数（100 股整数倍，> 0）。
    pub shares_per_basket: u64,
    /// 该成份股当前最新价（分）。
    pub last_price: Money,
    /// 该成份股当前盘口买一价/卖一价（可选）。
    pub best_bid: Option<Money>,
    pub best_ask: Option<Money>,
    /// 该成份股当日跌停价与涨停价。
    pub lower_limit: Money,
    pub upper_limit: Money,
    /// 做市商当前持有的该成份股总股数（含当日买入，用于申购篮子缺口扣减）。
    pub held_shares: u64,
    /// 做市商当前可卖出的该成份股股数（已扣 T+1 冻结与在途卖单）。
    pub sellable_shares: u64,
}

/// 基金公司代持代管（Pass-Through）申购建仓引擎：
/// 当投资人买入扩容 ETF 份额后，基金公司已收到买方申购款（`available_cash`）并记账待买成份股缺口
/// `owed_by_code`；本函数将最多 95% 的代管现金严格按 `owed_by_code` 比例扫货买入所有未封涨停成份股，
/// 买到后由控制器立刻入库锁仓并冲减待买缺口。
pub fn compute_pass_through_constituent_buys(
    available_cash: Money,
    constituents: &[ConstituentPcfSnap],
    owed_by_code: &std::collections::BTreeMap<StockCode, u64>,
    lot_size: u64,
) -> Vec<HedgeIntent> {
    let buy_budget = i128::from(available_cash.cents().max(0)) * 95 / 100;
    if buy_budget <= 0 || constituents.is_empty() {
        return Vec::new();
    }
    let lot = lot_size.max(1);
    let is_limit_up_blocked = |item: &ConstituentPcfSnap| -> bool {
        let no_ask = item.best_ask.is_none_or(|p| p.cents() <= 0);
        let at_limit = item.last_price.cents() >= item.upper_limit.cents()
            || item
                .best_bid
                .is_some_and(|b| b.cents() >= item.upper_limit.cents());
        no_ask && at_limit
    };

    struct PendingLeg<'a> {
        item: &'a ConstituentPcfSnap,
        need: u64,
        price_cents: i64,
    }

    let mut legs = Vec::new();
    let mut total_est_cost: i128 = 0;
    for item in constituents {
        if is_limit_up_blocked(item) {
            continue;
        }
        let owed = owed_by_code.get(&item.code).copied().unwrap_or(0);
        let need = (owed.saturating_sub(item.held_shares) / lot) * lot;
        if need < lot {
            continue;
        }
        // 严格按大 A 2% 买入价格笼子上沿积极扫货，确保不被 PriceCageExceeded 拒单同时快速买齐成份股拉升 IOPV
        let ref_px = item
            .best_ask
            .filter(|p| p.cents() > 0)
            .or_else(|| item.best_bid.filter(|p| p.cents() > 0))
            .map(|p| p.cents())
            .unwrap_or(item.last_price.cents().max(1));
        let price_cents = a_share_buy_cage_ceil(
            ref_px,
            item.lower_limit.cents().max(1),
            item.upper_limit.cents().max(1),
        );
        let unit = i128::from(price_cents) * 1005 / 1000 + 1;
        let est_cost = i128::from(need) * unit;
        total_est_cost = total_est_cost.saturating_add(est_cost);
        legs.push(PendingLeg {
            item,
            need,
            price_cents,
        });
    }

    if legs.is_empty() || total_est_cost <= 0 {
        return Vec::new();
    }

    let mut remaining_budget = buy_budget;
    let mut intents = Vec::with_capacity(legs.len());
    for leg in legs {
        let unit = i128::from(leg.price_cents) * 1005 / 1000 + 1;
        let scaled_need = if total_est_cost <= buy_budget {
            leg.need
        } else {
            let scaled = (i128::from(leg.need) * buy_budget) / total_est_cost;
            (scaled.min(i128::from(crate::orderbook::js_safe_u64::MAX)) as u64 / lot) * lot
        };
        let max_aff =
            (remaining_budget / unit).min(i128::from(crate::orderbook::js_safe_u64::MAX)) as u64;
        let qty = (scaled_need.min(max_aff) / lot) * lot;
        if qty >= lot {
            remaining_budget = remaining_budget.saturating_sub(i128::from(qty) * unit);
            intents.push(HedgeIntent {
                code: leg.item.code.clone(),
                side: Side::Buy,
                price: Money::from_cents(leg.price_cents),
                qty,
            });
        }
    }
    intents
}

/// 有 ETF 盘口真实买单深度作依据的整篮数：`min(depth / basket_unit_shares, cap)`。
///
/// 不变量（见 `formal/etf_hedge_backing.smt2` 与 `kani_backing_proofs`）：
/// - 结果 × `basket_unit_shares` ≤ `depth`（绝不超出真实买单深度）；
/// - `depth < basket_unit_shares`（凑不满一整篮）或 `basket_unit_shares == 0` 时结果为 0。
pub fn backed_whole_baskets(depth: u64, basket_unit_shares: u64, cap: u64) -> u64 {
    if basket_unit_shares == 0 {
        return 0;
    }
    (depth / basket_unit_shares).min(cap)
}

/// 基于真实 PCF 篮子与实时 ETF 盘口折溢价的双向套利对冲引擎。
///
/// 双向传导机制：
/// - **正向溢价套利（ETF 盘口存在真实溢价买单）**：
///   按 PCF 精确比例计算目标篮子数，扣除做市商已有成份股持仓，只补齐短板股数以确保快速凑齐整篮子申购；
///   买入出价随盘口溢价幅度向上追价（最高至涨停价），将 ETF 买压 100% 真实传导至成份股，拉升 IOPV。
/// - **反向折价套利（赎回/释放所得的可卖成份股，基金公司不留库存）**：
///   按 PCF 精确比例（或可卖库存）积极卖出成份股，卖出出价随盘口折价幅度向下探价（最低至跌停价），
///   将 ETF 卖压 100% 真实传导至成份股，压低 IOPV。
#[allow(clippy::too_many_arguments)]
pub fn compute_pcf_arbitrage_intents(
    config: &EtfMarketConfig,
    etf_iopv: Money,
    etf_best_bid: Option<Money>,
    etf_best_ask: Option<Money>,
    arb_bid_depth: u64,
    available_cash: Money,
    basket_unit_shares: u64,
    constituents: &[ConstituentPcfSnap],
    lot_size: u64,
    price_cage_enabled: bool,
) -> Vec<HedgeIntent> {
    if !config.hedging_enabled
        || etf_iopv.cents() <= 0
        || basket_unit_shares == 0
        || constituents.is_empty()
    {
        return Vec::new();
    }

    let iopv_cents = i128::from(etf_iopv.cents().max(1));
    let bid_premium_bp: i32 = etf_best_bid
        .filter(|b| b.cents() > etf_iopv.cents())
        .map(|b| {
            let diff = i128::from(b.cents()) - iopv_cents;
            ((diff * 10_000) / iopv_cents).clamp(1, i128::from(i32::MAX)) as i32
        })
        .unwrap_or(0);
    let ask_discount_bp: i32 = etf_best_ask
        .filter(|a| a.cents() > 0 && a.cents() < etf_iopv.cents())
        .map(|a| {
            let diff = iopv_cents - i128::from(a.cents());
            ((diff * 10_000) / iopv_cents).clamp(1, i128::from(i32::MAX)) as i32
        })
        .unwrap_or(0);

    let lot = lot_size.max(1);
    let total_sellable_comp: u64 = constituents
        .iter()
        .map(|c| c.sellable_shares)
        .fold(0u64, u64::saturating_add);

    let is_premium_arb = bid_premium_bp >= ARB_TRIGGER_BP;
    let is_discount_arb = ask_discount_bp >= ARB_TRIGGER_BP;

    // 1. 仅当 ETF 盘口存在真实溢价买单时，才按 PCF 比例买入成份股凑篮子申购 ETF：
    //    - 做市商不持有自有库存，不存在“平价补库”；
    //    - 对冲篮子数 = 盘口真实溢价买单深度可对应的**整篮**数，凑不满一整篮则不挂单。
    if is_premium_arb {
        let mut target_baskets: u64 = backed_whole_baskets(arb_bid_depth, basket_unit_shares, 50);
        if target_baskets == 0 {
            return Vec::new();
        }

        // 追价幅度随溢价线性提升（按 120% 溢价幅度积极扫货，最高 2000 bp 直达涨停板，避免短板成份股滞涨凑不齐篮子）
        let chase_bp: i128 = i128::from((bid_premium_bp * 120 / 100).clamp(50, 2000));
        // 溢价套利动用最多 70% 可用现金，始终保留 ETF 买盘流动性
        let budget_pct: i128 = 70;
        let buy_budget = i128::from(available_cash.cents().max(0)) * budget_pct / 100;
        if buy_budget <= 0 {
            return Vec::new();
        }

        // 识别已封死涨停（无卖盘且价格达涨停板）的成份股：
        // - 若全部成份股都已封死涨停，无可买标的，直接返回空；
        // - 若仅部分成份股封死涨停，绝不向封板股挂无效买单（避免冻结现金挤占申购替代资金），
        //   而是先为封板股预留等额现金替代预算，仅买入未涨停成份股凑齐实物部分，交由托管库现金替代申购。
        let is_limit_up_blocked = |item: &ConstituentPcfSnap| -> bool {
            let no_ask = item.best_ask.is_none_or(|p| p.cents() <= 0);
            let at_limit = item.last_price.cents() >= item.upper_limit.cents()
                || item
                    .best_bid
                    .is_some_and(|b| b.cents() >= item.upper_limit.cents());
            no_ask && at_limit
        };
        let blocked_flags: Vec<bool> = constituents.iter().map(is_limit_up_blocked).collect();
        if blocked_flags.iter().all(|&b| b) {
            return Vec::new();
        }

        // 预先算出每只成份股的买入限价（开启大 A 价格笼子时，按上交所规则 3.3.14 基准价约束至笼子上沿，
        // 避免 PriceCageExceeded 拒单；关闭笼子时按 chase_bp 积极追价直达涨停板）
        let buy_prices: Vec<i64> = constituents
            .iter()
            .map(|item| {
                let low = item.lower_limit.cents().max(1);
                let high = item.upper_limit.cents().max(low);
                let ref_px = item
                    .best_ask
                    .filter(|p| p.cents() > 0)
                    .map(|p| p.cents().max(item.last_price.cents()))
                    .unwrap_or(item.last_price.cents());
                let raw = (i128::from(ref_px.max(1)) * (10_000 + chase_bp) + 5_000) / 10_000;
                let mut px = raw.clamp(i128::from(low), i128::from(high)) as i64;
                if price_cage_enabled {
                    let cage_ref = item
                        .best_ask
                        .filter(|p| p.cents() > 0)
                        .or_else(|| item.best_bid.filter(|p| p.cents() > 0))
                        .map(|p| p.cents())
                        .unwrap_or(item.last_price.cents().max(1));
                    px = px.min(a_share_buy_cage_ceil(cage_ref, low, high));
                }
                px
            })
            .collect();

        // 若全额 target_baskets 超出预算，同步向下缩减篮子数（同时计入未封板股买单成本 + 封板股现金替代预留）
        let cash_sub_for_baskets = |baskets: u64| -> i128 {
            constituents
                .iter()
                .zip(blocked_flags.iter())
                .filter(|(_, &blocked)| blocked)
                .map(|(item, _)| {
                    let target_shares = baskets.saturating_mul(item.shares_per_basket);
                    let gap = target_shares.saturating_sub(item.held_shares);
                    i128::from(gap) * i128::from(item.upper_limit.cents().max(1))
                })
                .sum()
        };
        let cost_for_baskets = |baskets: u64| -> i128 {
            let unblocked_cost: i128 = constituents
                .iter()
                .zip(buy_prices.iter())
                .zip(blocked_flags.iter())
                .filter(|(_, &blocked)| !blocked)
                .map(|((item, &px), _)| {
                    let target_shares = baskets.saturating_mul(item.shares_per_basket);
                    let gap = target_shares.saturating_sub(item.held_shares);
                    let unit = i128::from(px) * 1005 / 1000 + 1;
                    i128::from(gap) * unit
                })
                .sum();
            unblocked_cost.saturating_add(cash_sub_for_baskets(baskets))
        };
        while target_baskets > 1 && cost_for_baskets(target_baskets) > buy_budget {
            target_baskets -= 1;
        }

        // 先为封板成份股预留现金替代资金，避免买单把做市商可用现金吃光导致无法触发盘中现金替代申购
        let mut remaining_budget = buy_budget.saturating_sub(cash_sub_for_baskets(target_baskets));
        let mut intents = Vec::new();
        for ((item, &px), &blocked) in constituents
            .iter()
            .zip(buy_prices.iter())
            .zip(blocked_flags.iter())
        {
            if blocked || item.shares_per_basket == 0 || px <= 0 {
                continue;
            }
            let target_shares = target_baskets.saturating_mul(item.shares_per_basket);
            let gap = target_shares.saturating_sub(item.held_shares);
            if gap < lot {
                continue;
            }
            let unit_with_fee = i128::from(px) * 1005 / 1000 + 1;
            let max_affordable = (remaining_budget / unit_with_fee)
                .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                as u64;
            let qty = (gap.min(max_affordable) / lot) * lot;
            if qty >= lot {
                remaining_budget = remaining_budget.saturating_sub(i128::from(qty) * unit_with_fee);
                intents.push(HedgeIntent {
                    code: item.code.clone(),
                    side: Side::Buy,
                    price: Money::from_cents(px),
                    qty,
                });
            }
        }
        return intents;
    }

    // 2. 反向折价套利或持有赎回释放出的可卖成份股 → 卖出成份股压低 IOPV 并回笼现金
    //    基金公司不持有自有库存：凡是可卖成份股都来自托管释放/赎回，必须卖出回笼，不留敞口。
    if total_sellable_comp >= lot {
        let chase_bp: i128 = if is_discount_arb {
            i128::from((ask_discount_bp * 120 / 100).clamp(50, 2000))
        } else {
            30
        };
        let mut intents = Vec::new();
        for item in constituents {
            let qty = (item.sellable_shares / lot) * lot;
            if qty < lot || item.last_price.cents() <= 0 {
                continue;
            }
            let low = item.lower_limit.cents().max(1);
            let high = item.upper_limit.cents().max(low);
            let ref_px = item
                .best_bid
                .filter(|p| p.cents() > 0)
                .map(|p| p.cents().min(item.last_price.cents()))
                .unwrap_or(item.last_price.cents());
            let raw = (i128::from(ref_px.max(1)) * (10_000 - chase_bp)) / 10_000;
            let mut px = raw.clamp(i128::from(low), i128::from(high)) as i64;
            if price_cage_enabled {
                // 开启大 A 价格笼子时，按上交所规则 3.3.14 基准价（买一→卖一→最新价）约束至笼子下沿，
                // 避免折价缩容卖出成份股触发 PriceCageExceeded 拒单导致缩容卡死。
                let cage_ref = item
                    .best_bid
                    .filter(|p| p.cents() > 0)
                    .or_else(|| item.best_ask.filter(|p| p.cents() > 0))
                    .map(|p| p.cents())
                    .unwrap_or(item.last_price.cents().max(1));
                px = px.max(a_share_sell_cage_floor(cage_ref, low, high));
            }
            intents.push(HedgeIntent {
                code: item.code.clone(),
                side: Side::Sell,
                price: Money::from_cents(px),
                qty,
            });
        }
        return intents;
    }

    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::etf::EtfConstituentWeight;

    fn sample_config() -> EtfMarketConfig {
        EtfMarketConfig {
            etf_code: StockCode("510300".to_string()),
            constituents: vec![
                EtfConstituentWeight {
                    code: StockCode("600101".to_string()),
                    weight_bp: 6000,
                },
                EtfConstituentWeight {
                    code: StockCode("002156".to_string()),
                    weight_bp: 4000,
                },
            ],
            hedging_enabled: true,
        }
    }

    /// 报价核调用助手：参数依次为 iopv、可卖 ETF、现金、跌停、涨停、买一、卖一、溢价买单深度、折价卖单深度、篮子单位。
    #[allow(clippy::too_many_arguments)]
    fn quote(
        iopv: i64,
        sellable: u64,
        cash: i64,
        low: i64,
        high: i64,
        bid: Option<i64>,
        ask: Option<i64>,
        bid_depth: u64,
        ask_depth: u64,
        basket: u64,
    ) -> MarketMakerQuotePlan {
        compute_market_maker_quotes_with_book(
            Money::from_cents(iopv),
            sellable,
            Money::from_cents(cash),
            Money::from_cents(low),
            Money::from_cents(high),
            bid.map(Money::from_cents),
            ask.map(Money::from_cents),
            bid_depth,
            ask_depth,
            basket,
            100,
        )
    }

    #[test]
    fn pcf_arbitrage_skips_limit_up_constituent_and_reserves_cash_for_substitution() {
        let cfg = sample_config();
        let constituents = vec![
            // 600101 已封死涨停（无卖盘且价格达涨停）
            ConstituentPcfSnap {
                code: StockCode("600101".to_string()),
                shares_per_basket: 10_000,
                last_price: Money::from_cents(1100),
                best_bid: Some(Money::from_cents(1100)),
                best_ask: None,
                lower_limit: Money::from_cents(900),
                upper_limit: Money::from_cents(1100),
                held_shares: 0,
                sellable_shares: 0,
            },
            // 002156 正常交易中
            ConstituentPcfSnap {
                code: StockCode("002156".to_string()),
                shares_per_basket: 5_000,
                last_price: Money::from_cents(2000),
                best_bid: Some(Money::from_cents(1999)),
                best_ask: Some(Money::from_cents(2000)),
                lower_limit: Money::from_cents(1800),
                upper_limit: Money::from_cents(2200),
                held_shares: 0,
                sellable_shares: 0,
            },
        ];

        let intents = compute_pcf_arbitrage_intents(
            &cfg,
            Money::from_cents(400),
            Some(Money::from_cents(420)), // +5% 显著溢价
            Some(Money::from_cents(421)),
            1_000_000,
            Money::from_cents(50_000_000), // 50万元可用现金，足够买 1 篮子（约21万元）
            1_000_000,
            &constituents,
            100,
            false,
        );

        assert_eq!(
            intents.len(),
            1,
            "只应买入未封板的 002156，不应向涨停封死的 600101 挂买单"
        );
        assert_eq!(intents[0].code, StockCode("002156".to_string()));
        assert_eq!(intents[0].side, Side::Buy);
        assert_eq!(intents[0].qty, 5_000);
    }

    #[test]
    fn any_one_cent_premium_triggers_immediate_full_depth_ask() {
        // 哪怕只有 1 分钱溢价（iopv=500, 买一=501），有利可图就立刻吃光买盘深度
        let plan = quote(
            500,
            100_000,
            100_000_000,
            450,
            550,
            Some(501),
            Some(502),
            80_000,
            0,
            1_000_000,
        );
        assert_eq!(plan.ask, Some((Money::from_cents(501), 80_000)));
        assert_eq!(plan.bid, None);
    }

    #[test]
    fn premium_ask_sits_on_cage_floor_of_best_bid() {
        // 买一溢价 +4%：卖价严格落在买一 564 的 2% 卖出价格笼子下沿（553 分），避免 PriceCageExceeded 拒单
        let plan = quote(
            542,
            100_000,
            100_000_000,
            488,
            596,
            Some(564),
            Some(565),
            50_000,
            0,
            1_000_000,
        );
        assert_eq!(plan.ask, Some((Money::from_cents(553), 50_000)));
    }

    #[test]
    fn no_arbitrage_means_no_quotes_at_all() {
        // 零库存基金公司不做常驻双边报价：盘口围绕 IOPV 但无折溢价时一单都不挂
        let plan = quote(
            400,
            1_000_000,
            1_000_000_000,
            360,
            440,
            Some(399),
            Some(401),
            0,
            0,
            1_000_000,
        );
        assert_eq!(
            plan,
            MarketMakerQuotePlan {
                bid: None,
                ask: None
            }
        );
    }

    #[test]
    fn discount_bid_allows_odd_lot_orders_rounded_to_lot() {
        // 折价卖单深度 1_800_050：按整手（100）向下取整承接 1_800_000，不因非整篮拒挂
        let plan = quote(
            400,
            0,
            10_000_000_000,
            360,
            440,
            None,
            Some(360),
            0,
            1_800_050,
            1_000_000,
        );
        assert_eq!(plan.bid.unwrap().1, 1_800_000);
        assert_eq!(plan.ask, None);
        // 深度不足 1 整篮但 ≥ 1 手：仍挂出零碎折价买单
        let odd_lot = quote(
            400,
            0,
            10_000_000_000,
            360,
            440,
            None,
            Some(360),
            0,
            784_300,
            1_000_000,
        );
        assert_eq!(odd_lot.bid.unwrap().1, 784_300);
        // 深度不足 1 手：不挂
        let dust = quote(
            400,
            0,
            10_000_000_000,
            360,
            440,
            None,
            Some(360),
            0,
            99,
            1_000_000,
        );
        assert_eq!(dust.bid, None);
        // 现金限制（6_000_000 元，单价 3.70 元 + 手续费余量）：按现金可承受整手数向下取整
        let cash_limited = quote(
            400,
            0,
            600_000_000,
            360,
            440,
            None,
            Some(360),
            0,
            5_000_000,
            1_000_000,
        );
        let qty = cash_limited.bid.unwrap().1;
        assert_eq!(qty % 100, 0);
        assert!(qty > 1_000_000 && qty < 1_700_000);
    }

    #[test]
    fn premium_ask_never_exceeds_real_bid_depth_nor_sellable_inventory() {
        // 溢价买单深度 250_000、可卖 1_000_000 → 精准覆盖 250_000
        let prem = quote(
            400,
            1_000_000,
            1_000_000_000,
            360,
            440,
            Some(440),
            None,
            250_000,
            0,
            1_000_000,
        );
        assert_eq!(prem.ask.unwrap().1, 250_000);
        // 极端溢价但盘口仅 500 股买单：只挂 500，绝不虚挂放大
        let small = quote(
            279,
            1_000_000,
            0,
            171_684,
            209_836,
            Some(171_684),
            None,
            500,
            0,
            1_000_000,
        );
        assert_eq!(small.ask.unwrap().1, 500);
        // 可卖库存不足时按可卖库存封顶
        let capped = quote(
            400,
            100_000,
            0,
            360,
            440,
            Some(440),
            None,
            250_000,
            0,
            1_000_000,
        );
        assert_eq!(capped.ask.unwrap().1, 100_000);
        // 没有可卖库存：不挂（卖单必须有真实 ETF 来源）
        let none = quote(400, 0, 0, 360, 440, Some(440), None, 250_000, 0, 1_000_000);
        assert_eq!(none.ask, None);
    }

    #[test]
    fn pcf_arbitrage_buys_exact_shortfall_at_aggressive_price_on_premium() {
        let cfg = sample_config();
        // 基金公司零库存，只要 ETF 溢价 +15%（4.00 vs 4.60）且盘口有 1 整篮真实买单，
        // 做市商应立即按 PCF 比例追价买成份股（直冲涨停价），且扣除已持有的 600101 部分
        let snaps = vec![
            ConstituentPcfSnap {
                code: StockCode("600101".to_string()),
                shares_per_basket: 200_000,
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(999)),
                best_ask: Some(Money::from_cents(1001)),
                lower_limit: Money::from_cents(900),
                upper_limit: Money::from_cents(1100),
                held_shares: 150_000,
                sellable_shares: 0,
            },
            ConstituentPcfSnap {
                code: StockCode("002156".to_string()),
                shares_per_basket: 100_000,
                last_price: Money::from_cents(2000),
                best_bid: Some(Money::from_cents(1999)),
                best_ask: Some(Money::from_cents(2001)),
                lower_limit: Money::from_cents(1800),
                upper_limit: Money::from_cents(2200),
                held_shares: 0,
                sellable_shares: 0,
            },
        ];
        // 可用现金仅够买 1 篮子（约 2.75M 元预算，缺口 50k*11 + 100k*22 = 2.75M）
        let intents = compute_pcf_arbitrage_intents(
            &cfg,
            Money::from_cents(400),
            Some(Money::from_cents(460)),
            None,
            // 盘口真实溢价买单深度恰为 1 整篮（1_000_000 份）：无买单依据则不买（见 etf_hedge_backing 测试）
            1_000_000,
            Money::from_cents(500_000_000),
            1_000_000,
            &snaps,
            100,
            false,
        );
        assert_eq!(intents.len(), 2);
        assert_eq!(intents[0].side, Side::Buy);
        assert_eq!(intents[0].price, Money::from_cents(1100)); // 溢价 15% 直冲涨停扫货
        assert_eq!(intents[0].qty, 50_000); // 精确只补缺口 200k - 150k = 50k
        assert_eq!(intents[1].side, Side::Buy);
        assert_eq!(intents[1].price, Money::from_cents(2200));
        assert_eq!(intents[1].qty, 100_000);
    }

    #[test]
    fn pcf_arbitrage_sells_constituents_aggressively_on_discount() {
        let cfg = sample_config();
        let snaps = vec![
            ConstituentPcfSnap {
                code: StockCode("600101".to_string()),
                shares_per_basket: 200_000,
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(998)),
                best_ask: Some(Money::from_cents(1000)),
                lower_limit: Money::from_cents(900),
                upper_limit: Money::from_cents(1100),
                held_shares: 200_000,
                sellable_shares: 200_000,
            },
            ConstituentPcfSnap {
                code: StockCode("002156".to_string()),
                shares_per_basket: 100_000,
                last_price: Money::from_cents(2000),
                best_bid: Some(Money::from_cents(1998)),
                best_ask: Some(Money::from_cents(2000)),
                lower_limit: Money::from_cents(1800),
                upper_limit: Money::from_cents(2200),
                held_shares: 100_000,
                sellable_shares: 100_000,
            },
        ];
        // 折价 -12.5%（4.00 vs 3.50）→ 积极向下砸向跌停价卖出成份股
        let intents = compute_pcf_arbitrage_intents(
            &cfg,
            Money::from_cents(400),
            None,
            Some(Money::from_cents(350)),
            0,
            Money::from_cents(500_000_000),
            1_000_000,
            &snaps,
            100,
            false,
        );
        assert_eq!(intents.len(), 2);
        assert_eq!(intents[0].side, Side::Sell);
        assert_eq!(intents[0].price, Money::from_cents(900));
        assert_eq!(intents[0].qty, 200_000);
        assert_eq!(intents[1].side, Side::Sell);
        assert_eq!(intents[1].price, Money::from_cents(1800));
        assert_eq!(intents[1].qty, 100_000);
    }

    #[test]
    fn pcf_arbitrage_respects_a_share_price_cage_when_enabled() {
        let cfg = sample_config();
        let buy_snaps = vec![ConstituentPcfSnap {
            code: StockCode("600101".to_string()),
            shares_per_basket: 200_000,
            last_price: Money::from_cents(1000),
            best_bid: Some(Money::from_cents(999)),
            best_ask: Some(Money::from_cents(1000)),
            lower_limit: Money::from_cents(900),
            upper_limit: Money::from_cents(1100),
            held_shares: 0,
            sellable_shares: 0,
        }];
        // 开启价格笼子：即使 ETF 溢价 +15%，买入成份股限价也严格约束在卖一 1000 的 +2% 笼子上沿（1020 分）
        let buy_intents = compute_pcf_arbitrage_intents(
            &cfg,
            Money::from_cents(400),
            Some(Money::from_cents(460)),
            None,
            1_000_000,
            Money::from_cents(500_000_000),
            1_000_000,
            &buy_snaps,
            100,
            true,
        );
        assert_eq!(buy_intents.len(), 1);
        assert_eq!(buy_intents[0].side, Side::Buy);
        assert_eq!(buy_intents[0].price, Money::from_cents(1020));

        // 开启价格笼子：即使 ETF 折价 -12.5%，卖出释放成份股限价也严格约束在买一 1000 的 -2% 笼子下沿（980 分）
        let sell_snaps = vec![ConstituentPcfSnap {
            code: StockCode("600101".to_string()),
            shares_per_basket: 200_000,
            last_price: Money::from_cents(1000),
            best_bid: Some(Money::from_cents(1000)),
            best_ask: Some(Money::from_cents(1001)),
            lower_limit: Money::from_cents(900),
            upper_limit: Money::from_cents(1100),
            held_shares: 200_000,
            sellable_shares: 200_000,
        }];
        let sell_intents = compute_pcf_arbitrage_intents(
            &cfg,
            Money::from_cents(400),
            None,
            Some(Money::from_cents(350)),
            0,
            Money::ZERO,
            1_000_000,
            &sell_snaps,
            100,
            true,
        );
        assert_eq!(sell_intents.len(), 1);
        assert_eq!(sell_intents[0].side, Side::Sell);
        assert_eq!(sell_intents[0].price, Money::from_cents(980));
    }

    #[test]
    fn extreme_premium_with_iopv_below_lower_limit_still_emits_limit_down_ask() {
        // 复现用户实盘截图：ETF 昨收 23.60（跌停 21.24 / 涨停 25.96），IOPV = 4.45，买一 = 24.12（+442% 溢价）
        let plan = quote(
            445,
            2_000_000,
            0,
            2124,
            2596,
            Some(2412),
            Some(2413),
            500_000,
            0,
            1_000_000,
        );
        assert_eq!(
            plan.bid, None,
            "IOPV 远低于跌停价时不得在跌停价挂买单自成交"
        );
        // 严格落在大 A 2% 卖出价格笼子下沿（ceil(2412 * 0.98) = 2364），既不被拒单又能直接击穿买一 24.12
        assert_eq!(plan.ask, Some((Money::from_cents(2364), 500_000)));
    }

    #[test]
    fn extreme_discount_with_iopv_above_upper_limit_still_emits_limit_up_bid() {
        // 对称极端折价：ETF 涨停 5.50，IOPV = 8.00，卖一 = 5.40
        let plan = quote(
            800,
            0,
            1_000_000_000,
            450,
            550,
            Some(539),
            Some(540),
            0,
            200_000,
            100_000,
        );
        assert_eq!(
            plan.ask, None,
            "IOPV 远高于涨停价时不得在涨停价挂卖单自成交"
        );
        assert_eq!(plan.bid, Some((Money::from_cents(550), 200_000)));
    }

    #[test]
    fn market_maker_quotes_handle_quantities_above_u32_max() {
        let five_billion: u64 = 5_000_000_000;
        let plan = quote(
            100,
            five_billion,
            1_000_000_000_000,
            90,
            110,
            Some(105),
            Some(106),
            five_billion,
            0,
            1_000_000,
        );
        assert_eq!(
            plan.ask
                .expect("超 u32::MAX 溢价买盘深度应正常生成对应卖单")
                .1,
            five_billion
        );
    }
}

/// 源码级形式化验证入口（仅在 `cargo kani` 编译时启用，生产构建零开销）。
#[allow(unexpected_cfgs)]
#[cfg(kani)]
mod kani_backing_proofs {
    use super::backed_whole_baskets;

    /// 证明（有界域内）：整篮数不超出真实深度，且凑不满一整篮时为 0。
    #[kani::proof]
    fn kani_backed_baskets_never_exceed_depth_and_zero_when_short() {
        let depth: u64 = kani::any();
        let basket: u64 = kani::any();
        let cap: u64 = kani::any();
        // 有界域验证真实代码：全称 u64 版在 25 分钟内无法由 SAT 求解完成（64 位除法 + u128 乘法），
        // 任意输入的全称性质由 formal/etf_hedge_backing.smt2 的 Z3 证明覆盖。
        kani::assume(depth <= (1 << 24) && basket <= (1 << 12) && cap <= 64);
        let n = backed_whole_baskets(depth, basket, cap);
        assert!(n <= cap);
        if basket == 0 {
            assert!(n == 0);
        } else {
            assert!(u128::from(n) * u128::from(basket) <= u128::from(depth));
            if depth < basket {
                assert!(n == 0);
            }
        }
    }
}
