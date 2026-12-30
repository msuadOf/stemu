//! 同一个提交点核对本席、公开盘口和远端投影，成员的私有订单不能进入其他席位。
use super::*;
use engine::session::protocol::EngineUpdate;
use engine::session::publication::scope_observer_update;
use engine::session::runner::manual::{manual_next, manual_tick};

#[test]
fn every_tick_exposes_the_current_account_even_when_nothing_changed() {
    let mut session = ProtocolSession::new(setup(), 7).unwrap();
    let baseline = player_baseline(&session);
    for tick in 1..=2 {
        let batch = manual_tick(&mut session, false).unwrap();
        let runtime = session.published_player_runtime().unwrap();
        assert_eq!(runtime.tick(), tick);
        assert_eq!(batch.frames.last().unwrap().tick, tick);
        assert_eq!(
            runtime.account(),
            &baseline.snapshot.accounts[&AccountId(0)]
        );
        assert!(runtime.working_orders().is_empty());
    }
}

#[test]
fn refresh_recovers_orders_and_intraday_before_returning_to_live_ticks() {
    let mut session = ProtocolSession::new(setup(), 7).unwrap();
    let initial = player_baseline(&session);
    let buy = Intent::PlaceLimit {
        code: StockId(0),
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1_000)),
        qty: 100,
    };
    session.enqueue_player_intent(AccountId(0), buy).unwrap();
    manual_tick(&mut session, false).unwrap();
    let runtime = session.published_player_runtime().unwrap();
    assert_eq!(runtime.working_orders().len(), 1);
    let baseline = player_baseline(&session);
    assert_eq!(baseline.snapshot.tick, 1);
    assert_eq!(baseline.intraday.last().unwrap().tick, 1);
    assert_eq!(baseline.working_orders[0].remaining_qty, 100);
    assert_eq!(baseline.stock_catalog, initial.stock_catalog);
    assert_eq!(baseline.company_catalog, initial.company_catalog);
    assert_eq!(baseline.civil_date, initial.civil_date);
    manual_tick(&mut session, false).unwrap();
    let next = session.published_player_runtime().unwrap();
    assert_eq!(next.tick(), 2);
    assert_eq!(next.working_orders().len(), 1);
    assert_eq!(runtime.tick(), 1);
}

#[test]
fn another_members_resting_order_only_changes_the_public_book() {
    let mut session = ProtocolSession::restore_owned(two_member_day_end()).unwrap();
    let initial = player_baseline(&session);
    session
        .enqueue_player_intent(AccountId(1), order(Side::Buy))
        .unwrap();
    let batch = manual_tick(&mut session, false).unwrap();
    let runtime = session.published_player_runtime().unwrap();
    let book = &batch.frames[0].timeseries_payload.markets[&StockId(1)];
    assert_eq!(book.bids, [(Money::from_cents(1000), 100)]);
    assert_eq!(runtime.account(), &initial.snapshot.accounts[&AccountId(0)]);
    assert!(runtime.working_orders().is_empty());

    let refreshed = player_baseline(&session);
    assert_local(&refreshed.snapshot);
    assert_eq!(&refreshed.snapshot.markets[&StockId(1)], book);
    assert!(refreshed.working_orders.is_empty());
}

#[test]
fn native_snapshot_and_day_end_reply_match_the_local_observer() {
    let mut session = ProtocolSession::restore_owned(two_member_day_end()).unwrap();
    let initial = player_baseline(&session);
    assert_local(&initial.snapshot);
    let mut step = manual_next(&mut session).unwrap();
    scope_observer_update(&mut step, Some(AccountId(0)));
    let EngineUpdate::TickBatch(tick) = step else {
        panic!("手动推进首拍应得到 TickBatch")
    };
    let delta = tick.runtime_delta.unwrap();
    assert!(!delta.accounts.is_empty());
    assert!(delta.accounts.keys().all(|id| *id == AccountId(0)));
    let runtime = session.published_player_runtime().unwrap();
    assert_eq!(&delta.accounts[&AccountId(0)], runtime.account());
    while !session.civil_day_ready().unwrap() {
        manual_tick(&mut session, false).unwrap();
    }
    let mut update = manual_next(&mut session).unwrap();
    scope_observer_update(&mut update, Some(AccountId(0)));
    let EngineUpdate::CivilUpdate(civil) = update else {
        panic!("收盘后应得到自然日日结")
    };
    assert_local(&civil.refresh.snapshot);
    let next = player_baseline(&session);
    assert_local(&next.snapshot);
    assert_eq!(next.snapshot, civil.refresh.snapshot);
}

#[test]
fn an_owned_save_is_reused_as_the_latest_validated_candidate() {
    let mut first = ProtocolSession::new(setup(), 7).unwrap();
    for _ in 0..4 {
        first.step_frame().unwrap();
    }
    first.end_civil_day_update().unwrap();
    let slot = first.save().unwrap();
    let stocks = slot.setup.stocks.as_ptr();
    let resumed = ProtocolSession::restore_owned(slot).unwrap();
    let key = resumed.latest_day_end_key().unwrap();
    let candidate = resumed.take_save_candidate(&key).unwrap();
    assert_eq!(
        candidate.setup.stocks.as_ptr(),
        stocks,
        "日终档已经移交，无需再整份克隆"
    );
}
