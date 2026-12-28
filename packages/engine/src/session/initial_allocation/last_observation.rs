//! 虚拟前史最后一日收盘前的个人观察。只用于开局成本估计。

// 前史只有日 K，用开收盘间的等时直线近似一次观察，不假定每个人都看见极值。
// draw 在命中当日观察后条件均匀，按分向开盘一侧取整。首日开局仍能响应昨收首次触线。
pub(super) fn observed_price(
    entry: usize,
    open: i64,
    close: i64,
    observation: f64,
    draw: f64,
) -> Option<i64> {
    if entry == 0 || draw >= observation {
        return None;
    }
    let distance = open.abs_diff(close);
    let elapsed = ((draw / observation) * distance as f64) as u64;
    let change = elapsed.min(distance.saturating_sub(1)) as i64;
    Some(if close >= open {
        open + change
    } else {
        open - change
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_look_without_a_prior_position_or_arrival() {
        assert_eq!(observed_price(0, 1000, 900, 1.0, 0.0), None);
        assert_eq!(observed_price(1, 1000, 900, 0.0, 0.0), None);
        assert_eq!(observed_price(1, 1000, 900, 0.5, 0.5), None);
    }

    #[test]
    fn last_close_is_not_known_at_the_look() {
        assert_eq!(observed_price(1, 1000, 900, 1.0, 0.0), Some(1000));
        assert_eq!(observed_price(1, 1000, 900, 0.5, 0.25), Some(950));
        assert_eq!(observed_price(1, 1000, 900, 1.0, 0.999), Some(901));
        assert_eq!(observed_price(1, 1000, 1100, 1.0, 0.999), Some(1099));
        assert_eq!(observed_price(1, 1000, 1000, 1.0, 0.75), Some(1000));
    }
}
