use super::intraday_expected_volume_fraction;

#[test]
fn expected_volume_is_front_and_back_loaded_instead_of_linear() {
    let ticks_per_day = 15_300;
    let auction_ticks = 900;
    let open_quarter = intraday_expected_volume_fraction(4_500, ticks_per_day, auction_ticks);
    let midpoint = intraday_expected_volume_fraction(8_100, ticks_per_day, auction_ticks);
    let close_quarter = intraday_expected_volume_fraction(11_700, ticks_per_day, auction_ticks);

    assert!(open_quarter > 0.05 + 0.95 * 0.25);
    assert!((midpoint - 0.525).abs() < 1e-9);
    assert!(close_quarter < 0.05 + 0.95 * 0.75);
}

#[test]
fn auction_has_an_explicit_share_and_curve_finishes_at_one() {
    assert!((intraday_expected_volume_fraction(600, 15_300, 900) - 0.05).abs() < 1e-9);
    assert!((intraday_expected_volume_fraction(15_300, 15_300, 900) - 1.0).abs() < 1e-9);
    assert!(intraday_expected_volume_fraction(1, 1_000, 0) < 0.01);
}
