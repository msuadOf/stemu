#[test]
fn known_gap_steps_instead_of_dropping_the_whole_spread() {
    assert!(enabled());
    assert_eq!(protect(2867, 3208, 3, 1), 3204);
    assert_eq!(protect(2867, 3204, 3, 1), 3200);
}
#[test]
fn normal_spread_and_price_cage_are_preserved() {
    assert_eq!(protect(3207, 3208, 3, 1), 3207);
    assert_eq!(protect(3210, 3208, 3, 1), 3210);
    assert_eq!(protect(3204, 3208, 3, 1), 3204);
    assert_eq!(protect(1, 1, 1, 1), 1);
}
#[test]
fn personal_budget_matters() {
    assert_eq!(protect(28670, 32080, 32, 16), 32032);
    assert_eq!(protect(28670, 32080, 32, 3), 32045);
}
#[test]
#[should_panic]
fn invalid_anchor_is_visible() {
    protect(11, 0, 1, 1);
}
