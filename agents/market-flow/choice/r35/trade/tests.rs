#[test]
fn unchanged_with_switch_off() {
    for price in [1, 755, 20_000, 30_000, i64::MAX] {
        for draw in 0..=3 {
            assert_eq!(distance(price, draw, false), draw);
        }
    }
}

#[test]
fn no_premium_preserves_touch() {
    for price in [1, 755, 20_000, 30_000, i64::MAX] {
        assert_eq!(distance(price, 0, true), 0);
    }
}

#[test]
fn one_bp_per_unit_with_a_one_cent_minimum() {
    assert_eq!(distance(1, 3, true), 1);
    assert_eq!(distance(755, 1, true), 1);
    assert_eq!(distance(755, 3, true), 1);
    assert_eq!(distance(20_000, 1, true), 2);
    assert_eq!(distance(30_000, 3, true), 9);
    assert_eq!(distance(i64::MAX, 3, true), 2_767_011_611_056_432);
}

#[test]
#[should_panic]
fn invalid_price_is_not_a_queue_quote() {
    distance(0, 1, true);
}

#[test]
#[should_panic]
fn invalid_draw_rejected() {
    distance(20_000, 4, true);
}
