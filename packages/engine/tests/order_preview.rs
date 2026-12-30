//! 只从公开入口核对价格、单笔资金与整手预算。金额单位为分，数量为股或份。

use engine::runtime::fees::buy_purse_limit;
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
    }
}
