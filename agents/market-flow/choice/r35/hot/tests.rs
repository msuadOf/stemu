#[test]
fn low_prices_round_to_one_tick() {
    assert_eq!(shift(755, -1, true), 754);
    assert_eq!(shift(755, 2, true), 756);
    assert_eq!(shift(7500, 2, true), 7501);
}

#[test]
fn high_prices_use_basis_points_in_either_direction() {
    assert_eq!(shift(20000, 2, true), 20004);
    assert_eq!(shift(30000, -1, true), 29997);
    assert_eq!(shift(25000, -1, true), 24998);
    assert_eq!(shift(24999, 1, true), 25001);
    assert_eq!(shift(24999, 0, true), 24999);
}

#[test]
fn disabled_preserves_absolute_price_steps() {
    assert_eq!(shift(20000, 2, false), 20002);
    assert_eq!(shift(30000, -1, false), 29999);
    assert_eq!(shift(755, 2, false), 757);
}

#[test]
fn saturated_price_and_personal_ceiling_still_bind() {
    assert_eq!(shift(i64::MAX, 2, true), i64::MAX);
    assert_eq!(shift(30000, 2, true).min(30003), 30003);
}
