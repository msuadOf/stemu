#[test]
fn only_opening_position_risk_sell() {
    assert!(enabled());
    for (open, risk) in [(false, true), (true, false), (false, false)] {
        assert_eq!(cap(2500, 100, 0.41, open, risk), 2500);
    }
    assert_eq!(cap(2500, 100, 0.41, true, true), 1000);
}
#[test]
fn individual_scale_and_whole_lots() {
    assert_eq!(cap(2500, 100, 0.0, true, true), 100);
    assert_eq!(cap(2500, 100, 0.9, true, true), 2200);
    assert_eq!(cap(2500, 100, 1.0, true, true), 2500);
}
#[test]
fn no_new_shares_or_odd_lot_expansion() {
    assert_eq!(cap(0, 100, 0.5, true, true), 0);
    assert_eq!(cap(99, 100, 0.5, true, true), 99);
    assert_eq!(cap(233, 100, 1.0, true, true), 233);
}
#[test]
#[should_panic]
fn invalid_propensity() {
    cap(1000, 100, f64::NAN, true, true);
}
