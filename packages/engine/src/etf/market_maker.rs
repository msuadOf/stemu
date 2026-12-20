//! 宽基 ETF 做市商纯逻辑：IOPV 锚定双边报价、库存倾斜（Inventory Skew）与成份股联动对冲。
//!
//! 职责边界：
//! - 只做纯函数决策与可序列化状态推进，不直接碰订单簿或现金账务。
//! - 实际挂单/撤单、资金预留（purse）和股份守恒由引擎交易通道严格执行。

use crate::account::StockCode;
use crate::money::Money;
use crate::orderbook::Side;

use super::{EtfMarketConfig, ETF_WEIGHT_TOTAL_BP};

/// 做市商运行态（写入 `SaveSlot`，保证读档确定性）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfMarketMakerState {
    /// 初始目标 ETF 底仓份数（用于库存倾斜与对冲偏离基准）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub target_inventory: u64,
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
    /// 按初始底仓构造做市商运行态。
    pub fn new(target_inventory: u64) -> Self {
        Self {
            target_inventory,
            last_quoted_iopv: None,
            last_bid_price: None,
            last_ask_price: None,
            hedge_cooldown_ticks: 0,
        }
    }
}

/// 做市商单次双边报价计划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarketMakerQuotePlan {
    /// 建议买单价格与份数（现金不足一手时为 None）。
    pub bid: Option<(Money, u64)>,
    /// 建议卖单价格与份数（可卖库存不足一手时为 None）。
    pub ask: Option<(Money, u64)>,
    /// 经库存倾斜调整后的中心公允价。
    pub skewed_mid: Money,
}

/// 做市商向成份股发出的联动对冲意图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HedgeIntent {
    /// 目标成份股代码。
    pub code: StockCode,
    /// 买卖方向（ETF 库存低于目标说明被净买走 → 买入成份股传导买压；反之卖出成份股）。
    pub side: Side,
    /// 对冲限价（分）。
    pub price: Money,
    /// 对冲数量（100 股整数倍）。
    pub qty: u64,
}

/// 套利触发最小价差阈值（基点）：1 bp 即代表只要盘口存在任意 >= 1 分钱的无风险价差（买一 > IOPV 或卖一 < IOPV），
/// 做市商即立刻全深度吃光套利空间，不设人为高门槛。
pub const ARB_TRIGGER_BP: i32 = 1;

/// 极端折溢价套利时，做市商单拍相对常规 `quote_order_qty` 的最大放量倍数。
pub const ARB_MAX_QUOTE_MULTIPLIER: u32 = 500;

/// 计算做市商在当前 IOPV、库存与涨跌停约束下的双边报价计划（无盘口上下文兼容入口）。
///
/// - `current_inventory`：做市商当前持有的 ETF 总份额。
/// - `sellable_inventory`：做市商当前可卖出的 ETF 份额。
/// - `available_cash`：做市商当前可用现金。
/// - `lower_limit` / `upper_limit`：ETF 当日跌停价与涨停价。
pub fn compute_market_maker_quotes(
    config: &EtfMarketConfig,
    target_inventory: u64,
    iopv: Money,
    current_inventory: u64,
    sellable_inventory: u64,
    available_cash: Money,
    lower_limit: Money,
    upper_limit: Money,
    lot_size: u64,
) -> MarketMakerQuotePlan {
    compute_market_maker_quotes_with_book(
        config,
        target_inventory,
        iopv,
        current_inventory,
        sellable_inventory,
        available_cash,
        lower_limit,
        upper_limit,
        None,
        None,
        0,
        0,
        lot_size,
    )
}

/// 按现行大 A 连续竞价 2% 有效申报价格范围（价格笼子，兼顾 0.10 元最小跳档）计算买单最高合法价。
fn a_share_buy_cage_ceil(ref_cents: i64, low: i64, high: i64) -> i64 {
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

/// 计算做市商在当前 IOPV、库存、涨跌停及实时盘口买一/卖一约束下的双边报价与套利放量计划。
///
/// 当 ETF 盘口买一价显著高于 IOPV（溢价 ≥ 30 bp）时，结合盘口可套利买盘深度 `arb_bid_depth` 动态放大卖单供给量；
/// 当 ETF 盘口卖一价显著低于 IOPV（折价 ≥ 30 bp）时，结合盘口可套利卖盘深度 `arb_ask_depth` 动态放大买单承接量。
#[allow(clippy::too_many_arguments)]
pub fn compute_market_maker_quotes_with_book(
    config: &EtfMarketConfig,
    target_inventory: u64,
    iopv: Money,
    current_inventory: u64,
    sellable_inventory: u64,
    available_cash: Money,
    lower_limit: Money,
    upper_limit: Money,
    etf_best_bid: Option<Money>,
    etf_best_ask: Option<Money>,
    arb_bid_depth: u64,
    arb_ask_depth: u64,
    lot_size: u64,
) -> MarketMakerQuotePlan {
    let iopv_cents = i128::from(iopv.cents().max(1));
    let low = lower_limit.cents().max(1);
    let high = upper_limit.cents().max(low);

    // 1. 计算库存偏离比（定点数 [-10000, +10000] bp）：
    //    库存多于目标 → skew_bp > 0 → 中心价下移（促卖抑买）
    //    库存少于目标 → skew_bp < 0 → 中心价上移（促买抑卖）
    let skew_ratio_bp: i128 = if target_inventory == 0 {
        0
    } else {
        let diff = i128::from(current_inventory) - i128::from(target_inventory);
        let raw = diff * i128::from(ETF_WEIGHT_TOTAL_BP) / i128::from(target_inventory);
        raw.clamp(
            -i128::from(ETF_WEIGHT_TOTAL_BP),
            i128::from(ETF_WEIGHT_TOTAL_BP),
        )
    };
    let skew_adjust_bp =
        skew_ratio_bp * i128::from(config.inventory_skew_bp) / i128::from(ETF_WEIGHT_TOTAL_BP);
    let mid_cents = ((iopv_cents * (i128::from(ETF_WEIGHT_TOTAL_BP) - skew_adjust_bp)
        + i128::from(ETF_WEIGHT_TOTAL_BP) / 2)
        / i128::from(ETF_WEIGHT_TOTAL_BP))
    .clamp(i128::from(low), i128::from(high));

    // 2. 在中心价两侧按 half_spread_bp 展开买一/卖一，至少拉开 1 分价差（防止自成交）。
    let spread_bp = i128::from(config.half_spread_bp);
    let raw_bid = (mid_cents * (i128::from(ETF_WEIGHT_TOTAL_BP) - spread_bp))
        / i128::from(ETF_WEIGHT_TOTAL_BP);
    let raw_ask = (mid_cents * (i128::from(ETF_WEIGHT_TOTAL_BP) + spread_bp)
        + i128::from(ETF_WEIGHT_TOTAL_BP)
        - 1)
        / i128::from(ETF_WEIGHT_TOTAL_BP);

    let mut bid_cents = raw_bid.clamp(i128::from(low), i128::from(high)) as i64;
    let mut ask_cents = raw_ask.clamp(i128::from(low), i128::from(high)) as i64;
    if bid_cents >= ask_cents {
        if ask_cents < high {
            ask_cents = (bid_cents + 1).min(high);
        } else if bid_cents > low {
            bid_cents = (ask_cents - 1).max(low);
        }
    }

    // 3. 第一性原理无风险套利：只要盘口存在任意有利可图的价差（买一 > IOPV 或卖一 < IOPV），
    //    做市商不持方向性敞口，立刻在 IOPV ± 1 分处全深度吃光所有套利盘，并通过一二级市场申赎锁利回归净值。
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

    let mut allow_bid = true;
    let mut allow_ask = true;

    if bid_premium_bp >= ARB_TRIGGER_BP {
        // 盘口买一高于 IOPV：立刻在 IOPV + 1 分（不超过涨停）挂足额卖单吃光所有溢价买盘。
        // 同时严格遵守大 A 2% 卖出价格笼子（基准为买一价），避免极端溢价时卖单因超笼子被拒。
        let iopv_ask = (iopv.cents().saturating_add(1)).clamp(low, high);
        let cage_floor = etf_best_bid
            .map(|b| a_share_sell_cage_floor(b.cents(), low, high))
            .unwrap_or(low);
        ask_cents = iopv_ask.max(cage_floor);
        if ask_cents <= low || iopv.cents() < low {
            allow_bid = false;
        } else if bid_cents >= ask_cents {
            bid_cents = (ask_cents - 1).max(low);
        }
    } else if ask_discount_bp >= ARB_TRIGGER_BP {
        // 盘口卖一低于 IOPV：立刻在 IOPV - 1 分（不低于跌停）挂足额买单吃光所有折价卖盘。
        // 同时严格遵守大 A 2% 买入价格笼子（基准为卖一价），避免极端折价时买单因超笼子被拒。
        let iopv_bid = (iopv.cents().saturating_sub(1)).clamp(low, high);
        let cage_ceil = etf_best_ask
            .map(|a| a_share_buy_cage_ceil(a.cents(), low, high))
            .unwrap_or(high);
        bid_cents = iopv_bid.min(cage_ceil);
        if bid_cents >= high || iopv.cents() > high {
            allow_ask = false;
        } else if ask_cents <= bid_cents {
            ask_cents = (bid_cents + 1).min(high);
        }
    } else if iopv.cents() < low {
        // 常态下 IOPV 低于跌停价：仅挂跌停卖单（或笼子下沿）引导价格向净值回归，不挂高溢价买单
        allow_bid = false;
        let cage_floor = etf_best_bid
            .or(etf_best_ask)
            .map(|b| a_share_sell_cage_floor(b.cents(), low, high))
            .unwrap_or(low);
        ask_cents = low.max(cage_floor);
    } else if iopv.cents() > high {
        // 常态下 IOPV 高于涨停价：仅挂涨停买单（或笼子上沿）引导价格向净值回归，不挂深折价卖单
        allow_ask = false;
        let cage_ceil = etf_best_ask
            .or(etf_best_bid)
            .map(|a| a_share_buy_cage_ceil(a.cents(), low, high))
            .unwrap_or(high);
        bid_cents = high.min(cage_ceil);
    }

    let lot = lot_size.max(1);
    let base_target_qty = (config.quote_order_qty / lot) * lot;
    // 按盘口真实套利深度精准吃单（不人为按溢价倍数放大 500 倍去虚挂跌停封单）：
    // 盘口有多少真实溢价买单/折价卖单就吃掉多少，至少保持常规单边流动性 `base_target_qty`。
    let bid_target_qty = if ask_discount_bp >= ARB_TRIGGER_BP {
        base_target_qty.max(arb_ask_depth)
    } else {
        base_target_qty
    };
    let ask_target_qty = if bid_premium_bp >= ARB_TRIGGER_BP {
        base_target_qty.max(arb_bid_depth)
    } else {
        base_target_qty
    };

    // 4. 按可用现金与可卖份额裁剪份数，向下取整到整手；预留 0.5% 费用缓冲避免 purse 校验失败。
    let bid = if allow_bid
        && bid_target_qty > 0
        && bid_cents > 0
        && (!allow_ask || bid_cents < ask_cents)
    {
        let unit_cost_with_buffer = i128::from(bid_cents) * 1005 / 1000 + 1;
        let max_affordable_shares = if available_cash.cents() > 0 {
            (i128::from(available_cash.cents()) / unit_cost_with_buffer)
                .min(i128::from(crate::orderbook::js_safe_u64::MAX)) as u64
        } else {
            0
        };
        let qty = (bid_target_qty.min(max_affordable_shares) / lot) * lot;
        if qty >= lot {
            Some((Money::from_cents(bid_cents), qty))
        } else {
            None
        }
    } else {
        None
    };

    let ask = if allow_ask && ask_target_qty > 0 && (!allow_bid || ask_cents > bid_cents) {
        let qty = (ask_target_qty.min(sellable_inventory) / lot) * lot;
        if qty >= lot {
            Some((Money::from_cents(ask_cents), qty))
        } else {
            None
        }
    } else {
        None
    };

    MarketMakerQuotePlan {
        bid,
        ask,
        skewed_mid: Money::from_cents(mid_cents as i64),
    }
}

/// 单只成份股用于对冲计算的行情与持仓快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstituentHedgeSnap {
    pub code: StockCode,
    pub weight_bp: u32,
    /// 该成份股当前最新价（分）。
    pub last_price: Money,
    /// 该成份股当日跌停价与涨停价。
    pub lower_limit: Money,
    pub upper_limit: Money,
    /// 做市商当前持有的该成份股可卖股数。
    pub sellable_shares: u64,
}

/// 计算做市商的成份股联动对冲意图。
///
/// 传导原理（模拟一二级市场套利传导）：
/// - 当平准基金或市场大举买入 ETF 时，做市商卖出了大量 ETF，库存低于目标底仓（`delta < 0`），
///   现金增加；做市商按权重买入一篮子成份股，将买盘真实传导到大盘权重股。
/// - 反之，当市场恐慌抛售 ETF 给做市商时，做市商 ETF 库存高于目标底仓（`delta > 0`），
///   若做市商持有对应成份股可卖底仓，则按权重卖出成份股传导卖压。
/// - 仅当库存偏离超过 `5%`（至少 1 手）且冷却归零时触发，单次最多对冲偏离额的 25%。
pub fn compute_hedge_intents(
    config: &EtfMarketConfig,
    target_inventory: u64,
    current_inventory: u64,
    etf_iopv: Money,
    available_cash: Money,
    constituents: &[ConstituentHedgeSnap],
    lot_size: u64,
) -> Vec<HedgeIntent> {
    if !config.hedging_enabled || target_inventory == 0 || etf_iopv.cents() <= 0 {
        return Vec::new();
    }
    let delta_shares = i128::from(current_inventory) - i128::from(target_inventory);
    let threshold = (i128::from(target_inventory) / 20).max(i128::from(lot_size));
    if delta_shares.abs() < threshold {
        return Vec::new();
    }

    // 单次对冲目标名义金额 = 偏离份数 * 25% * IOPV
    let hedge_shares = (delta_shares.abs() / 4).max(i128::from(lot_size));
    let total_notional = hedge_shares.saturating_mul(i128::from(etf_iopv.cents()));
    let side = if delta_shares < 0 {
        // 做市商 ETF 卖多了 → 买入成份股对冲
        Side::Buy
    } else {
        // 做市商 ETF 买多了 → 卖出成份股对冲
        Side::Sell
    };

    // 买入对冲时，总支出不超过做市商当前可用现金的 30%，保证做市商始终保留 ETF 报价流动性。
    let mut remaining_buy_budget = i128::from(available_cash.cents().max(0)) * 30 / 100;
    let lot = lot_size.max(1);
    let mut intents = Vec::new();

    for item in constituents {
        if item.weight_bp == 0 || item.last_price.cents() <= 0 {
            continue;
        }
        let leg_notional =
            total_notional * i128::from(item.weight_bp) / i128::from(ETF_WEIGHT_TOTAL_BP);
        match side {
            Side::Buy => {
                // 略高于现价 0.3% 主动承接，但不超过涨停价；若现价已封涨停，仍挂涨停价（真实市场无法吃无卖盘的涨停股）。
                let price_cents = ((i128::from(item.last_price.cents()) * 1003 + 500) / 1000).clamp(
                    i128::from(item.lower_limit.cents().max(1)),
                    i128::from(item.upper_limit.cents().max(1)),
                ) as i64;
                let affordable_notional = leg_notional.min(remaining_buy_budget);
                let unit_with_fee = i128::from(price_cents) * 1005 / 1000 + 1;
                let raw_qty = (affordable_notional / unit_with_fee)
                    .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                    as u64;
                let qty = (raw_qty / lot) * lot;
                if qty >= lot {
                    let est_cost = i128::from(qty) * unit_with_fee;
                    remaining_buy_budget = remaining_buy_budget.saturating_sub(est_cost);
                    intents.push(HedgeIntent {
                        code: item.code.clone(),
                        side: Side::Buy,
                        price: Money::from_cents(price_cents),
                        qty,
                    });
                }
            }
            Side::Sell => {
                if item.sellable_shares < lot {
                    continue;
                }
                let price_cents = ((i128::from(item.last_price.cents()) * 997) / 1000).clamp(
                    i128::from(item.lower_limit.cents().max(1)),
                    i128::from(item.upper_limit.cents().max(1)),
                ) as i64;
                let raw_qty = (leg_notional / i128::from(price_cents))
                    .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                    as u64;
                let qty = (raw_qty.min(item.sellable_shares) / lot) * lot;
                if qty >= lot {
                    intents.push(HedgeIntent {
                        code: item.code.clone(),
                        side: Side::Sell,
                        price: Money::from_cents(price_cents),
                        qty,
                    });
                }
            }
        }
    }

    intents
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
/// - **正向溢价套利（ETF 价格 > IOPV 或做市商 ETF 库存低于目标）**：
///   按 PCF 精确比例计算目标篮子数，扣除做市商已有成份股持仓，只补齐短板股数以确保快速凑齐整篮子申购；
///   买入出价随盘口溢价幅度向上追价（最高至涨停价），将 ETF 买压 100% 真实传导至成份股，拉升 IOPV。
/// - **反向折价套利（ETF 价格 < IOPV 或做市商持有超额/赎回所得可卖成份股）**：
///   按 PCF 精确比例（或可卖库存）积极卖出成份股，卖出出价随盘口折价幅度向下探价（最低至跌停价），
///   将 ETF 卖压 100% 真实传导至成份股，压低 IOPV。
#[allow(clippy::too_many_arguments)]
pub fn compute_pcf_arbitrage_intents(
    config: &EtfMarketConfig,
    target_inventory: u64,
    current_etf_inventory: u64,
    etf_iopv: Money,
    etf_best_bid: Option<Money>,
    etf_best_ask: Option<Money>,
    arb_bid_depth: u64,
    available_cash: Money,
    basket_unit_shares: u64,
    constituents: &[ConstituentPcfSnap],
    lot_size: u64,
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
    let inv_excess = current_etf_inventory.saturating_sub(target_inventory);
    let total_sellable_comp: u64 = constituents
        .iter()
        .map(|c| c.sellable_shares)
        .fold(0u64, u64::saturating_add);

    let is_premium_arb = bid_premium_bp >= ARB_TRIGGER_BP;
    let is_discount_arb = ask_discount_bp >= ARB_TRIGGER_BP;
    let min_inv_trigger = lot.saturating_mul(10);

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

        // 预先算出每只成份股的买入限价
        let buy_prices: Vec<i64> = constituents
            .iter()
            .map(|item| {
                let ref_px = item
                    .best_ask
                    .filter(|p| p.cents() > 0)
                    .map(|p| p.cents().max(item.last_price.cents()))
                    .unwrap_or(item.last_price.cents());
                let raw = (i128::from(ref_px.max(1)) * (10_000 + chase_bp) + 5_000) / 10_000;
                raw.clamp(
                    i128::from(item.lower_limit.cents().max(1)),
                    i128::from(item.upper_limit.cents().max(1)),
                ) as i64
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
    if (is_discount_arb || inv_excess >= min_inv_trigger || total_sellable_comp >= lot)
        && total_sellable_comp >= lot
    {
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
            let ref_px = item
                .best_bid
                .filter(|p| p.cents() > 0)
                .map(|p| p.cents().min(item.last_price.cents()))
                .unwrap_or(item.last_price.cents());
            let raw = (i128::from(ref_px.max(1)) * (10_000 - chase_bp)) / 10_000;
            let px = raw.clamp(
                i128::from(item.lower_limit.cents().max(1)),
                i128::from(item.upper_limit.cents().max(1)),
            ) as i64;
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
            half_spread_bp: 25,
            quote_order_qty: 10_000,
            inventory_skew_bp: 100,
            hedging_enabled: true,
            market_maker_initial_cash: Money::from_cents(100_000_000),
            market_maker_initial_etf_shares: 100_000,
        }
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
            100_000,
            100_000,
            Money::from_cents(400),
            Some(Money::from_cents(420)), // +5% 显著溢价
            Some(Money::from_cents(421)),
            1_000_000,
            Money::from_cents(50_000_000), // 50万元可用现金，足够买 1 篮子（约21万元）
            1_000_000,
            &constituents,
            100,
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
    fn any_one_cent_premium_or_discount_triggers_immediate_full_depth_arbitrage() {
        let cfg = sample_config();
        // 哪怕只有 1 分钱溢价（iopv=500, best_bid=501, 仅 20bp < 旧30bp门槛），有利可图就立刻吃光买盘深度
        let plan = compute_market_maker_quotes_with_book(
            &cfg,
            200_000,
            Money::from_cents(500),
            100_000,
            100_000,
            Money::from_cents(100_000_000),
            Money::from_cents(450),
            Money::from_cents(550),
            Some(Money::from_cents(501)),
            Some(Money::from_cents(502)),
            80_000,
            0,
            100,
        );
        let (ask_px, ask_qty) = plan.ask.expect("1 分钱溢价也必须立刻挂卖单吃光");
        assert_eq!(ask_px, Money::from_cents(501));
        assert!(ask_qty >= 80_000, "卖单量应覆盖全部 80000 股溢价买盘深度");
    }

    #[test]
    fn low_inventory_premium_arbitrage_ignores_upward_skew_to_hit_overpriced_bid() {
        let cfg = sample_config();
        // 库存仅剩目标的一半（原本会触发 +50bp 向上偏斜抬高卖价），但盘口买一溢价 +4%
        let plan = compute_market_maker_quotes_with_book(
            &cfg,
            200_000,
            Money::from_cents(542),
            100_000,
            100_000,
            Money::from_cents(100_000_000),
            Money::from_cents(488),
            Money::from_cents(596),
            Some(Money::from_cents(564)), // +4.06% 溢价买一
            Some(Money::from_cents(565)),
            50_000,
            0,
            100,
        );
        let (ask_px, ask_qty) = plan.ask.expect("溢价套利必须挂出卖单砸穿溢价买盘");
        assert_eq!(
            ask_px.cents(),
            553,
            "卖价应严格落在买一 564 的大 A 2% 卖出价格笼子下沿（553分）以防 PriceCageExceeded 拒单并立即吃穿买一，实际 {}",
            ask_px.cents()
        );
        assert!(ask_qty >= 50_000, "卖单量应覆盖可套利买盘深度");
    }

    #[test]
    fn neutral_inventory_quotes_symmetrically_around_iopv() {
        let cfg = sample_config();
        let plan = compute_market_maker_quotes(
            &cfg,
            100_000,
            Money::from_cents(400),
            100_000,
            100_000,
            Money::from_cents(100_000_000),
            Money::from_cents(360),
            Money::from_cents(440),
            100,
        );
        assert_eq!(plan.skewed_mid, Money::from_cents(400));
        assert_eq!(plan.bid, Some((Money::from_cents(399), 10_000)));
        assert_eq!(plan.ask, Some((Money::from_cents(401), 10_000)));
    }

    #[test]
    fn high_inventory_skews_quotes_down_and_low_inventory_skews_up() {
        let cfg = sample_config();
        // 库存偏高（200% 目标）→ 中心价下移 1%（400 -> 396）
        let high_inv = compute_market_maker_quotes(
            &cfg,
            100_000,
            Money::from_cents(400),
            200_000,
            200_000,
            Money::from_cents(100_000_000),
            Money::from_cents(360),
            Money::from_cents(440),
            100,
        );
        assert_eq!(high_inv.skewed_mid, Money::from_cents(396));
        assert!(high_inv.bid.unwrap().0 < Money::from_cents(399));

        // 库存耗尽（0 持仓）→ 中心价上移 1%（400 -> 404），且无卖单（严格守恒）
        let zero_inv = compute_market_maker_quotes(
            &cfg,
            100_000,
            Money::from_cents(400),
            0,
            0,
            Money::from_cents(100_000_000),
            Money::from_cents(360),
            Money::from_cents(440),
            100,
        );
        assert_eq!(zero_inv.skewed_mid, Money::from_cents(404));
        assert!(zero_inv.ask.is_none());
        assert!(zero_inv.bid.unwrap().0 > Money::from_cents(400));
    }

    #[test]
    fn hedging_buys_constituents_when_etf_inventory_drops_below_target() {
        let cfg = sample_config();
        let snaps = vec![
            ConstituentHedgeSnap {
                code: StockCode("600101".to_string()),
                weight_bp: 6000,
                last_price: Money::from_cents(1000),
                lower_limit: Money::from_cents(900),
                upper_limit: Money::from_cents(1100),
                sellable_shares: 0,
            },
            ConstituentHedgeSnap {
                code: StockCode("002156".to_string()),
                weight_bp: 4000,
                last_price: Money::from_cents(2000),
                lower_limit: Money::from_cents(1800),
                upper_limit: Money::from_cents(2200),
                sellable_shares: 0,
            },
        ];
        // 做市商卖给国家队 40,000 份 ETF（库存 100,000 -> 60,000）
        let intents = compute_hedge_intents(
            &cfg,
            100_000,
            60_000,
            Money::from_cents(400),
            Money::from_cents(50_000_000),
            &snaps,
            100,
        );
        assert_eq!(intents.len(), 2);
        assert_eq!(intents[0].side, Side::Buy);
        assert_eq!(intents[1].side, Side::Buy);
        assert!(intents[0].qty > 0 && intents[0].qty % 100 == 0);
        assert!(intents[1].qty > 0 && intents[1].qty % 100 == 0);
    }

    #[test]
    fn premium_and_discount_match_exact_book_depth_without_artificial_wall_inflation() {
        let cfg = sample_config();
        // 溢价 +10% 且盘口真实溢价买单深度为 250_000 股 → 精准覆盖 250_000 股
        let prem_plan = compute_market_maker_quotes_with_book(
            &cfg,
            1_000_000,
            Money::from_cents(400),
            1_000_000,
            1_000_000,
            Money::from_cents(1_000_000_000),
            Money::from_cents(360),
            Money::from_cents(440),
            Some(Money::from_cents(440)),
            None,
            250_000,
            0,
            100,
        );
        assert_eq!(prem_plan.ask.unwrap().1, 250_000);
        assert_eq!(prem_plan.bid.unwrap().1, 10_000);

        // 极端溢价但盘口仅 500 股买单时，绝不按溢价倍数放大 500 倍虚挂封单，仅挂常规 quote_order_qty=10_000
        let small_depth_plan = compute_market_maker_quotes_with_book(
            &cfg,
            0,
            Money::from_cents(279),
            1_000_000,
            1_000_000,
            Money::ZERO,
            Money::from_cents(171_684),
            Money::from_cents(209_836),
            Some(Money::from_cents(171_684)),
            None,
            500,
            0,
            100,
        );
        assert_eq!(small_depth_plan.ask.unwrap().1, 10_000);

        // 折价 -10% 且盘口真实折价卖单深度为 180_000 股 → 精准覆盖 180_000 股
        let disc_plan = compute_market_maker_quotes_with_book(
            &cfg,
            1_000_000,
            Money::from_cents(400),
            1_000_000,
            1_000_000,
            Money::from_cents(1_000_000_000),
            Money::from_cents(360),
            Money::from_cents(440),
            None,
            Some(Money::from_cents(360)),
            0,
            180_000,
            100,
        );
        assert_eq!(disc_plan.bid.unwrap().1, 180_000);
        assert_eq!(disc_plan.ask.unwrap().1, 10_000);
    }

    #[test]
    fn pcf_arbitrage_buys_exact_shortfall_at_aggressive_price_on_premium() {
        let cfg = sample_config();
        // 即使库存尚未偏离（current == target），只要 ETF 溢价 +15%（4.00 vs 4.60）且盘口有 1 整篮真实买单，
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
            2_000_000,
            2_000_000,
            Money::from_cents(400),
            Some(Money::from_cents(460)),
            None,
            // 盘口真实溢价买单深度恰为 1 整篮（1_000_000 份）：无买单依据则不买（见 etf_hedge_backing 测试）
            1_000_000,
            Money::from_cents(500_000_000),
            1_000_000,
            &snaps,
            100,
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
            2_000_000,
            2_000_000,
            Money::from_cents(400),
            None,
            Some(Money::from_cents(350)),
            0,
            Money::from_cents(500_000_000),
            1_000_000,
            &snaps,
            100,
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
    fn extreme_premium_with_iopv_below_lower_limit_still_emits_limit_down_ask() {
        let cfg = sample_config();
        // 复现用户实盘截图：ETF 昨收 23.60（跌停 21.24 / 涨停 25.96），IOPV = 4.45，买一 = 24.12（+442% 溢价）
        let plan = compute_market_maker_quotes_with_book(
            &cfg,
            0,
            Money::from_cents(445),
            2_000_000,
            2_000_000,
            Money::ZERO,
            Money::from_cents(2124),
            Money::from_cents(2596),
            Some(Money::from_cents(2412)),
            Some(Money::from_cents(2413)),
            500_000,
            0,
            100,
        );
        assert_eq!(
            plan.bid, None,
            "IOPV 远低于跌停价时不得在跌停价挂买单自成交"
        );
        let (ask_px, ask_qty) = plan
            .ask
            .expect("IOPV 低于跌停价且盘口存在巨幅溢价时必须挂合法笼子卖单砸盘套利");
        // 严格落在大 A 2% 卖出价格笼子下沿（ceil(2412 * 0.98) = 2364），既不被拒单又能直接击穿买一 24.12
        assert_eq!(ask_px, Money::from_cents(2364));
        assert!(
            ask_qty >= 500_000,
            "卖单数量必须覆盖盘口溢价买盘深度，实际 {ask_qty}"
        );
    }

    #[test]
    fn extreme_discount_with_iopv_above_upper_limit_still_emits_limit_up_bid() {
        let cfg = sample_config();
        // 对称极端折价：ETF 涨停 5.50，IOPV = 8.00，卖一 = 5.40
        let plan = compute_market_maker_quotes_with_book(
            &cfg,
            0,
            Money::from_cents(800),
            0,
            0,
            Money::from_cents(1_000_000_000),
            Money::from_cents(450),
            Money::from_cents(550),
            Some(Money::from_cents(539)),
            Some(Money::from_cents(540)),
            0,
            200_000,
            100,
        );
        assert_eq!(
            plan.ask, None,
            "IOPV 远高于涨停价时不得在涨停价挂卖单自成交"
        );
        let (bid_px, bid_qty) = plan
            .bid
            .expect("IOPV 高于涨停价且盘口存在折价时必须挂涨停/笼子上沿买单扫货套利");
        assert_eq!(bid_px, Money::from_cents(550));
        assert!(
            bid_qty >= 200_000,
            "买单数量必须覆盖盘口折价卖盘深度，实际 {bid_qty}"
        );
    }

    #[test]
    fn market_maker_quotes_handle_quantities_above_u32_max() {
        let cfg = sample_config();
        let five_billion: u64 = 5_000_000_000;
        let plan = compute_market_maker_quotes_with_book(
            &cfg,
            five_billion,
            Money::from_cents(100),
            five_billion,
            five_billion,
            Money::from_cents(1_000_000_000_000),
            Money::from_cents(90),
            Money::from_cents(110),
            Some(Money::from_cents(105)),
            Some(Money::from_cents(106)),
            five_billion,
            0,
            100,
        );
        let (_, ask_qty) = plan
            .ask
            .expect("超 u32::MAX 溢价买盘深度应正常生成对应卖单");
        assert_eq!(ask_qty, five_billion);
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
