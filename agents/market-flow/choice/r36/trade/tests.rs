#[test]
fn both_sides_move_towards_fair_without_crossing() {
    let move_to = |buy, p, top, age, risk| improve(buy, p, top, 20_000, age, risk, false);
    assert_eq!(move_to(true, 19_900, 19_950, 10, 1000), 19_950);
    assert_eq!(move_to(false, 20_100, 20_050, 10, 1000), 20_050);
    assert_eq!(move_to(true, 19_900, 19_950, 90, 1000), 19_990);
    assert_eq!(move_to(false, 20_100, 20_050, 90, 1000), 20_010);
}

#[test]
fn no_wait_no_edge_or_already_ahead() {
    assert_eq!(improve(true, 1000, 1000, 1010, 0, 500, false), 1000);
    assert_eq!(improve(true, 1000, 1000, 990, 10, 500, false), 1000);
    assert_eq!(improve(false, 1000, 1000, 1010, 10, 500, false), 1000);
    assert_eq!(improve(false, 990, 1000, 950, 20, 500, false), 990);
    assert_eq!(improve(true, 1010, 1000, 1050, 20, 500, false), 1010);
}

#[test]
fn individual_and_plan_direction_change_patience() {
    let price = |risk, aligned| improve(true, 990, 995, 1010, 5, risk, aligned);
    assert_eq!(price(500, false), 1000);
    assert_eq!(price(500, true), 1003);
    assert!(price(1000, false) < price(500, false));
    assert_eq!(improve(true, 990, 995, 1010, 5, 500, false), 1000);
}

#[test]
fn tiny_margin_can_disappear_after_rounding() {
    assert_eq!(improve(true, 755, 755, 756, 255, 500, true), 755);
    assert_eq!(improve(false, 755, 755, 754, 255, 500, true), 755);
}
