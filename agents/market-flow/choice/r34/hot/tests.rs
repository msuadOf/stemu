#[test]
fn no_common_deadline() {
    let mut a = Watch::new(5, 54_400);
    let mut b = Watch::new(5, 61_900);
    let x = a.assess(6, 54_400, 100, 80_000, 100, 36_300, 0.894, 20);
    let y = b.assess(6, 61_900, 100, 80_000, 100, 41_300, 0.537, 20);
    assert_ne!(x.budget, y.budget);
    assert!(x.stop.is_none() && y.stop.is_none());
}

#[test]
fn partial_fill_is_new_evidence() {
    let mut quiet = Watch::new(1, 10_000);
    let mut filled = quiet;
    assert_eq!(
        quiet.assess(20, 10_000, 0, 0, 100, 10_000, 0.8, 20).stop,
        Some("cost")
    );
    assert_eq!(
        filled.assess(20, 9_000, 0, 0, 100, 10_000, 0.8, 20).stop,
        None
    );
    assert_eq!(
        filled.assess(32, 9_000, 0, 0, 100, 10_000, 0.8, 20).stop,
        Some("cost")
    );
}

#[test]
fn thin_or_transient_bid_is_not_an_exit() {
    let mut w = Watch::new(5, 10_000);
    for (t, p, q) in [
        (6, 101, 30_000),
        (7, 101, 1),
        (8, 101, 30_000),
        (9, 102, 30_000),
        (10, 102, 30_000),
    ] {
        let x = w.assess(t, 10_000, p, q, 100, 10_000, 0.8, 20);
        assert_eq!(x.stop, None);
        assert!(!x.ready);
    }
    let x = w.assess(11, 10_000, 102, 30_000, 100, 10_000, 0.8, 20);
    assert_eq!(x.stop, Some("outbid"));
    assert!(x.ready);
    assert_eq!((x.support, x.required, x.idle), (3, 3, 6));
}

#[test]
fn lower_external_bid_can_support_a_sale_but_is_not_outbidding() {
    let mut w = Watch::new(5, 10_000);
    for t in 6..=8 {
        let x = w.assess(t, 10_000, 99, 30_000, 100, 10_000, 0.8, 20);
        assert_eq!(x.stop, None);
        assert_eq!(x.ready, t == 8);
    }
}
