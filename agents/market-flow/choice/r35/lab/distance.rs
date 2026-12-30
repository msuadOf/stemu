#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_zero_and_minimum_tick() {
        assert_eq!(relative(755, 0, 10), 0);
        assert_eq!(relative(755, 1, 10), 1);
        assert_eq!(relative(755, 3, 10), 2);
        assert_eq!(relative(20000, 3, 1), 6);
        assert_eq!(relative(20000, 3, 4), 24);
        assert_eq!(relative(30000, 2, 10), 60);
    }
    #[test]
    #[should_panic]
    fn invalid_multiplier() {
        relative(1, 1, 0);
    }
    #[test]
    #[should_panic]
    fn invalid_price() {
        relative(-1, 1, 1);
    }
}

// 只改变心理档的尺度，保留零偏移、整分下限及原有个人保护预算。
fn relative(price: i64, steps: i64, bp: i64) -> i64 {
    assert!(price >= 0 && (0..=100).contains(&steps) && matches!(bp, 1 | 4 | 10));
    if steps == 0 {
        return 0;
    }
    let shifted = i128::from(price) * i128::from(steps) * i128::from(bp) / 10_000;
    i64::try_from(shifted.max(1)).expect("距离超出分价范围")
}
pub(crate) fn distance(price: i64, steps: i64) -> i64 {
    static BP: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let bp = *BP.get_or_init(|| match std::env::var("R35_UNIT").as_deref() {
        Ok("1") => 1,
        Ok("4") => 4,
        Ok("10") => 10,
        value => panic!("未知报价单位 {value:?}"),
    });
    relative(price, steps, bp)
}
