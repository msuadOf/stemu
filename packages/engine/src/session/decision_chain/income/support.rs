#[cfg(test)]
mod tests {
    use super::supported;

    #[test]
    fn known_payout_history_and_annual_coverage_limit_one_off_yields() {
        let latest = 80;
        let gross = 800;
        let estimate = |past: &[i64], years: &[(i128, Option<i128>)]| {
            supported(latest, gross, past.iter().copied(), years.iter().copied())
        };
        assert_eq!(estimate(&[], &[]), 80);
        assert_eq!(estimate(&[20, 20], &[]), 40);
        assert_eq!(estimate(&[200], &[]), 80);
        assert_eq!(estimate(&[], &[(1000, Some(400))]), 40);
        assert_eq!(estimate(&[], &[(400, Some(1000))]), 40);
        assert_eq!(estimate(&[], &[(800, None), (-100, None)]), 40);
        assert_eq!(estimate(&[], &[(800, Some(-1))]), 0);
        assert_eq!(estimate(&[], &[(i128::MAX, Some(i128::MAX))]), 80);
        assert_eq!(estimate(&[20], &[(300, None)]), 30);
    }
}
