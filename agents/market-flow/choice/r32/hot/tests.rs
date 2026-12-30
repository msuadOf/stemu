#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_and_multiple() {
        // 真实剩余 29300 股，不能用最初 36700 股扣减。
        assert_eq!(
            outside(
                &[(1139, 29300)],
                &[(1141, 5600)],
                [(1139, 10000), (1139, 19300)]
            ),
            Some((None, -1.0))
        );
    }
    #[test]
    fn visible_lower() {
        assert_eq!(
            outside(
                &[(1142, 32000), (1141, 4500)],
                &[(1143, 3000)],
                [(1142, 32000), (1141, 2500)]
            ),
            Some((Some(1141), -0.2))
        );
        assert_eq!(
            outside(&[(530, 4), (529, 1)], &[], [(530, 4), (529, 1)]),
            Some((None, 0.0))
        );
    }
    #[test]
    fn mixed_or_deeper_top_unchanged() {
        assert_eq!(outside(&[(1136, 64400)], &[], [(1136, 36700)]), None);
        assert_eq!(
            outside(&[(1136, 64400), (1135, 300)], &[], [(1135, 300)]),
            None
        );
        assert_eq!(outside(&[], &[], []), None);
    }
    #[test]
    #[should_panic(expected = "超过公开档量")]
    fn checked_subtraction() {
        outside(&[(1139, 29300)], &[], [(1139, 36700)]);
    }
}
