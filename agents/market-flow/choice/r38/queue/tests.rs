fn offered(buy: bool, delta: i128, age: u64, gap: i64, visible: u64, own: u64) -> i64 {
    improve(
        buy,
        if buy { 19960 } else { 20040 },
        20000,
        20000 + gap,
        delta,
        100,
        age,
        500,
        visible,
        own,
    )
}
#[test]
fn only_inventory_repair_competes() {
    assert_eq!(offered(false, 100, 15, 5, 200, 100), 20004);
    assert_eq!(offered(true, -100, 15, 5, 200, 100), 20001);
    assert_eq!(offered(true, 100, 15, 5, 200, 100), 19960);
    assert_eq!(offered(false, -100, 15, 5, 200, 100), 20040);
    assert_eq!(offered(false, 99, 15, 5, 200, 100), 20040);
}
#[test]
fn patience_and_competition() {
    assert_eq!(offered(true, -500, 14, 5, 200, 100), 19960);
    assert_eq!(offered(true, -500, 15, 5, 100, 100), 19960);
    assert_eq!(offered(false, 500, 15, 5, 100, 200), 20040);
}
#[test]
fn only_one_tick_may_cross() {
    assert_eq!(offered(true, -500, 15, 1, 200, 0), 20001);
    assert_eq!(offered(false, 500, 15, 1, 200, 0), 20000);
    assert_eq!(offered(true, -500, 15, 6, 200, 0), 20001);
    assert_eq!(offered(false, 500, 15, 7, 200, 0), 20040);
}
#[test]
fn inventory_carries_partial_fills_not_yesterday() {
    let mut inv = Inventory::default();
    inv.add(1, true, 200);
    inv.add(1, false, 50);
    assert_eq!(inv.net(1), 150);
    assert_eq!(inv.net(2), 0);
    inv.add(2, false, 75);
    assert_eq!(inv.net(2), -75);
}
