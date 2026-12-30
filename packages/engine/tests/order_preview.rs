//! 只从公开入口核对价格、单笔资金与整手预算。金额单位为分，数量为股或份。

use engine::runtime::fees::buy_purse_limit;
use engine::session::order_preview::{DailyPriceLimits, OrderPreview, OrderPreviewError};
use engine::{GameConfig, Market, Money, SecurityCategory, StockId};

fn cents(value: i64) -> Money {
    Money::from_cents(value)
}

#[test]
fn daily_bounds_include_one_tick_even_when_the_ratio_rounds_away() {
    for (close, rate, tick, lower, upper) in [
        (1, 0.10, 1, 1, 2),
        (4, 0.10, 1, 3, 5),
        (15, 0.10, 1, 14, 17),
        (285, 0.10, 1, 257, 314),
        (1_000, 0.20, 1, 800, 1_200),
        (100, 0.05, 10, 90, 110),
    ] {
        let market = Market::new(StockId(0), cents(close), rate, cents(tick)).unwrap();
        assert_eq!(market.down_stop().unwrap(), cents(lower));
        assert_eq!(market.up_stop().unwrap(), cents(upper));
        let bounds = DailyPriceLimits::new(cents(close), rate, cents(tick)).unwrap();
        assert_eq!(
            (bounds.lower(), bounds.upper()),
            (cents(lower), cents(upper))
        );
    }
}

#[test]
fn reservation_uses_the_configured_minimum_per_order() {
    let config = GameConfig::proposed_defaults();
    for (price, qty, total) in [
        (1_000, 100, 100_501),
        (1_008, 200, 202_102),
        (1_100, 200, 220_502),
        (2_000, 2_000, 4_001_040),
    ] {
        let reserved = buy_purse_limit(&config, cents(price), qty, Money::ZERO).unwrap();
        assert_eq!(reserved, cents(total));
        let preview = ticket(SecurityCategory::MainBoard, price, Some(price));
        assert_eq!(preview.buy_cash(&config, qty).unwrap(), reserved);
    }
}

#[test]
fn category_caps_are_distinct_for_limit_and_market() {
    use SecurityCategory::*;
    for (category, limit, market) in [
        (MainBoard, 1_000_000, 1_000_000),
        (StMainBoard, 1_000_000, 1_000_000),
        (ChiNext, 300_000, 150_000),
        (BroadMarketEtf, 1_000_000, 1_000_000),
    ] {
        assert_eq!(category.max_order_qty(false), limit);
        assert_eq!(category.max_order_qty(true), market);
        for (price, cap) in [(Some(1_000), limit), (None, market)] {
            let preview = ticket(category, 1_000, price);
            assert_eq!(preview.max_qty(), u64::from(cap));
            assert_eq!(
                preview.max_sell_lots(u64::MAX, 0, 1).unwrap(),
                u64::from(cap) / 100
            );
        }
    }
}

fn ticket(category: SecurityCategory, close: i64, price: Option<i64>) -> OrderPreview {
    let bounds = DailyPriceLimits::new(cents(close), category.limit_pct(), cents(1)).unwrap();
    OrderPreview::new(category, bounds, price.map(cents)).unwrap()
}

#[test]
fn explicit_bounds_stay_inclusive_even_at_one_price() {
    for (lower, upper) in [(4, 4), (900, 1_100)] {
        let bounds = DailyPriceLimits::from_bounds(cents(lower), cents(upper)).unwrap();
        let at = |value| OrderPreview::new(SecurityCategory::MainBoard, bounds, Some(cents(value)));
        assert!(at(lower).is_ok() && at(upper).is_ok());
        for price in [lower - 1, upper + 1] {
            assert!(matches!(
                at(price),
                Err(OrderPreviewError::InvalidPrice { .. })
            ));
        }
    }
}

#[test]
fn invalid_or_overflowing_prices_are_not_adjusted_silently() {
    assert!(DailyPriceLimits::from_bounds(cents(10), cents(9)).is_err());
    assert!(DailyPriceLimits::from_bounds(Money::ZERO, cents(1)).is_err());
    for (close, rate, tick) in [
        (0, 0.1, 1),
        (100, 0.1, 0),
        (100, 0.12345, 1),
        (100, f64::NAN, 1),
        (100, 1.0, 1),
        (i64::MAX, 0.10, 1),
    ] {
        assert!(DailyPriceLimits::new(cents(close), rate, cents(tick)).is_err());
    }
}

#[test]
fn exact_cash_per_ticket_includes_fees_and_only_unconfirmed_orders() {
    let config = GameConfig::proposed_defaults();
    let limit = ticket(SecurityCategory::MainBoard, 1_008, Some(1_008));
    let market = ticket(SecurityCategory::MainBoard, 1_008, None);
    let cash = cents(202_102 * 3);
    assert_eq!(
        limit.max_buy_lots(&config, cash, Money::ZERO, 3).unwrap(),
        2
    );
    assert_eq!(limit.max_buy_lots(&config, cash, cents(1), 3).unwrap(), 1);
    assert_eq!(limit.max_buy_lots(&config, cash, cash, 1).unwrap(), 0);
    assert_eq!(
        market.max_buy_lots(&config, cash, Money::ZERO, 3).unwrap(),
        1
    );
    assert_eq!(market.buy_cash(&config, 200).unwrap(), cents(222_302));
}

#[test]
fn sell_capacity_only_uses_remaining_whole_lots() {
    let preview = ticket(SecurityCategory::ChiNext, 1_000, None);
    // 可卖 499 股已扣当日锁定与在簿占用。另有 100 股入队，余 399 股供两笔均分。
    assert_eq!(preview.max_sell_lots(499, 100, 2).unwrap(), 1);
    assert_eq!(preview.max_sell_lots(499, 0, 2).unwrap(), 2);
    assert_eq!(preview.max_sell_lots(499, 500, 1).unwrap(), 0);
}

#[test]
fn invalid_order_inputs_are_distinct_from_zero_capacity() {
    let config = GameConfig::proposed_defaults();
    let preview = ticket(SecurityCategory::ChiNext, 1_000, None);
    assert!(matches!(
        preview.max_buy_lots(&config, cents(1), Money::ZERO, 0),
        Err(OrderPreviewError::EmptyBatch)
    ));
    assert!(matches!(
        preview.max_sell_lots(1, 0, 0),
        Err(OrderPreviewError::EmptyBatch)
    ));
    for qty in [0, 99, 150_100] {
        assert!(preview.buy_cash(&config, qty).is_err());
    }
    assert!(preview
        .max_buy_lots(&config, cents(1), cents(-1), 1)
        .is_err());
}

#[test]
fn configured_fees_and_arithmetic_failures_are_visible() {
    let mut config = GameConfig::proposed_defaults();
    let preview = ticket(SecurityCategory::BroadMarketEtf, 1_000, Some(1_000));
    config.commission_rate = 0.10;
    config.commission_min = Money::ZERO;
    assert_eq!(preview.buy_cash(&config, 200).unwrap(), cents(220_002));
    assert_eq!(
        preview
            .max_buy_lots(&config, cents(220_002), Money::ZERO, 1)
            .unwrap(),
        2
    );
    config.commission_rate = f64::MAX;
    assert!(preview.buy_cash(&config, 100).is_err());
    assert!(preview
        .max_buy_lots(&config, cents(100_000), Money::ZERO, 1)
        .is_err());
}

#[test]
fn every_cent_of_the_reference_price_uses_the_market_rounding() {
    for rate in [0.05, 0.10, 0.20] {
        for close in 1..=1_000 {
            let market = Market::new(StockId(0), cents(close), rate, cents(1)).unwrap();
            let bounds = DailyPriceLimits::new(cents(close), rate, cents(1)).unwrap();
            assert_eq!(bounds.lower(), market.down_stop().unwrap());
            assert_eq!(bounds.upper(), market.up_stop().unwrap());
        }
    }
}

#[test]
fn buy_capacity_changes_at_the_exact_cent_of_each_order_reservation() {
    let config = GameConfig::proposed_defaults();
    for category in [SecurityCategory::MainBoard, SecurityCategory::ChiNext] {
        let market = Market::new(StockId(0), cents(1_000), category.limit_pct(), cents(1)).unwrap();
        for limit in [Some(1_000), None] {
            let preview = ticket(category, 1_000, limit);
            let price = limit.map(cents).unwrap_or(market.up_stop().unwrap());
            let cap = preview.max_qty() / 100;
            for lots in [1, 2, 20, 128, cap] {
                let cost = buy_purse_limit(&config, price, 100 * lots, Money::ZERO).unwrap();
                for count in [1, 3, u16::MAX] {
                    let required = cost.cents() * i64::from(count);
                    let capacity = |cash| {
                        preview
                            .max_buy_lots(&config, cents(cash), cents(17), count)
                            .unwrap()
                    };
                    assert_eq!(capacity(required + 17), lots);
                    assert_eq!(capacity(required + 16), lots - 1);
                    assert_eq!(capacity(i64::MAX), cap);
                }
            }
        }
    }
}
