//! 同价委托只在本人复核做 T 时避重，不动原单的队列位置。
use super::*;

#[test]
fn each_passive_side_keeps_its_live_order_without_blocking_the_other_side() {
    let (mut state, snapshot) = intraday_fixture(1000);
    let quote = |state: &GroupState, tick| {
        state
            .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
            .unwrap()
            .into_iter()
            .map(|op| (op.side, op.routed))
            .collect::<Vec<_>>()
    };
    let tick = (12..100)
        .find(|&tick| quote(&state, tick).len() == 2)
        .expect("有双边报价意愿");
    let pair = quote(&state, tick);
    let [(Side::Sell, RoutedPrice::Fixed(ask)), (Side::Buy, RoutedPrice::Fixed(bid))] = pair[..]
    else {
        panic!("双边限价单");
    };
    state.seed_own_quote(0, 1, 1, Side::Sell, ask);
    state.seed_own_quote(0, 0, 2, Side::Buy, bid - 1);
    state.own_limits.insert((1, 0, 3), (Side::Buy, bid));
    assert_eq!(quote(&state, tick), pair, "其他股票、价格和账户互不影响");
    state.note_quote(0, 0, 4, Side::Sell, ask);
    assert_eq!(quote(&state, tick), pair[1..], "保留原卖单");
    state.note_quote(0, 0, 5, Side::Buy, bid);
    assert!(quote(&state, tick).is_empty(), "原双边报价仍然有效");
    state.release_child_ticket(0, 0, 4).unwrap();
    assert_eq!(quote(&state, tick), pair[..1], "卖单终结只释放卖价");
    state.release_child_ticket(0, 0, 5).unwrap();
    assert_eq!(quote(&state, tick), pair);
}

#[test]
fn passive_sale_waits_through_partial_fill_and_resumes_after_cancellation() {
    let (mut state, snapshot) = intraday_fixture(1006);
    let quote = |state: &GroupState| {
        state
            .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
            .unwrap()
    };
    let [op] = &quote(&state)[..] else {
        panic!("高抛单");
    };
    let RoutedPrice::Fixed(price) = op.routed else {
        panic!("高抛限价");
    };
    assert!(price > snapshot.stocks[0].best_bid.unwrap() && op.qty > 100);
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.foreign_active[0] = 1;
    account.pending_sell_qty[0] = op.qty;
    account.shares[0] -= op.qty;
    state.note_quote(0, 0, 7, Side::Sell, price);
    let batch = |entities, fills| DeskBatch {
        repurchase: Vec::new(),
        stock: 0,
        tick: 12,
        round: 0,
        entities,
        fills,
        receipts: Vec::new(),
    };
    let fill = FillFact {
        order: (0, 7),
        owner: (0, 0),
        side: Side::Sell,
        price,
        qty: 100,
        commission: 500,
        stamp_tax: 50,
        transfer_fee: 1,
    };
    state
        .apply_batch_immediate(batch(vec![], vec![fill]), 12, 0)
        .unwrap();
    state.apply_deferred().unwrap();
    let remaining = op.qty - 100;
    assert_eq!(state.accounts[0].pending_sell_qty[0], remaining);
    assert!(quote(&state).is_empty(), "部分成交后原卖单仍在簿");
    state.undo.clear();
    let cancel = vec![
        Entity::RefundedShares {
            local: 0,
            qty: remaining,
        },
        Entity::Closed {
            local: 0,
            order_serial: 7,
        },
    ];
    state
        .apply_batch_immediate(batch(cancel, vec![]), 12, 0)
        .unwrap();
    state.apply_deferred().unwrap();
    assert_eq!(quote(&state)[0].routed, op.routed);
    state.rollback();
    assert!(quote(&state).is_empty(), "撤单回滚后原卖单恢复");
}

#[test]
fn skipped_passive_buy_keeps_budget_for_another_stock() {
    let (mut state, mut snapshot) = intraday_fixture(994);
    let stocks = Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks);
    stocks[1] = stocks[0].clone();
    let account = Arc::make_mut(&mut state.accounts[0]);
    account.cash = 2_500_000;
    account.shares[1] = 100_000;
    account.invested_cents[1] = 100_000_000;
    state.snapshot = Some(snapshot.clone());
    let quote = |state: &GroupState| {
        state
            .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
            .unwrap()
    };
    let [first] = &quote(&state)[..] else {
        panic!("预算只够第一股");
    };
    let RoutedPrice::Fixed(bid) = first.routed else {
        panic!("低吸限价");
    };
    assert_eq!((first.stock, first.side), (0, Side::Buy));
    assert!(bid < snapshot.stocks[0].best_ask.unwrap());
    state.seed_own_quote(0, 0, 11, Side::Buy, bid);
    let [next] = &quote(&state)[..] else {
        panic!("预算留给第二股");
    };
    assert_eq!((next.stock, next.side, next.qty), (1, Side::Buy, 100));
}
