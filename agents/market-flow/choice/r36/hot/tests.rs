#[test]
fn changed_volume_needs_time() {
    let mut watch = Watch::new(100, 2000);
    watch.assess(101, 2000, 100, 1100, 100, 4000, 1.0, 20);
    let mut recent = Sales::default();
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 5);
    watch.assess(102, 2000, 100, 5000, 100, 4000, 1.0, 20);
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 5);
    watch.assess(103, 2000, 101, 5000, 100, 4000, 1.0, 20);
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 4);
    recent.send(0, 1000);
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 6);
    recent.fill(0, 400);
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 5);
    recent.fill(0, 600);
    assert_eq!(watch.evidence(3, 1000, &recent, 0).0, 4);
}
#[test]
fn new_day_and_no_bid() {
    let mut watch = Watch::new(100, 2000);
    let mut recent = Sales::default();
    recent.send(0, 1000);
    assert_eq!(watch.evidence(3, 1000, &recent, 0), (3, 1000, 0, 0));
    watch.assess(101, 2000, 100, 1000, 100, 4000, 1.0, 20);
    watch.assess(102, 2000, 0, 0, 100, 4000, 1.0, 20);
    assert_eq!(watch.evidence(3, 1000, &recent, 1), (3, 0, 0, 0));
    recent.send(1, 100);
    assert_eq!(watch.evidence(3, 1000, &recent, 1), (3, 100, 0, 0));
}
#[test]
#[should_panic]
fn reject_overfill() {
    let mut recent = Sales::default();
    recent.send(1, 1000);
    recent.fill(1, 1100);
}
