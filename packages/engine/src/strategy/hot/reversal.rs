//! 反转游资的分批兑现节奏，只使用已完成的分钟价格。

// 同一个涨幅窗口里，价格走平时只保留按本人趋势期限摊开的兑现意愿。
// 续涨与回落均为新的价格证据，恢复普通分批兑现规模。
pub(crate) fn sale_tranche(normal: u64, lookback: usize, previous: i64, last: i64) -> u64 {
    if previous == last {
        normal / lookback as u64
    } else {
        normal
    }
}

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
