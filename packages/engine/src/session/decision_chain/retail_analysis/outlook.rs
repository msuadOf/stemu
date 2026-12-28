// 游戏假设：半小时已有正收益后，五日跌幅越大，越愿意参考技术修复。
// 本人越重趋势，越需要更大的跌幅才改变看法。只读取认知权重，
// 300 bp 沿用短期趋势的归一化尺度。半小时信号本身仍按实测值评分。
pub(super) fn outlook(
    thirty: Option<i32>,
    five: Option<i32>,
    trend: u32,
    technical: u32,
) -> Option<i32> {
    let observed = five?;
    if observed >= 0 || thirty.is_none_or(|value| value <= 0) || trend == 0 || technical == 0 {
        return five;
    }
    let continuation = i128::from(trend) * 300;
    let recovery = i128::from(technical) * i128::from(observed.unsigned_abs());
    Some((i128::from(observed) * (continuation - recovery) / (continuation + recovery)) as i32)
}

#[cfg(test)]
mod tests {
    use super::outlook;

    #[test]
    fn opinions_can_diverge_without_switching_profiles() {
        let opinion = |five, trend, tech| outlook(Some(1), Some(five), trend, tech).unwrap();
        assert!(opinion(-600, 1000, 1500) > 0);
        assert!(opinion(-600, 4500, 2000) < 0);
        assert!(opinion(-100, 1000, 1500) < 0);
        assert_eq!(opinion(500, 1000, 1500), 500);
        assert_eq!(opinion(-300, 1000, 1000), 0);
    }

    #[test]
    fn missing_history_declining_tape_and_zero_weights_do_not_imply_a_turn() {
        for short in [None, Some(-1), Some(0)] {
            assert_eq!(outlook(short, Some(-600), 1000, 1500), Some(-600));
        }
        assert_eq!(outlook(Some(0), None, 1000, 1500), None);
        for (trend, tech) in [(0, 0), (1000, 0), (0, 1000)] {
            assert_eq!(outlook(Some(1), Some(-600), trend, tech), Some(-600));
        }
        assert!(outlook(Some(1), Some(i32::MIN), 1, 9999).unwrap() > 0);
    }
}
