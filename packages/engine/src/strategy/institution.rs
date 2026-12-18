//! 机构 decide 内核（显式目标价策略：Fixed/DriftUp）。

use super::*;

use super::sizing::a_share_tranche;
use super::value::target_cents;

/// 机构 decide 内核：按可成交报价试探并随折价分档加仓。
/// DriftUp 使用权威标准交易分钟，不维护策略私有时钟。
/// 共同 V 已删除——目标价只来自显式 TargetPolicy，不读任何隐藏价值。
pub(super) fn decide_inst(
    strategy: &StrategyData,
    market: &MarketView,
    own: &SelfView,
    config: &GameConfig,
) -> Vec<Intent> {
    let mut out = Vec::new();
    let order_size = u64::from(strategy.order_size);
    for (code, sv) in &market.stocks {
        let target = match target_cents(
            &strategy.target_policy,
            market.market_minute.saturating_add(1),
        ) {
            Some(t) => t,
            None => continue,
        };
        let buy_price = sv.best_ask.unwrap_or(sv.last_price).min(sv.max_buy_price);
        let buy_quote = buy_price.cents() as f64;
        let sell_price = sv.best_bid.unwrap_or(sv.last_price).max(sv.min_sell_price);
        let sell_quote = sell_price.cents() as f64;
        let low = target * (1.0 - strategy.margin);
        let high = target * (1.0 + strategy.margin);
        if buy_quote < low {
            let discount = (target - buy_quote) / target;
            let divisor = if discount < strategy.margin * 2.0 {
                4
            } else if discount < strategy.margin * 4.0 {
                2
            } else {
                1
            };
            if let Some(qty) = a_share_tranche(order_size, divisor)
                .and_then(|qty| affordable_buy_qty(qty, buy_price, own.cash, config))
            {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(buy_price),
                    qty,
                });
            }
        } else if sell_quote > high {
            let sellable = own.positions.get(code).map(|p| p.sellable_qty).unwrap_or(0);
            if let Some(qty) = a_share_sell_qty(order_size, sellable) {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(sell_price),
                    qty,
                });
            }
        }
    }
    out
}
