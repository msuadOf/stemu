//! 机构高抛底仓时，按本次拟卖量相对可见买一的大小估计即时冲击。
// 游戏假设：对手一档能承接的数量越少，本人越倾向于等待。
// 只改变自由高抛的主动意愿，风险减仓和计划子单不经过这里。
pub(super) fn willingness(base: f64, sale: u64, bid: u64) -> f64 {
    debug_assert!(sale > 0);
    base * (bid as f64 / (bid as f64 + sale as f64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_sale_or_thinner_bid_makes_discretionary_sale_less_attractive() {
        let base = 0.6;
        let thin = willingness(base, 2_000, 2_000);
        assert_eq!(thin, 0.3);
        assert!(willingness(base, 1_000, 2_000) > thin);
        assert!(willingness(base, 2_000, 1_000) < thin);
        assert!(willingness(base, 20_000, 100) > 0.0);
        assert_eq!(willingness(base, 100, 0), 0.0);
        assert_eq!(willingness(0.0, 100, u64::MAX), 0.0);
        assert_eq!(willingness(base, u64::MAX, u64::MAX), thin);
    }
}
