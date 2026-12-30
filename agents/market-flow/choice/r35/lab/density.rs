#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_retail_only() {
        assert_eq!(rate(0.1, true, true), 0.2);
        assert_eq!(rate(0.1, false, true), 0.1);
        assert_eq!(rate(0.1, true, false), 0.1);
    }
    #[test]
    fn cap_without_extra_arrivals() {
        assert_eq!(rate(0.7, true, true), 1.0);
        assert_eq!(rate(1.0, true, true), 1.0);
        assert_eq!(rate(0.0, true, true), 0.0);
    }
    #[test]
    #[should_panic]
    fn reject_bad_rate() {
        rate(f64::NAN, true, true);
    }
}

// 同时变换候选上限和实际观察概率。既不多抽一次，也不让同人一拍观察两遍。
fn rate(base: f64, retail: bool, enabled: bool) -> f64 {
    assert!((0.0..=1.0).contains(&base));
    if retail && enabled {
        (base * 2.0).min(1.0)
    } else {
        base
    }
}

pub(crate) fn observed(base: f64, retail: bool) -> f64 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = ON.get_or_init(|| match std::env::var("R35_DENSITY").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        other => panic!("未知密度开关 {other:?}"),
    });
    rate(base, retail, *enabled)
}
