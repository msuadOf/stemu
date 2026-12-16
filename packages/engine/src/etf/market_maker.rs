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
    pub target_inventory: u32,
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
    pub fn new(target_inventory: u32) -> Self {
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
    pub bid: Option<(Money, u32)>,
    /// 建议卖单价格与份数（可卖库存不足一手时为 None）。
    pub ask: Option<(Money, u32)>,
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
    pub qty: u32,
}

/// 计算做市商在当前 IOPV、库存与涨跌停约束下的双边报价计划。
///
/// - `current_inventory`：做市商当前持有的 ETF 总份额。
/// - `sellable_inventory`：做市商当前可卖出的 ETF 份额。
/// - `available_cash`：做市商当前可用现金。
/// - `lower_limit` / `upper_limit`：ETF 当日跌停价与涨停价。
pub fn compute_market_maker_quotes(
    config: &EtfMarketConfig,
    target_inventory: u32,
    iopv: Money,
    current_inventory: u32,
    sellable_inventory: u32,
    available_cash: Money,
    lower_limit: Money,
    upper_limit: Money,
    lot_size: u32,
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

    // 3. 按可用现金与可卖份额裁剪份数，向下取整到整手；预留 0.5% 费用缓冲避免 purse 校验失败。
    let lot = lot_size.max(1);
    let target_qty = (config.quote_order_qty / lot) * lot;
    let bid = if target_qty > 0 && bid_cents > 0 && bid_cents < ask_cents {
        let unit_cost_with_buffer = i128::from(bid_cents) * 1005 / 1000 + 1;
        let max_affordable_shares = if available_cash.cents() > 0 {
            (i128::from(available_cash.cents()) / unit_cost_with_buffer).min(i128::from(u32::MAX))
                as u32
        } else {
            0
        };
        let qty = (target_qty.min(max_affordable_shares) / lot) * lot;
        if qty >= lot {
            Some((Money::from_cents(bid_cents), qty))
        } else {
            None
        }
    } else {
        None
    };

    let ask = if target_qty > 0 && ask_cents > bid_cents {
        let qty = (target_qty.min(sellable_inventory) / lot) * lot;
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
    pub sellable_shares: u32,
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
    target_inventory: u32,
    current_inventory: u32,
    etf_iopv: Money,
    available_cash: Money,
    constituents: &[ConstituentHedgeSnap],
    lot_size: u32,
) -> Vec<HedgeIntent> {
    if !config.hedging_enabled || target_inventory == 0 || etf_iopv.cents() <= 0 {
        return Vec::new();
    }
    let delta_shares = i64::from(current_inventory) - i64::from(target_inventory);
    let threshold = (i64::from(target_inventory) / 20).max(i64::from(lot_size));
    if delta_shares.abs() < threshold {
        return Vec::new();
    }

    // 单次对冲目标名义金额 = 偏离份数 * 25% * IOPV
    let hedge_shares = (delta_shares.abs() / 4).max(i64::from(lot_size));
    let total_notional = i128::from(hedge_shares) * i128::from(etf_iopv.cents());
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
                let raw_qty =
                    (affordable_notional / unit_with_fee).min(i128::from(u32::MAX)) as u32;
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
                let raw_qty =
                    (leg_notional / i128::from(price_cents)).min(i128::from(u32::MAX)) as u32;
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
}
