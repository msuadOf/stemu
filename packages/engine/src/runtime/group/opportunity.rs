//! 首笔成交前，判断双边盘口是否已经给出可操作的价差。
#[cfg(test)]
mod tests {
    use super::executable_reference;

    #[test]
    fn recent_anchor_cannot_turn_the_bid_into_a_buying_opportunity() {
        // 昨收 1000，近期均价 1022，混合参考价 1011。买一的折价并不能在卖一兑现。
        assert_eq!(
            executable_reference(1000, 1011, Some(1006), Some(1011), false),
            1000
        );
        assert_eq!(
            executable_reference(1000, 989, Some(989), Some(994), false),
            1000
        );
    }

    #[test]
    fn uses_only_the_nearest_executable_quote_with_a_margin_over_spread() {
        let price = |bid, ask| executable_reference(1150, 1150, Some(bid), Some(ask), false);
        assert_eq!(price(1160, 1163), 1160);
        assert_eq!(price(1137, 1140), 1140);
        assert_eq!(price(1149, 1151), 1150);
        assert_eq!(price(1160, 1180), 1150);
        assert_eq!(price(1163, 1160), 1150);
        assert_eq!(price(1160, 1160), 1150);
        assert_eq!(
            executable_reference(1150, 1150, Some(1160), None, false),
            1150
        );
        assert_eq!(
            executable_reference(1150, 1150, None, Some(1140), false),
            1150
        );
        assert_eq!(
            executable_reference(1150, 1150, Some(1160), Some(1163), true),
            1150
        );
    }
}

// 本人有在途单时无法排除公开盘口中的本人报价。偏离不足一档价差时宁愿等待。
pub(super) fn executable_reference(
    last: i64,
    anchor: i64,
    bid: Option<i64>,
    ask: Option<i64>,
    pending: bool,
) -> i64 {
    match (bid, ask) {
        (Some(b), Some(a)) if !pending && b > 0 && b < a => {
            let executable = last.clamp(b, a);
            // 只有昨收和近期参考都在盘口同一侧，才会按正确方向的对手价计算机会。
            if executable == anchor.clamp(b, a) && executable.abs_diff(last) > a.abs_diff(b) {
                return executable;
            }
        }
        _ => {}
    }
    last
}
