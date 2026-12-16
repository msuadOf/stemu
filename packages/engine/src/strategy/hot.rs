//! 游资 decide 内核（动量/反转）。

use super::sizing::{a_share_scaled_buy_qty, remaining_cash_after_buy};
use super::*;

/// 游资 decide 内核（动量策略）。趋势窗口以完整交易分钟计，不受宿主 tick 密度影响。
///
/// 按趋势与量价强弱区分常规顺势与脉冲操作：
/// - 放量强势拉升：放大单量并上提吃掉上方卖盘形成短时间脉冲，若剩余现金充足则在脉冲价下方挂一笔整手垫单托底，防止买盘空虚导致股价快速回落；
/// - 放量强势砸盘：放大单量并下探砸掉下方买盘形成下跌脉冲，若仍有剩余可卖股数则在砸盘价上方挂一笔压单盖盘，防止卖盘空虚导致股价快速反抽；
/// - 常规顺势涨跌：按个体单笔规模主动吃对手一档。
pub(super) fn decide_hot(
    strategy: &StrategyData,
    market: &MarketView,
    own: &SelfView,
    config: &GameConfig,
) -> Vec<Intent> {
    let mut out = Vec::new();
    let mut available_cash = own.cash;
    for (code, sv) in &market.stocks {
        let p = &sv.recent_market_minute_prices;
        if p.len() < 2 {
            continue;
        }
        let start = p.len().saturating_sub(strategy.lookback);
        let first = p[start].cents() as f64;
        let last = p.last().unwrap().cents() as f64;
        if first <= 0.0 {
            continue;
        }
        let change = (last - first) / first;
        if change > strategy.trend_threshold
            && sv.relative_volume >= strategy.volume_confirmation
            && sv.order_book_imbalance > -0.50
        {
            // 卖盘已枯竭或价格已封死涨停时，游资停止继续叠加数万手封板买单。
            let base_ask = sv.best_ask.unwrap_or(sv.last_price).min(sv.max_buy_price);
            if sv.best_ask.is_none()
                && sv.last_price.cents() >= sv.daily_upper_limit.cents().saturating_sub(1)
            {
                continue;
            }
            let strong_impulse = change >= strategy.trend_threshold * 1.5
                && sv.relative_volume >= (strategy.volume_confirmation * 1.5).max(1.2)
                && sv.order_book_imbalance > 0.15;
            let (pulse_price, desired_primary) = if strong_impulse {
                let lifted =
                    Money::from_cents(base_ask.cents().saturating_add(2)).min(sv.max_buy_price);
                let qty = a_share_scaled_buy_qty(strategy.order_size, 3, 2, config.lot_size)
                    .unwrap_or(strategy.order_size);
                (lifted, qty)
            } else {
                (base_ask, strategy.order_size)
            };
            if let Some(qty) =
                affordable_buy_qty(desired_primary, pulse_price, available_cash, config)
            {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(pulse_price),
                    qty,
                });
                available_cash = remaining_cash_after_buy(available_cash, pulse_price, qty, config);

                // 强势脉冲拉升后，在脉冲价下方垫单托盘，防止买盘空虚导致股价快速回落。
                if strong_impulse {
                    let target_pad =
                        base_ask.min(Money::from_cents(pulse_price.cents().saturating_sub(1)));
                    let floor = sv
                        .best_bid
                        .unwrap_or(sv.min_sell_price)
                        .max(sv.min_sell_price)
                        .max(Money::from_cents(1));
                    let cushion_price = target_pad.max(floor).min(sv.max_buy_price);
                    if cushion_price < pulse_price {
                        if let Some(cushion_desired) =
                            a_share_scaled_buy_qty(strategy.order_size, 1, 2, config.lot_size)
                        {
                            if let Some(cushion_qty) = affordable_buy_qty(
                                cushion_desired,
                                cushion_price,
                                available_cash,
                                config,
                            ) {
                                out.push(Intent::PlaceLimit {
                                    code: *code,
                                    side: Side::Buy,
                                    price: LimitPrice::Fixed(cushion_price),
                                    qty: cushion_qty,
                                });
                                available_cash = remaining_cash_after_buy(
                                    available_cash,
                                    cushion_price,
                                    cushion_qty,
                                    config,
                                );
                            }
                        }
                    }
                }
            }
        } else if change < -strategy.trend_threshold {
            let sellable = own
                .positions
                .get(code)
                .map(|pp| pp.sellable_qty)
                .unwrap_or(0);
            if sellable == 0 {
                continue;
            }
            // 买盘已枯竭、严重卖压失衡或已逼近跌停时，游资停止继续往地板砸盘封死跌停。
            if sv.best_bid.is_none() || sv.order_book_imbalance < -0.55 {
                continue;
            }
            let base_bid = sv.best_bid.unwrap_or(sv.last_price).max(sv.min_sell_price);
            if base_bid.cents() <= sv.min_sell_price.cents().saturating_add(2) {
                continue;
            }
            let strong_dump = change <= -strategy.trend_threshold * 1.5
                && sv.relative_volume >= (strategy.volume_confirmation * 1.5).max(1.2)
                && sv.order_book_imbalance < -0.15;
            // 大资金游资出货拆为连续小单（1/6 ~ 1/4 基准规模）贴买一温和出货，
            // 避免高频观察叠加出数万手封单把股票按死在跌停板上。
            let dump_price = base_bid;
            let desired_primary = if strong_dump {
                a_share_scaled_buy_qty(strategy.order_size, 1, 6, config.lot_size)
                    .unwrap_or(strategy.order_size)
            } else {
                a_share_scaled_buy_qty(strategy.order_size, 1, 4, config.lot_size)
                    .unwrap_or(strategy.order_size)
            };
            // 若可卖股数大于主单需求，主单按整手卖出，留出余量挂上方小压单（遵守 A 股零股规则）。
            let primary_qty = if sellable > desired_primary {
                let lots_only = desired_primary - desired_primary % config.lot_size;
                (lots_only > 0).then_some(lots_only)
            } else {
                a_share_sell_qty(desired_primary, sellable)
            };
            if let Some(qty) = primary_qty {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(dump_price),
                    qty,
                });
                let remaining_sellable = sellable.saturating_sub(qty);
                if strong_dump && remaining_sellable > 0 {
                    // 仅在卖盘尚未严重失衡时在出货价上方挂一笔极小单（1/6 基准规模）控盘，避免叠成万手封单。
                    let target_cap =
                        base_bid.max(Money::from_cents(dump_price.cents().saturating_add(1)));
                    let ceiling = sv
                        .best_ask
                        .unwrap_or(sv.daily_upper_limit)
                        .min(sv.daily_upper_limit);
                    let cap_price = target_cap.min(ceiling).max(sv.min_sell_price);
                    if cap_price > dump_price {
                        if let Some(cap_desired) =
                            a_share_scaled_buy_qty(strategy.order_size, 1, 6, config.lot_size)
                        {
                            if let Some(cap_qty) = a_share_sell_qty(cap_desired, remaining_sellable)
                            {
                                out.push(Intent::PlaceLimit {
                                    code: *code,
                                    side: Side::Sell,
                                    price: LimitPrice::Fixed(cap_price),
                                    qty: cap_qty,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// 反转型游资：放量急跌时拆小单在买一温和收集筹码，放量急涨且已有可卖库存时兑现。
pub(super) fn decide_hot_reversal(
    strategy: &StrategyData,
    market: &MarketView,
    own: &SelfView,
    config: &GameConfig,
) -> Vec<Intent> {
    let mut out = Vec::new();
    let mut available_cash = own.cash;
    for (code, sv) in &market.stocks {
        let prices = &sv.recent_market_minute_prices;
        if prices.len() < 2 || sv.relative_volume < strategy.volume_confirmation {
            continue;
        }
        let start = prices.len().saturating_sub(strategy.lookback);
        let first = prices[start].cents() as f64;
        let last = prices.last().expect("non-empty price window").cents() as f64;
        if first <= 0.0 {
            continue;
        }
        let change = (last - first) / first;
        if change < -strategy.trend_threshold && sv.order_book_imbalance < 0.50 {
            let price = sv.best_bid.unwrap_or(sv.last_price).min(sv.max_buy_price);
            if let Some(qty) = a_share_scaled_buy_qty(strategy.order_size, 1, 3, config.lot_size)
                .and_then(|tranche| affordable_buy_qty(tranche, price, available_cash, config))
            {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Buy,
                    price: LimitPrice::Fixed(price),
                    qty,
                });
                available_cash = remaining_cash_after_buy(available_cash, price, qty, config);
            }
        } else if change > strategy.trend_threshold {
            let sellable = own
                .positions
                .get(code)
                .map(|position| position.sellable_qty)
                .unwrap_or(0);
            // 高位兑现收集的筹码：拆成 1/3 小单贴卖一温和派发，避免一次性砸崩股价。
            let desired = a_share_scaled_buy_qty(strategy.order_size, 1, 3, config.lot_size)
                .unwrap_or(strategy.order_size);
            if let Some(qty) = a_share_sell_qty(desired, sellable) {
                out.push(Intent::PlaceLimit {
                    code: *code,
                    side: Side::Sell,
                    price: LimitPrice::Fixed(
                        sv.best_ask.unwrap_or(sv.last_price).max(sv.min_sell_price),
                    ),
                    qty,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::buy_order_reservation;

    fn market_with_stock(
        prices: &[i64],
        best_bid: Option<i64>,
        best_ask: Option<i64>,
        relative_volume: f64,
        order_book_imbalance: f64,
    ) -> MarketView {
        let last = *prices.last().expect("非空价格序列");
        MarketView {
            stocks: [(
                StockId(0),
                StockView {
                    best_bid: best_bid.map(Money::from_cents),
                    best_ask: best_ask.map(Money::from_cents),
                    last_price: Money::from_cents(last),
                    max_buy_price: Money::from_cents(last * 11 / 10),
                    daily_upper_limit: Money::from_cents(last * 11 / 10),
                    min_sell_price: Money::from_cents(last * 9 / 10),
                    recent_prices: prices.iter().copied().map(Money::from_cents).collect(),
                    recent_market_minute_prices: prices
                        .iter()
                        .copied()
                        .map(Money::from_cents)
                        .collect(),
                    relative_volume,
                    order_book_imbalance,
                },
            )]
            .into(),
            tick: 10,
            market_minute: 5,
        }
    }

    #[test]
    fn hot_momentum_strong_impulse_sweeps_higher_with_larger_size_and_pads_cushion_bid() {
        let mut strategy = StrategyData::hot(3, 0.02, 400);
        strategy.volume_confirmation = 0.60;
        // 放量强势拉升：涨幅 +5% (>= 1.5 * 2%)、量比 1.6、买盘占优 (+0.30)。
        let market = market_with_stock(&[1000, 1020, 1050], Some(1049), Some(1051), 1.6, 0.30);
        let own = SelfView {
            cash: Money::from_cents(5_000_000),
            positions: BTreeMap::new(),
        };
        let config = GameConfig::proposed_defaults();
        let intents = decide_hot(&strategy, &market, &own, &config);

        assert_eq!(
            intents.len(),
            2,
            "强势脉冲拉升应包含主脉冲买单和下方垫单：{intents:?}"
        );
        match (&intents[0], &intents[1]) {
            (
                Intent::PlaceLimit {
                    side: Side::Buy,
                    price: LimitPrice::Fixed(pulse_price),
                    qty: pulse_qty,
                    ..
                },
                Intent::PlaceLimit {
                    side: Side::Buy,
                    price: LimitPrice::Fixed(cushion_price),
                    qty: cushion_qty,
                    ..
                },
            ) => {
                assert!(
                    pulse_price.cents() > 1051,
                    "强势脉冲主单应上提吃掉上方卖盘：{pulse_price:?}"
                );
                assert_eq!(*pulse_qty, 600, "强势脉冲主单应放大至 1.5 倍（整手）");
                assert!(
                    cushion_price.cents() < pulse_price.cents() && cushion_price.cents() >= 1049,
                    "垫单应挂在脉冲价下方托住盘口：{cushion_price:?}"
                );
                assert_eq!(*cushion_qty, 200, "垫单应为整手小单托底");
                let total_reserved =
                    buy_order_reservation(&config, *pulse_price, *pulse_qty, Money::ZERO)
                        .unwrap()
                        .add(
                            buy_order_reservation(
                                &config,
                                *cushion_price,
                                *cushion_qty,
                                Money::ZERO,
                            )
                            .unwrap(),
                        )
                        .unwrap();
                assert!(total_reserved <= own.cash, "两笔买单总预留不得超出可用现金");
            }
            _ => panic!("预期主脉冲限价买单 + 垫单限价买单：{intents:?}"),
        }
    }

    #[test]
    fn hot_momentum_skips_cushion_when_cash_only_covers_primary_order() {
        let mut strategy = StrategyData::hot(3, 0.02, 200);
        strategy.volume_confirmation = 0.60;
        let market = market_with_stock(&[1000, 1020, 1050], Some(1049), Some(1051), 1.6, 0.30);
        let config = GameConfig::proposed_defaults();
        let exact_primary =
            buy_order_reservation(&config, Money::from_cents(1053), 300, Money::ZERO).unwrap();
        let own = SelfView {
            cash: exact_primary,
            positions: BTreeMap::new(),
        };
        let intents = decide_hot(&strategy, &market, &own, &config);
        assert_eq!(
            intents.len(),
            1,
            "强势脉冲但资金仅够主单时不应超支发垫单：{intents:?}"
        );
    }

    #[test]
    fn hot_reversal_accumulates_dips_in_small_tranches_instead_of_full_size() {
        let mut strategy = StrategyData::hot(3, 0.02, 600);
        strategy.volume_confirmation = 0.60;
        let market = market_with_stock(&[1050, 1020, 1000], Some(999), Some(1001), 1.2, -0.10);
        let own = SelfView {
            cash: Money::from_cents(5_000_000),
            positions: BTreeMap::new(),
        };
        let config = GameConfig::proposed_defaults();
        let intents = decide_hot_reversal(&strategy, &market, &own, &config);

        assert!(
            matches!(
                intents.as_slice(),
                [Intent::PlaceLimit {
                    side: Side::Buy,
                    price: LimitPrice::Fixed(price),
                    qty: 200,
                    ..
                }] if price.cents() == 999
            ),
            "反转低吸收集筹码应拆成小单（600/3=200 股）挂买一温和等待：{intents:?}"
        );
    }

    #[test]
    fn hot_momentum_strong_dump_sweeps_lower_with_larger_size_and_caps_ask_above() {
        let mut strategy = StrategyData::hot(3, 0.02, 400);
        strategy.volume_confirmation = 0.60;
        // 放量强势砸盘：跌幅 -4.76% (<= -1.5 * 2%)、量比 1.6、卖盘占优 (-0.30)。
        let market = market_with_stock(&[1050, 1020, 1000], Some(999), Some(1001), 1.6, -0.30);
        let own = SelfView {
            cash: Money::from_cents(5_000_000),
            positions: [(
                StockId(0),
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1020)),
                },
            )]
            .into(),
        };
        let config = GameConfig::proposed_defaults();
        let intents = decide_hot(&strategy, &market, &own, &config);

        assert_eq!(
            intents.len(),
            2,
            "放量强势砸盘应包含主砸盘卖单和上方压单：{intents:?}"
        );
        match (&intents[0], &intents[1]) {
            (
                Intent::PlaceLimit {
                    side: Side::Sell,
                    price: LimitPrice::Fixed(dump_price),
                    qty: dump_qty,
                    ..
                },
                Intent::PlaceLimit {
                    side: Side::Sell,
                    price: LimitPrice::Fixed(cap_price),
                    qty: cap_qty,
                    ..
                },
            ) => {
                assert_eq!(
                    dump_price.cents(),
                    999,
                    "游资出货应贴买一温和卖出，不再暴力下砸 2 ticks：{dump_price:?}"
                );
                assert_eq!(
                    *dump_qty, 100,
                    "游资出货应拆为连续小单（400/6 保底 1 手 = 100 股），避免单笔大单砸盘"
                );
                assert!(
                    cap_price.cents() > dump_price.cents() && cap_price.cents() <= 1001,
                    "压单应挂在出货价上方压住盘口：{cap_price:?}"
                );
                assert_eq!(
                    *cap_qty, 100,
                    "压单应为整手极小单（400/6 保底 1 手 = 100 股）"
                );
                assert!(
                    *dump_qty + *cap_qty <= 1_000,
                    "两笔卖单总量不得超出可卖股数"
                );
            }
            _ => panic!("预期主砸盘限价卖单 + 上方压单限价卖单：{intents:?}"),
        }
    }

    #[test]
    fn hot_reversal_distributes_rallies_in_small_tranches_instead_of_full_size() {
        let mut strategy = StrategyData::hot(3, 0.02, 600);
        strategy.volume_confirmation = 0.60;
        let market = market_with_stock(&[1000, 1020, 1050], Some(1049), Some(1051), 1.2, 0.10);
        let own = SelfView {
            cash: Money::from_cents(5_000_000),
            positions: [(
                StockId(0),
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1000)),
                },
            )]
            .into(),
        };
        let config = GameConfig::proposed_defaults();
        let intents = decide_hot_reversal(&strategy, &market, &own, &config);

        assert!(
            matches!(
                intents.as_slice(),
                [Intent::PlaceLimit {
                    side: Side::Sell,
                    price: LimitPrice::Fixed(price),
                    qty: 200,
                    ..
                }] if price.cents() == 1051
            ),
            "反转高位派发应拆成小单（600/3=200 股）挂卖一温和出货：{intents:?}"
        );
    }
}
