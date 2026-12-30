//! 从本地席位观察真实撮合。恢复只更新展示，成交和买卖腿不因重取基线而重发。
#![cfg(feature = "host-parity")]

use engine::session::authority_contract::setup;
use engine::session::protocol::{NativeTrade, RECENT_PLAYER_TRADES_LIMIT};
use engine::session::publication::{OBSERVER_IN_FLIGHT_LIMIT, OBSERVER_PACKET_LIMIT};
use engine::session::OpaqueSubjectId;
use engine::{AccountId, GameSession, Intent, LimitPrice, Money, Side, StockCode, StockId};
use native_host::actor::{RestoreResult, SessionHandles, SessionManager};
use native_host::observer::{NativeEvent, NativeObserver};
use std::sync::Arc;
use std::time::Duration;

async fn receive(observer: &mut NativeObserver) -> NativeEvent {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(event) = observer.try_recv().unwrap() {
                return event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("超时未收到市场事件")
}

async fn local(ticks: u64, closing: u64) -> NativeObserver {
    let mut config = setup();
    config.ticks_per_day = ticks;
    config.closing_auction_ticks = closing;
    let (mut observer, initial) = NativeObserver::connect(&SessionManager::default(), config, 42)
        .await
        .unwrap();
    assert!(initial.recent_trades.is_empty());
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    let listed = observer
        .handles()
        .list_stock(1, issued, vec![(AccountId(0), 50_000)])
        .await
        .unwrap();
    observer.install_baseline(&listed).await.unwrap();
    observer
}

fn order(side: Side) -> Intent {
    Intent::PlaceLimit {
        code: StockId(1),
        side,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    }
}

async fn cross(host: &SessionHandles) {
    for side in [Side::Sell, Side::Buy] {
        host.enqueue(1, order(side)).await.unwrap();
    }
}

#[derive(Debug, PartialEq)]
enum Prefix {
    Tick(u64),
    Civil(u64),
}
use Prefix::{Civil, Tick};

/// 主动刷新必须先接纳切点前的每一拍及日界。已收到 Gap 时前缀为空，下一条才应直接是基线。
async fn refresh(
    observer: &mut NativeObserver,
    prefix: impl IntoIterator<Item = Prefix>,
) -> Box<RestoreResult> {
    observer.request_refresh().unwrap();
    let mut expected = prefix.into_iter();
    let mut legs = Vec::new();
    loop {
        match receive(observer).await {
            NativeEvent::Tick { batch, cursor } => {
                for frame in batch.frames {
                    assert_eq!(expected.next(), Some(Tick(frame.tick)));
                    for event in frame.events() {
                        if let engine::Event::Trade {
                            seq, maker, taker, ..
                        } = event
                        {
                            for (owner, side) in [(maker, Side::Sell), (taker, Side::Buy)] {
                                if *owner == AccountId(0) {
                                    legs.push((*seq, frame.tick, side));
                                }
                            }
                        }
                    }
                }
                observer.accept(cursor).unwrap();
            }
            NativeEvent::Civil { update, cursor } => {
                assert_eq!(expected.next(), Some(Civil(update.tick)));
                observer.accept(cursor).unwrap();
            }
            NativeEvent::Baseline(baseline) => {
                assert_eq!(expected.next(), None, "不得跳过未交付前缀");
                let visible = legs.len().min(RECENT_PLAYER_TRADES_LIMIT);
                let rows = baseline.recent_trades.iter().take(visible).map(|row| {
                    let time = row.timing.unwrap();
                    (time.seq, time.tick, row.confirmation.side)
                });
                assert!(
                    rows.eq(legs.into_iter().rev().take(visible)),
                    "基线交割必须与实收前缀逐腿一致"
                );
                return baseline;
            }
            event => panic!("恢复期间有意外事件 {event:?}"),
        }
    }
}

fn assert_both_legs(rows: &[NativeTrade], day: u32, tick: u64) {
    assert_eq!(rows.len(), 2);
    let timing = rows[0].timing.expect("完整成交帧带有时间");
    assert_eq!((timing.day, timing.tick), (day, tick));
    for (row, side, leg) in [(&rows[0], Side::Buy, 1), (&rows[1], Side::Sell, 0)] {
        assert_eq!(row.timing, Some(timing));
        let receipt = &row.confirmation;
        assert_eq!(receipt.receipt_id, timing.seq * 2 + leg);
        assert_eq!(receipt.side, side);
        assert_eq!(receipt.stock, StockId(1));
        assert_eq!(
            (
                receipt.price_cents,
                receipt.quantity_shares,
                receipt.gross_cents
            ),
            (1000, 100, 100_000)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn equal_price_and_size_keep_the_two_real_ticks_and_both_legs() {
    let mut observer = local(4, 0).await;
    let host = Arc::clone(observer.handles());
    for _ in 0..2 {
        cross(&host).await;
        host.step_once(1).await.unwrap();
    }
    let baseline = refresh(&mut observer, [Tick(1), Tick(2)]).await;
    assert_both_legs(&baseline.recent_trades[..2], 0, 2);
    assert_both_legs(&baseline.recent_trades[2..], 0, 1);
    assert!(
        baseline.recent_trades[1].confirmation.receipt_id
            > baseline.recent_trades[2].confirmation.receipt_id
    );
    assert!(serde_json::to_value(&baseline)
        .unwrap()
        .get("recent_trades")
        .is_none());
    assert_eq!(
        refresh(&mut observer, []).await.recent_trades,
        baseline.recent_trades
    );
    host.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("基线后只能收到下一拍")
    };
    assert_eq!(batch.frames[0].seq_from, baseline.snapshot.seq);
    assert!(!batch.frames[0]
        .events()
        .any(|event| matches!(event, engine::Event::Trade { .. })));
    observer.accept(cursor.clone()).unwrap();
    assert!(observer.accept(cursor).is_err());
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gap_can_skip_both_the_trade_and_the_entire_civil_update() {
    let saturate = (OBSERVER_PACKET_LIMIT.get() + OBSERVER_IN_FLIGHT_LIMIT.get() + 1) as u64;
    let mut observer = local(saturate + 3, 0).await;
    let host = Arc::clone(observer.handles());
    for _ in 0..saturate {
        host.step_once(1).await.unwrap();
    }
    cross(&host).await;
    host.step_once(1).await.unwrap();
    let civil = host.complete_and_advance_civil_day(1).await.unwrap();
    loop {
        match receive(&mut observer).await {
            NativeEvent::Tick { batch, cursor } => {
                assert!(batch.runtime.tick() <= saturate);
                observer.accept(cursor).unwrap();
            }
            NativeEvent::Gap { .. } => break,
            other => panic!("缺口前有意外事件 {other:?}"),
        }
    }
    let baseline = refresh(&mut observer, []).await;
    assert_eq!(baseline.civil_date, civil.boundary.next_date);
    assert_both_legs(&baseline.recent_trades, 0, saturate + 1);
    assert_eq!(
        baseline.recent_trades[0].confirmation.civil_date,
        civil.boundary.settled_date
    );
    host.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("缺口后不应补发旧成交和日界")
    };
    assert_eq!(batch.runtime.tick(), baseline.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_keeps_closed_day_times_but_restore_never_borrows_them_from_the_retired_world() {
    let mut observer = local(4, 0).await;
    let host = Arc::clone(observer.handles());
    cross(&host).await;
    host.step_once(1).await.unwrap();
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605902".into());
    let listed = host.list_stock(1, issued, vec![]).await.unwrap();
    assert_both_legs(&listed.recent_trades, 0, 1);
    observer.install_baseline(&listed).await.unwrap();
    let save = host.save(1, None).await.unwrap();
    let receipts = &save.personal_trade_confirmations[&AccountId(0)];
    assert_eq!(receipts.len(), 2);
    let restored = host.restore(1, save.clone()).await.unwrap();
    assert_eq!(restored.recent_trades.len(), 2);
    for (row, original) in restored.recent_trades.iter().zip(receipts.iter().rev()) {
        assert_eq!(&row.confirmation, original);
        assert_eq!(row.timing, None);
    }
    observer.install_baseline(&restored).await.unwrap();
    assert_eq!(
        refresh(&mut observer, []).await.recent_trades,
        restored.recent_trades
    );
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_auction_uses_the_last_tick_of_the_day_just_traded() {
    let mut observer = local(8, 2).await;
    let host = Arc::clone(observer.handles());
    for _ in 0..6 {
        host.step_once(1).await.unwrap();
    }
    cross(&host).await;
    host.complete_and_advance_civil_day(1).await.unwrap();
    let baseline = refresh(&mut observer, (1..=8).map(Tick).chain([Civil(8)])).await;
    assert_eq!(baseline.snapshot.day, 1);
    assert_both_legs(&baseline.recent_trades, 0, 8);
    host.shutdown().await.unwrap();
}

fn two_member_day_end() -> engine::SaveSlot {
    let mut game = GameSession::new(setup(), 42).unwrap();
    let other = game
        .join_market(OpaqueSubjectId::new("seller".into()).unwrap(), false)
        .unwrap()
        .account_id;
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    game.list_stock(issued, &[(other, 100)]).unwrap();
    game.enqueue_player_intent(other, order(Side::Sell))
        .unwrap();
    game.enqueue_player_intent(AccountId(0), order(Side::Buy))
        .unwrap();
    for _ in 0..4 {
        game.step().unwrap();
    }
    game.end_civil_day().unwrap();
    let save = game.save().unwrap();
    assert_eq!(save.personal_trade_confirmations[&other].len(), 1);
    assert_eq!(save.snapshot.accounts.len(), 2);
    save
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restored_rows_are_always_scoped_to_the_local_seat() {
    let save = two_member_day_end();
    let (observer, _) = NativeObserver::connect(&SessionManager::default(), setup(), 42)
        .await
        .unwrap();
    let restored = observer.handles().restore(1, save).await.unwrap();
    assert_eq!(restored.recent_trades.len(), 1);
    assert_eq!(restored.recent_trades[0].confirmation.side, Side::Buy);
    assert_eq!(restored.recent_trades[0].timing, None);
    observer.handles().shutdown().await.unwrap();
}

fn assert_local(snapshot: &engine::Snapshot) {
    assert_eq!(
        snapshot.accounts.keys().copied().collect::<Vec<_>>(),
        [AccountId(0)],
        "本地席位的可见账户集不可随读取入口改变"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_native_baselines_keep_the_same_seat_after_restore_and_listing() {
    let slot = two_member_day_end();
    let (mut observer, opened) =
        NativeObserver::from_save(&SessionManager::default(), slot.clone())
            .await
            .unwrap();
    assert_local(&opened.snapshot);
    let host = Arc::clone(observer.handles());
    let restored = host.restore(1, slot).await.unwrap();
    assert_local(&restored.snapshot);
    observer.install_baseline(&restored).await.unwrap();
    let generation = observer.generation();
    assert_local(&host.query_baseline(generation).await.unwrap().snapshot);
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605902".into());
    let listed = host.list_stock(generation, issued, vec![]).await.unwrap();
    assert_local(&listed.snapshot);
    observer.install_baseline(&listed).await.unwrap();
    assert_local(&refresh(&mut observer, []).await.snapshot);
    // 完整日终档由市场持有，公开展示的过滤不可丢失其他成员的持仓或交割。
    let saved = host.save(generation, None).await.unwrap();
    assert_eq!(saved.snapshot.accounts.len(), 2);
    assert_eq!(saved.personal_trade_confirmations.len(), 2);
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_snapshot_and_day_end_reply_match_the_local_observer() {
    let (mut observer, _) =
        NativeObserver::from_save(&SessionManager::default(), two_member_day_end())
            .await
            .unwrap();
    let host = Arc::clone(observer.handles());
    assert_local(&host.snapshot().await.unwrap());
    assert_local(&host.runtime_snapshot().await.unwrap());
    let engine::session::protocol::EngineUpdate::TickBatch(tick) = host.step(1).await.unwrap()
    else {
        panic!("手动推进首拍应返回 TickBatch")
    };
    let delta = tick.runtime_delta.unwrap();
    assert!(!delta.accounts.is_empty());
    assert!(delta.accounts.keys().all(|id| *id == AccountId(0)));
    let close = host.complete_and_advance_civil_day(1).await.unwrap();
    assert_local(&close.refresh.snapshot);
    loop {
        match receive(&mut observer).await {
            NativeEvent::Tick { cursor, .. } => observer.accept(cursor).unwrap(),
            NativeEvent::Civil { update, cursor } => {
                assert_eq!(*update, close);
                observer.accept(cursor).unwrap();
                break;
            }
            event => panic!("切日时有意外事件 {event:?}"),
        }
    }
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_members_resting_order_only_changes_the_public_book() {
    let (mut observer, initial) =
        NativeObserver::from_save(&SessionManager::default(), two_member_day_end())
            .await
            .unwrap();
    let host = Arc::clone(observer.handles());
    host.enqueue_as(1, AccountId(1), order(Side::Buy))
        .await
        .unwrap();
    host.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("委托入簿后应收到最新一拍")
    };
    let book = &batch.frames[0].timeseries_payload.markets[&StockId(1)];
    assert_eq!(book.bids, [(Money::from_cents(1000), 100)]);
    assert_eq!(
        batch.runtime.account(),
        &initial.snapshot.accounts[&AccountId(0)]
    );
    assert!(batch.runtime.working_orders().is_empty());
    observer.accept(cursor).unwrap();
    let refreshed = refresh(&mut observer, []).await;
    assert_local(&refreshed.snapshot);
    assert_eq!(&refreshed.snapshot.markets[&StockId(1)], book);
    assert!(refreshed.working_orders.is_empty());
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_display_window_is_bounded_without_truncating_the_trade_log() {
    let mut observer = local(4, 0).await;
    let host = Arc::clone(observer.handles());
    assert_eq!(RECENT_PLAYER_TRADES_LIMIT, 200);
    for _ in 0..=RECENT_PLAYER_TRADES_LIMIT / 2 {
        cross(&host).await;
    }
    host.complete_and_advance_civil_day(1).await.unwrap();
    let baseline = refresh(&mut observer, (1..=4).map(Tick).chain([Civil(4)])).await;
    let slot = host.save(1, None).await.unwrap();
    let rows = &slot.personal_trade_confirmations[&AccountId(0)];
    assert_eq!(rows.len(), 202);
    assert_eq!(baseline.recent_trades.len(), RECENT_PLAYER_TRADES_LIMIT);
    for (display, saved) in baseline.recent_trades.iter().zip(rows.iter().rev()) {
        assert_eq!(&display.confirmation, saved);
        assert_eq!(display.timing.unwrap().tick, 1);
    }
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_day_and_previous_close_share_one_baseline_cut() {
    let mut observer = local(4, 0).await;
    let host = Arc::clone(observer.handles());
    cross(&host).await;
    let day = host.complete_and_advance_civil_day(1).await.unwrap();
    cross(&host).await;
    host.step_once(1).await.unwrap();
    let baseline = refresh(&mut observer, (1..=4).map(Tick).chain([Civil(4), Tick(5)])).await;
    assert_both_legs(&baseline.recent_trades[..2], 1, 5);
    assert_both_legs(&baseline.recent_trades[2..], 0, 1);
    assert_eq!(
        baseline.recent_trades[0].confirmation.civil_date,
        day.boundary.next_date
    );
    assert_eq!(
        baseline.recent_trades[2].confirmation.civil_date,
        day.boundary.settled_date
    );
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wire_clients_do_not_materialize_local_trade_rows() {
    let manager = SessionManager::default();
    let session_id = manager
        .new_session(setup(), 42, native_host::MemoryEventSink::new())
        .await
        .unwrap();
    let host = manager.remove(&session_id).await.unwrap();
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    host.list_stock(1, issued, vec![(AccountId(0), 100)])
        .await
        .unwrap();
    cross(&host).await;
    host.complete_and_advance_civil_day(1).await.unwrap();
    let save = host.save(1, None).await.unwrap();
    assert_eq!(save.personal_trade_confirmations[&AccountId(0)].len(), 2);
    let baseline = host.query_baseline(1).await.unwrap();
    assert!(baseline.recent_trades.is_empty());
    assert!(serde_json::to_value(&baseline)
        .unwrap()
        .get("recent_trades")
        .is_none());
    host.shutdown().await.unwrap();
}

#[test]
fn market_close_before_civil_settlement_keeps_the_trade_on_its_original_day() {
    use engine::session::protocol::{PlayerTradeTimes, ProtocolSession};
    let mut market = ProtocolSession::new(setup(), 42).unwrap();
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    market.list_stock(issued, &[(AccountId(0), 100)]).unwrap();
    for side in [Side::Sell, Side::Buy] {
        market
            .enqueue_player_intent(AccountId(0), order(side))
            .unwrap();
    }
    for _ in 0..4 {
        market.step_frame().unwrap();
    }
    assert_eq!(market.day(), 1);
    assert_eq!(market.civil_date(), setup().start_date);
    let mut times = PlayerTradeTimes::default();
    let before = times.capture(&market);
    assert_both_legs(&before, 0, 1);
    let civil = market.end_civil_day_update().unwrap();
    times.record_day(&market, &civil);
    assert_eq!(times.capture(&market), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_save_matches_restore_without_reusing_retired_trade_times() {
    let mut original = local(4, 0).await;
    let host = Arc::clone(original.handles());
    cross(&host).await;
    host.complete_and_advance_civil_day(1).await.unwrap();
    let before = refresh(&mut original, (1..=4).map(Tick).chain([Civil(4)])).await;
    assert_both_legs(&before.recent_trades, 0, 1);
    let slot = host.save(1, None).await.unwrap();
    let restored = host.restore(1, slot.clone()).await.unwrap();
    original.install_baseline(&restored).await.unwrap();
    let (mut opened, baseline) = NativeObserver::from_save(&SessionManager::default(), slot)
        .await
        .unwrap();
    assert_eq!(baseline.snapshot, restored.snapshot);
    assert_eq!(baseline.civil_date, restored.civil_date);
    assert_eq!(baseline.working_orders, restored.working_orders);
    assert_eq!(baseline.stock_catalog, restored.stock_catalog);
    assert_eq!(baseline.company_catalog, restored.company_catalog);
    assert_eq!(baseline.recent_trades, restored.recent_trades);
    assert_eq!(baseline.recent_trades.len(), 2);
    for (row, previous) in baseline.recent_trades.iter().zip(&before.recent_trades) {
        assert_eq!(row.confirmation, previous.confirmation);
        assert_eq!(row.timing, None);
    }
    host.step_once(2).await.unwrap();
    opened.handles().step_once(1).await.unwrap();
    let NativeEvent::Tick {
        batch: expected,
        cursor: old,
    } = receive(&mut original).await
    else {
        panic!("换代后缺少行情")
    };
    let NativeEvent::Tick { batch, cursor } = receive(&mut opened).await else {
        panic!("新开后缺少行情")
    };
    assert_eq!(batch.frames, expected.frames);
    assert_eq!(batch.runtime.account(), expected.runtime.account());
    original.accept(old).unwrap();
    opened.accept(cursor).unwrap();
    host.shutdown().await.unwrap();
    opened.handles().shutdown().await.unwrap();
}
