//! 经公开模拟入口验证本席成交时间的生命周期，不由调用方维护或重置索引。
#![cfg(feature = "verification-harness")]

use engine::session::{authority_contract::setup, OpaqueSubjectId};
use engine::{
    AccountId, Event, GameSession, Intent, LimitPrice, MarketCommit, Money,
    PersonalTradeHistoryRequest, PlayerTradeLeg, Side, Simulation, StockCode, StockId, StockSpec,
    TickFrame,
};

fn issue(code: &str) -> StockSpec {
    StockSpec {
        code: StockCode(code.into()),
        ..setup().stocks.remove(0)
    }
}

fn order(side: Side) -> Intent {
    Intent::PlaceLimit {
        code: StockId(1),
        side,
        qty: 100,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
    }
}

fn history() -> PersonalTradeHistoryRequest {
    let date = setup().start_date;
    PersonalTradeHistoryRequest {
        date_from: date,
        date_to: date,
        stock: Some(StockId(1)),
        side: None,
        before_receipt: None,
        as_of_receipt: None,
        page_size: 100,
    }
}

fn crossed() -> Simulation {
    let mut market = Simulation::new(setup(), 42).unwrap();
    assert_eq!(
        market.list_stock(issue("605901"), 50_000).unwrap(),
        StockId(1)
    );
    let input = market.input();
    input.submit(order(Side::Sell)).unwrap();
    input.submit(order(Side::Buy)).unwrap();
    let mut trades = Vec::new();
    let mut legs = Vec::new();
    market
        .step(&mut |commit| {
            let MarketCommit::Ticks(batch) = commit else {
                panic!("单步不应跨日")
            };
            for frame in batch.frames {
                legs.extend(frame.player_trades());
                for event in frame.events() {
                    if let Event::Trade {
                        seq, maker, taker, ..
                    } = event
                    {
                        assert_eq!((*maker, *taker), (AccountId(0), AccountId(0)));
                        trades.push((*seq, frame.tick));
                    }
                }
            }
        })
        .unwrap();
    let &[(seq, tick)] = trades.as_slice() else {
        panic!("应恰好成交一次")
    };
    let rows = market.recent_trades();
    assert_eq!(rows.len(), 2);
    assert_eq!(legs.len(), 2);
    for (row, side, leg) in [(&rows[0], Side::Buy, 1), (&rows[1], Side::Sell, 0)] {
        let time = row.timing.unwrap();
        assert_eq!((time.day, time.seq, time.tick), (0, seq, tick));
        assert_eq!(row.confirmation.side, side);
        assert_eq!(row.confirmation.receipt_id, seq * 2 + leg);
        assert_eq!(row.confirmation.trade_seq(), seq);
        assert_eq!(
            legs[leg as usize].gross_cents().unwrap(),
            row.confirmation.gross_cents
        );
        assert_eq!(
            legs[leg as usize],
            PlayerTradeLeg {
                seq,
                tick,
                stock: StockId(1),
                side,
                price_cents: 1000,
                quantity_shares: 100,
            }
        );
    }
    market
}

#[test]
fn day_end_and_listing_keep_both_times_and_the_same_exclusive_history_cursor() {
    let mut market = crossed();
    let live = market.recent_trades();
    let first = market
        .player_trade_history(PersonalTradeHistoryRequest {
            page_size: 1,
            ..history()
        })
        .unwrap();
    assert_eq!(first.confirmations, [live[0].confirmation.clone()]);
    market.advance_day(&mut |_| {}).unwrap();
    assert_eq!(market.recent_trades(), live);
    market.list_stock(issue("605902"), 50_000).unwrap();
    assert_eq!(market.recent_trades(), live);
    let second = market
        .player_trade_history(PersonalTradeHistoryRequest {
            before_receipt: Some(first.next_cursor.unwrap()),
            as_of_receipt: Some(first.as_of_receipt),
            ..history()
        })
        .unwrap();
    assert_eq!(second.confirmations, [live[1].confirmation.clone()]);
    assert_eq!(second.next_cursor, None);
    market.shutdown().unwrap();
}

#[test]
fn failed_restore_keeps_times_and_successful_restore_and_open_clear_only_times() {
    let mut market = crossed();
    market.advance_day(&mut |_| {}).unwrap();
    let recent = market.recent_trades();
    let key = market.baseline().unwrap().latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    let mut invalid = (*slot).clone();
    invalid.snapshot.tick += 1;
    assert!(market.restore(invalid).is_err());
    assert_eq!(market.recent_trades(), recent);
    market.restore((*slot).clone()).unwrap();
    let opened = Simulation::from_save((*slot).clone()).unwrap();
    let mut expected = recent;
    for row in &mut expected {
        assert!(row.timing.take().is_some());
    }
    for current in [&market, &opened] {
        assert_eq!(current.recent_trades(), expected);
        let page = current.player_trade_history(history()).unwrap();
        assert!(page
            .confirmations
            .iter()
            .eq(expected.iter().map(|row| &row.confirmation)));
    }
    market.shutdown().unwrap();
    opened.shutdown().unwrap();
}

#[test]
fn a_second_members_sell_is_absent_from_both_local_history_views() {
    let mut exchange = GameSession::new(setup(), 42).unwrap();
    let other = exchange
        .join_market(OpaqueSubjectId::new("seller".into()).unwrap(), false)
        .unwrap()
        .account_id;
    exchange
        .list_stock(issue("605901"), &[(other, 100)])
        .unwrap();
    exchange
        .enqueue_player_intent(other, order(Side::Sell))
        .unwrap();
    exchange
        .enqueue_player_intent(AccountId(0), order(Side::Buy))
        .unwrap();
    for _ in 0..setup().ticks_per_day {
        exchange.step().unwrap();
    }
    exchange.end_civil_day().unwrap();
    let slot = exchange.save().unwrap();
    assert_eq!(slot.personal_trade_confirmations[&other].len(), 1);
    let mut market = Simulation::from_save(slot).unwrap();
    let recent = market.recent_trades();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].confirmation.side, Side::Buy);
    let page = market.player_trade_history(history()).unwrap();
    assert_eq!(page.confirmations, [recent[0].confirmation.clone()]);
    let mut closes = 0;
    market
        .advance_day(&mut |commit| {
            if let MarketCommit::Civil(update) = commit {
                assert!(update
                    .refresh
                    .snapshot
                    .accounts
                    .keys()
                    .copied()
                    .eq([AccountId(0)]));
                closes += 1;
            }
        })
        .unwrap();
    assert_eq!(closes, 1);
    market.shutdown().unwrap();
}

#[test]
fn listing_must_not_import_the_next_days_queued_buy_into_the_sealed_save() {
    let mut market = crossed();
    market.advance_day(&mut |_| {}).unwrap();
    let live = market.input().submit(order(Side::Buy)).unwrap();
    market.list_stock(issue("605902"), 50_000).unwrap();
    let key = market.baseline().unwrap().latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    let opened = Simulation::from_save((*slot).clone()).expect("挂牌后的日终档必须仍可打开");
    assert!(slot.pending_player.is_empty());
    assert_eq!(opened.baseline().unwrap().stock_catalog.len(), 3);
    assert_eq!(opened.recent_trades().len(), 2);
    assert!(!market.processed_inputs().includes(&live));
    market.step(&mut |_| {}).unwrap();
    assert!(market.processed_inputs().includes(&live));
    assert_eq!(market.baseline().unwrap().working_orders.len(), 1);
    market.shutdown().unwrap();
    opened.shutdown().unwrap();
}

fn assert_rejected_listing_is_atomic(spec: StockSpec, founder_shares: u64) {
    let mut market = Simulation::new(setup(), 42).unwrap();
    market.advance_day(&mut |_| {}).unwrap();
    let before = market.baseline().unwrap();
    let key = before.latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    let input = market.input();
    assert!(market.list_stock(spec, founder_shares).is_err());
    let after = market.baseline().unwrap();
    assert_eq!(after.stock_catalog, before.stock_catalog);
    assert_eq!(after.company_catalog, before.company_catalog);
    assert_eq!(after.snapshot, before.snapshot);
    assert!(std::sync::Arc::ptr_eq(
        &slot,
        &market.save_candidate(&key).unwrap()
    ));
    input
        .submit(Intent::PlaceLimit {
            code: StockId(0),
            side: Side::Buy,
            qty: 100,
            price: LimitPrice::Fixed(Money::from_cents(1000)),
        })
        .unwrap();
    assert_eq!(market.list_stock(issue("605901"), 100).unwrap(), StockId(1));
    market.shutdown().unwrap();
}

#[test]
fn invalid_listing_price_band_does_not_publish_a_partial_catalog() {
    let mut spec = issue("605901");
    spec.limit_pct = f64::NAN;
    assert_rejected_listing_is_atomic(spec, 100);
}

#[test]
fn overflowing_founder_cost_does_not_publish_a_partial_catalog() {
    let mut spec = issue("605901");
    spec.initial_price = Money::from_cents(i64::MAX / 100 + 1);
    assert_rejected_listing_is_atomic(spec, 100);
}

#[test]
fn listing_requires_a_valid_allocation_for_the_first_public_float() {
    let mut config = setup();
    config.npcs.retail_count = 1;
    config.float_allocation.between_kinds = engine::BetweenKindDistribution::Percentage {
        retail: 0.0,
        inst: 1.0,
        hot: 0.0,
    };
    let mut market = Simulation::new(config, 42).unwrap();
    let mut spec = issue("605901");
    spec.float_shares = 100;
    assert!(matches!(
        market.list_stock(spec, 100),
        Err(engine::SessionError::InvalidSetup(fault)) if fault.code == 1025
    ));
    assert_eq!(market.baseline().unwrap().stock_catalog.len(), 1);
    market.shutdown().unwrap();
}

#[test]
fn failed_listing_monitor_keeps_the_previous_sealed_catalog() {
    let mut market = Simulation::new(setup(), 42).unwrap();
    market.advance_day(&mut |_| {}).unwrap();
    market.list_stock(issue("605901"), 100).unwrap();
    let before = market.baseline().unwrap();
    let key = before.latest_checkpoint.unwrap();
    let slot = market.save_candidate(&key).unwrap();
    // 新股单独计价未溢出，加上上一只的市值后超出 Money 范围。
    let mut spec = issue("605902");
    spec.initial_price = Money::from_cents(i64::MAX / 100);
    assert!(market.list_stock(spec, 100).is_err());
    assert!(std::sync::Arc::ptr_eq(
        &slot,
        &market.save_candidate(&key).unwrap()
    ));
    assert_eq!(
        market.baseline().unwrap().stock_catalog,
        before.stock_catalog
    );
    market.shutdown().unwrap();
}

#[test]
fn frame_keeps_event_order_and_excludes_the_other_seat() {
    use engine::session::{pipeline::EventStableKey, protocol::EventFact};
    let facts = [(3, 1, 0), (2, 1, 2), (1, 0, 2)]
        .into_iter()
        .enumerate()
        .map(|(index, (seq, seller, buyer))| {
            let event = Event::Trade {
                seq,
                code: StockId(7),
                price: Money::from_cents(1234),
                qty: 101,
                maker: AccountId(seller),
                taker: AccountId(buyer),
            };
            EventFact {
                key: EventStableKey::for_event(&event, index as u64),
                event,
            }
        })
        .collect();
    let frame = TickFrame {
        tick: 91,
        seq_from: 0,
        seq_to: 3,
        facts,
        timeseries_payload: Default::default(),
    };
    assert!(frame.player_trades().eq(frame
        .events()
        .flat_map(|event| event.player_trades(frame.tick))));
    let mut legs = frame.player_trades();
    for (seq, side) in [(3, Side::Buy), (1, Side::Sell)] {
        let leg = legs.next().unwrap();
        assert_eq!(leg.gross_cents().unwrap(), 124634);
        assert_eq!(
            leg,
            PlayerTradeLeg {
                seq,
                tick: 91,
                stock: StockId(7),
                side,
                price_cents: 1234,
                quantity_shares: 101,
            }
        );
    }
    assert_eq!(legs.next(), None);
}

#[test]
fn a_constructed_trade_reports_amount_overflow_without_panicking() {
    let trade = Event::Trade {
        seq: 1,
        code: StockId(7),
        price: Money::from_cents(i64::MAX),
        qty: 100,
        maker: AccountId(0),
        taker: AccountId(1),
    };
    let leg = trade.player_trades(91).next().unwrap();
    assert!(matches!(
        leg.gross_cents(),
        Err(engine::MoneyError::Overflow { .. })
    ));
}
