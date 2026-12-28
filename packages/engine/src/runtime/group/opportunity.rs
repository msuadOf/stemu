//! 首笔成交前，判断双边盘口是否已经给出可操作的价差。
#[cfg(test)]
mod tests {
    use super::executable_reference;

    #[test]
    fn uses_only_the_nearest_executable_quote_with_a_margin_over_spread() {
        let price = |bid, ask| executable_reference(1150, Some(bid), Some(ask), false);
        assert_eq!(price(1160, 1163), 1160);
        assert_eq!(price(1137, 1140), 1140);
        assert_eq!(price(1149, 1151), 1150);
        assert_eq!(price(1160, 1180), 1150);
        assert_eq!(price(1163, 1160), 1150);
        assert_eq!(price(1160, 1160), 1150);
        assert_eq!(executable_reference(1150, Some(1160), None, false), 1150);
        assert_eq!(executable_reference(1150, None, Some(1140), false), 1150);
        assert_eq!(executable_reference(1150, Some(1160), Some(1163), true), 1150);
    }
}
