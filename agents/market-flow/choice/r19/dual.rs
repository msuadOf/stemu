//! 双账户试验独立核账。主动方向来自 Execution.side，受理不代表成交。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_fill_two_prices_and_passive_residual_are_distinct() {
        let mut order = Ticket::new(1, 504, true, Side::Buy, 6000);
        order.fill(1, 2000, 900, true);
        order.fill(1, 1000, 901, true);
        order.fill(2, 3000, 901, false);
        assert_eq!((order.active, order.filled, order.levels.len()), (3000,6000,2));
    }
    #[test]
    #[should_panic(expected="委托累计成交越界")]
    fn overfill_fails() {
        Ticket::new(1, 5, false, Side::Sell, 200).fill(2, 300, 900, false);
    }
    #[test]
    #[should_panic(expected="不能把在途旧单算作主动成交")]
    fn passive_is_not_active() {
        Ticket::new(1, 5, false, Side::Sell, 200).fill(2, 100, 900, true);
    }
    #[test]
    #[should_panic(expected="卖出超过隔夜底仓")]
    fn t1_disallows_intraday_resale() {
        validate((5000, 100), (5000,100), 200, 200, 0);
    }
    #[test]
    fn funded_round_trip_uses_overnight_shares() {
        validate((5000, 1000), (4998,1000), 200, 200, -2);
    }
}
