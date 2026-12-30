#[test]
fn no_competition_keeps_original_quote() {
    let price = |visible, own| compete(true, 990, 995, 995, 1010, 5, 500, false, visible, own);
    assert_eq!(price(500, 500), 990);
    assert_eq!(price(0, 0), 990);
    assert_eq!(price(600, 500), 1002);
}

#[test]
fn start_at_own_best_without_losing_edge() {
    assert_eq!(
        compete(true, 990, 995, 1000, 1010, 5, 500, false, 200, 0),
        1002
    );
    assert_eq!(
        compete(false, 1030, 1020, 1015, 1010, 5, 500, false, 500, 0),
        1015
    );
    assert_eq!(
        compete(false, 1019, 1020, 1015, 1010, 5, 500, false, 500, 0),
        1015
    );
}

#[test]
fn unwilling_to_outbid_self_or_already_leading() {
    assert_eq!(
        compete(true, 990, 1001, 1005, 1000, 5, 500, false, 500, 0),
        990
    );
    assert_eq!(
        compete(true, 990, 999, 1005, 1000, 5, 500, false, 500, 0),
        990
    );
    assert_eq!(
        compete(false, 990, 1000, 1000, 950, 5, 500, false, 500, 0),
        990
    );
    assert_eq!(
        compete(true, 990, 995, 1000, 1001, 0, 500, false, 500, 0),
        990
    );
}

#[test]
fn explicit_switch_distinguishes_experiments() {
    let raw = std::env::var("R36_T").expect("必须指定实验开关");
    if raw == "3" {
        assert!(std::panic::catch_unwind(mode).is_err());
    } else {
        assert_eq!(mode(), raw.parse::<u8>().expect("实验开关应为数字"));
        assert_eq!(enabled(), raw != "0");
    }
}
