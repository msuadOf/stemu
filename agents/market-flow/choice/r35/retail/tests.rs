#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distance_has_scale_without_forcing_a_gap() {
        assert_eq!(offset(755, 0, true), 0);
        assert_eq!(offset(755, 6, true), 1);
        assert_eq!(offset(20_000, 0, true), 0);
        assert_eq!(offset(20_000, 6, true), 12);
        assert_eq!(offset(30_000, 6, true), 18);
        assert_eq!(offset(30_000, 6, false), 6);
        assert_eq!(offset(29_999, 2, true), 5);
        assert_eq!(offset(i64::MAX, 2, true), 1_844_674_407_370_955);
    }
    #[test]
    fn reprice_only_if_passive_and_in_bounds() {
        assert_eq!(offer(20000, Some(21000), 2, 22000), Some(21003));
        assert_eq!(offer(21000, Some(21000), 0, 21001), Some(21001));
        assert_eq!(offer(21000, Some(21000), 0, 21000), None);
        assert_eq!(offer(21000, Some(21000), 2, 21002), None);
        assert_eq!(offer(21001, Some(21000), 2, 22000), None);
        assert_eq!(offer(20000, None, 2, 22000), None);
        assert_eq!(offer(i64::MAX, Some(i64::MAX), 0, i64::MAX), None);
    }
}

#[test]
fn missed_ask_distance_scales_with_spread() {
    use wait_cost::buy_probability_with_distance as probability;
    let low = probability(0.3, 0.6, 0.5, 2, 1);
    let high = probability(0.3, 0.6, 0.5, 4, 2);
    assert_eq!(low, high);
    assert!(high > probability(0.3, 0.6, 0.5, 4, 1));
    assert_eq!(probability(0.3, 0.6, -1.0, 4, 2), 0.3);
}

#[test]
fn batch_enables_relative_prices_explicitly() {
    assert!(enabled());
}
