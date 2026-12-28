//! 反转游资的分批兑现节奏，只使用已完成的分钟价格。

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_rally_is_not_another_impulse() {
        assert_eq!(sale_tranche(10_000, 20, 1100, 1100), 500);
        assert_eq!(sale_tranche(10_000, 20, 1099, 1100), 10_000);
        assert_eq!(sale_tranche(10_000, 20, 1100, 1099), 10_000);
        assert_eq!(sale_tranche(100, 20, 1100, 1100), 5);
    }
}
