#[test]
fn legacy_and_tick_floor() {
    for reference in [1, 755, 1120, 20000, i64::MAX] {
        assert_eq!(allowance(reference, 1.0, false), 1);
    }
    assert_eq!(allowance(1120, 1.0, true), 1);
}
#[test]
fn relative_patience() {
    assert_eq!(allowance(20000, 0.0, true), 2);
    assert_eq!(allowance(20000, 0.5, true), 6);
    assert_eq!(allowance(20000, 1.0, true), 10);
}
#[test]
fn conservative_cent_rounding() {
    assert_eq!(allowance(29669, 0.5, true), 8);
    assert_eq!(allowance(29669, 1.0, true), 14);
    assert_eq!(allowance(i64::MAX, 1.0, true), i64::MAX / 2000);
}
#[test]
#[should_panic]
fn invalid_chase() { allowance(20000, f64::NAN, true); }
#[test]
#[should_panic]
fn invalid_anchor() { allowance(0, 0.3, true); }
