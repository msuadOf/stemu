// 无外部行情依赖，使用受理前的申报量和本人两侧真实执行腿。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_taker_then_passive() {
        let initial = (true, 1139, 36700, 2014);
        let step = filled(initial, true, 7400);
        assert_eq!(step, (true, 1139, 29300, 2014));
        assert_eq!(filled(step, true, 4600), (true, 1139, 24700, 2014));
        assert_eq!(filled((false, 440, 200, 33), false, 200).2, 0);
    }
    #[test]
    #[should_panic(expected = "超过")]
    fn overfilled() {
        filled((true, 1, 1, 1), true, 2);
    }
    #[test]
    #[should_panic(expected = "方向")]
    fn wrong_leg() {
        filled((false, 1, 1, 1), true, 1);
    }
}

pub(crate) fn filled<S: Copy + Eq>(
    prior: (S, i64, u64, u64),
    side: S,
    qty: u64,
) -> (S, i64, u64, u64) {
    assert!(prior.0 == side, "本人委托与实成方向不符");
    assert!(qty > 0, "成交量必须为正");
    (
        side,
        prior.1,
        prior.2.checked_sub(qty).expect("成交超过本人剩余委托"),
        prior.3,
    )
}
