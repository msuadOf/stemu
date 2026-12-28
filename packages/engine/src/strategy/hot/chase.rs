//! 动量游资对本次追价成本的判断，价格均为分。
pub(super) fn ceiling(observation: i64, first: i64, last: i64, intervals: usize) -> i64 {
    // 趋势向上且至少有一个完整分钟间隔。保留不足一分的预期，向上取整。
    debug_assert!(first > 0 && last > first && intervals > 0);
    let drift = (last - first) as u64;
    observation.saturating_add(drift.div_ceil(intervals as u64) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premium_uses_only_one_minute_of_observed_drift() {
        assert_eq!(ceiling(4100, 3900, 4100, 19), 4111);
        assert_eq!(ceiling(4100, 3900, 4100, 4), 4150);
        assert_eq!(ceiling(4100, 4099, 4100, 19), 4101);
        assert_eq!(ceiling(i64::MAX - 1, 3900, 4100, 19), i64::MAX);
    }
}
