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
            Some(t) if t > 0.0 => t,
            _ => continue,
        };
        let buy_price = sv.best_ask.unwrap_or(sv.last_price).min(sv.max_buy_price);
        let buy_quote = buy_price.cents() as f64;
        let sell_price = sv.best_bid.unwrap_or(sv.last_price).max(sv.min_sell_price);
        let sell_quote = sell_price.cents() as f64;
        let low = target * (1.0 - strategy.margin);
        let high = target * (1.0 + strategy.margin);
        if buy_quote < low {
            let discount = (target - buy_quote) / target;
            // 跌停厚封单时，机构仅在极端折价下才主动承接，避免无差别接飞刀。
            if sv.is_sealed_lower_limit()
                && sv.effective_limit_seal_ratio() >= 0.25
                && discount < strategy.margin * 4.0
            {
                continue;
            }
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
            let premium = (sell_quote - target) / target;
            // 涨停厚封单时，机构仅在显著高估时才主动兑现，避免首板封死时盲目砸板。
            if sv.is_sealed_upper_limit()
                && sv.effective_limit_seal_ratio() >= 0.25
                && premium < strategy.margin * 4.0
            {
                continue;
            }
            let divisor = if premium < strategy.margin * 2.0 {
                4
            } else if premium < strategy.margin * 4.0 {
                2
            } else {
                1
            };
            if let Some(qty) = a_share_tranche(order_size, divisor)
                .and_then(|tranche| a_share_sell_qty(tranche, sellable))
            {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(sell_price),
                    qty,
                });
            }
        } else if sell_quote >= target {
            // 股价虽未越过估值上沿，但该机构自身持仓成本较低、浮盈已丰厚时，按 1/4 小批兑现利润，
            // 与成本更高仍在持仓/建仓的同行自然形成高位分歧换手。
            if let Some(pos) = own.positions.get(code) {
                let profit_ok = pos
                    .cost_price
                    .filter(|c| c.cents() > 0)
                    .is_some_and(|c| {
                        (sell_quote - c.cents() as f64) / c.cents() as f64
                            >= (strategy.margin * 3.0).max(0.12)
                    });
                if profit_ok {
                    if let Some(qty) = a_share_tranche(order_size, 4)
                        .and_then(|tranche| a_share_sell_qty(tranche, pos.sellable_qty))
                    {
                        out.push(Intent::PlaceLimit {
                            code: *code,
                            side: Side::Sell,
                            price: LimitPrice::Fixed(sell_price),
                            qty,
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inst_staged_selling_distributes_gradually_instead_of_dumping_full_size() {
        let code = StockId(0);
        let strategy = StrategyData::inst(TargetPolicy::Fixed(Money::from_cents(1000)), 0.05, 400);
        let market = MarketView {
            stocks: [(
                code,
                StockView {
                    best_bid: Some(Money::from_cents(1070)),
                    best_ask: Some(Money::from_cents(1075)),
                    last_price: Money::from_cents(1070),
                    max_buy_price: Money::from_cents(1100),
                    daily_upper_limit: Money::from_cents(1100),
                    daily_lower_limit: Money::from_cents(900),
                    min_sell_price: Money::from_cents(900),
                    recent_prices: vec![Money::from_cents(1000), Money::from_cents(1070)],
                    recent_market_minute_prices: vec![
                        Money::from_cents(1000),
                        Money::from_cents(1070),
                    ],
                    relative_volume: 1.0,
                    order_book_imbalance: 0.0,
                    limit_seal_ratio: 0.0,
                },
            )]
            .into(),
            tick: 1,
            market_minute: 10,
        };
        let own = SelfView {
            cash: Money::from_cents(1_000_000),
            positions: [(
                code,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(900)),
                },
            )]
            .into(),
        };
        let intents = decide_inst(&strategy, &market, &own, &GameConfig::proposed_defaults());
        assert!(
            matches!(
                intents.as_slice(),
                [Intent::PlaceLimit { side: Side::Sell, qty: 100, .. }]
            ),
            "轻度溢价（+7%，< 2*margin）应分批止盈 1/4 仓（100股），而不是一次性全额砸出：{intents:?}"
        );
    }
}
