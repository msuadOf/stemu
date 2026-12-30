// 单独编译的夹具测试不依赖业务代码。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged() {
        for v in [i128::MIN, -755, 0, 1, i128::MAX] {
            assert_eq!(quote(v, false), Some(v));
        }
    }
    #[test]
    fn signed_cents() {
        for (v, scaled) in [
            (0, 0),
            (1, 26),
            (2, 53),
            (755, 20_000),
            (1120, 29_669),
            (200_000_000, 5_298_013_245),
        ] {
            assert_eq!(quote(v, true), Some(scaled));
            assert_eq!(quote(-v, true), Some(-scaled));
        }
    }
    #[test]
    fn checked_extremes() {
        for v in [i128::MAX, i128::MIN] {
            assert_eq!(quote(v, true), None);
        }
    }
}

// 夹具只换算本人可见的金额，不动企业账簿、报告时点、股数和比率。
// 分母为奇数，分位不存在恰好一半，负数与正数按同一规则就近取整。
pub(crate) fn quote(value: i128, high: bool) -> Option<i128> {
    if !high {
        return Some(value);
    }
    let cents = value.checked_mul(20_000)?;
    Some(cents.checked_add(cents.signum() * 377)? / 755)
}
