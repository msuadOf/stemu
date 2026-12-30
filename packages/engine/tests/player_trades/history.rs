//! 日结只记时间。核对成交腿以实际已提交的 Trade 为准，不按价量或展示顺序猜测时间。
use super::*;
use engine::session::protocol::{CivilUpdate, NativeTrade, TickFrame, RECENT_PLAYER_TRADES_LIMIT};
use engine::Event;

fn local(ticks: u64, closing: u64) -> ProtocolSession {
    let mut config = setup();
    config.ticks_per_day = ticks;
    config.closing_auction_ticks = closing;
    let mut session = ProtocolSession::new(config, 42).unwrap();
    assert!(PlayerTradeTimes::default().capture(&session).is_empty());
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    session
        .list_stock(issued, &[(AccountId(0), 50_000)])
        .unwrap();
    session
}

fn cross(session: &mut ProtocolSession) {
    for side in [Side::Sell, Side::Buy] {
        session
            .enqueue_player_intent(AccountId(0), order(side))
            .unwrap();
    }
}

fn close(session: &mut ProtocolSession, times: &mut PlayerTradeTimes) -> CivilUpdate {
    while !session.civil_day_ready().unwrap() {
        session.step_frame().unwrap();
    }
    let update = session.end_civil_day_update().unwrap();
    times.record_day(session, &update);
    update
}

fn assert_matches_frames<'a>(
    rows: &[NativeTrade],
    frames: impl IntoIterator<Item = &'a TickFrame>,
) {
    let mut legs = Vec::new();
    for frame in frames {
        for event in frame.events() {
            if let Event::Trade {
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
    let visible = rows.iter().map(|row| {
        let time = row.timing.unwrap();
        (time.seq, time.tick, row.confirmation.side)
    });
    assert!(
        visible.eq(legs.into_iter().rev().take(RECENT_PLAYER_TRADES_LIMIT)),
        "本席交割必须与已提交的实际成交逐腿一致"
    );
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

#[test]
fn equal_price_and_size_keep_the_two_real_ticks_and_both_legs() {
    let mut session = local(4, 0);
    let times = PlayerTradeTimes::default();
    let frames = [(); 2].map(|_| {
        cross(&mut session);
        session.step_frame().unwrap()
    });
    let recent = times.capture(&session);
    assert_matches_frames(&recent, frames.iter().map(AsRef::as_ref));
    assert_both_legs(&recent[..2], 0, 2);
    assert_both_legs(&recent[2..], 0, 1);
    assert!(recent[1].confirmation.receipt_id > recent[2].confirmation.receipt_id);
    assert_eq!(times.capture(&session), recent);
    let snapshot = player_baseline(&session).snapshot;
    let next = session.step_frame().unwrap();
    assert_eq!(next.seq_from, snapshot.seq);
    assert!(!next
        .events()
        .any(|event| matches!(event, Event::Trade { .. })));
}

#[test]
fn skipping_the_trade_and_civil_update_does_not_skip_the_trade_time() {
    let mut session = local(8, 0);
    let mut times = PlayerTradeTimes::default();
    for _ in 0..5 {
        session.step_frame().unwrap();
    }
    cross(&mut session);
    let civil = close(&mut session, &mut times);
    let baseline = player_baseline(&session);
    let recent = times.capture(&session);
    assert_eq!(baseline.civil_date, civil.boundary.next_date);
    assert_matches_frames(&recent, &civil.refresh.intraday);
    assert_both_legs(&recent, 0, 6);
    assert_eq!(
        recent[0].confirmation.civil_date,
        civil.boundary.settled_date
    );
    let next = session.step_frame().unwrap();
    assert_eq!(next.tick, baseline.snapshot.tick + 1);
    assert!(!next
        .events()
        .any(|event| matches!(event, Event::Trade { .. })));
}

#[test]
fn listing_keeps_closed_day_times_but_restore_never_borrows_them_from_the_retired_world() {
    let mut session = local(4, 0);
    let mut times = PlayerTradeTimes::default();
    cross(&mut session);
    close(&mut session, &mut times);
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605902".into());
    session.list_stock(issued, &[]).unwrap();
    assert_both_legs(&times.capture(&session), 0, 1);

    let save = session.save().unwrap();
    let receipts = &save.personal_trade_confirmations[&AccountId(0)];
    assert_eq!(receipts.len(), 2);
    let restored = ProtocolSession::restore(&save).unwrap();
    let times = PlayerTradeTimes::default();
    let recent = times.capture(&restored);
    assert_eq!(recent.len(), 2);
    for (row, original) in recent.iter().zip(receipts.iter().rev()) {
        assert_eq!(&row.confirmation, original);
        assert_eq!(row.timing, None);
    }
    assert_eq!(times.capture(&restored), recent);
}

#[test]
fn closing_auction_uses_the_last_tick_of_the_day_just_traded() {
    let mut session = local(8, 2);
    let mut times = PlayerTradeTimes::default();
    for _ in 0..6 {
        session.step_frame().unwrap();
    }
    cross(&mut session);
    let update = close(&mut session, &mut times);
    assert_eq!(player_baseline(&session).snapshot.day, 1);
    let recent = times.capture(&session);
    assert_matches_frames(&recent, &update.refresh.intraday);
    assert_both_legs(&recent, 0, 8);
}

#[test]
fn the_display_window_is_bounded_without_truncating_the_trade_log() {
    let mut session = local(4, 0);
    let mut times = PlayerTradeTimes::default();
    assert_eq!(RECENT_PLAYER_TRADES_LIMIT, 200);
    for _ in 0..=RECENT_PLAYER_TRADES_LIMIT / 2 {
        cross(&mut session);
    }
    let update = close(&mut session, &mut times);
    let recent = times.capture(&session);
    let slot = session.save().unwrap();
    let rows = &slot.personal_trade_confirmations[&AccountId(0)];
    assert_eq!(rows.len(), 202);
    assert_eq!(slot.player_trade_confirmations(), rows.as_slice());
    assert_matches_frames(&recent, &update.refresh.intraday);
    assert_eq!(recent.len(), RECENT_PLAYER_TRADES_LIMIT);
    for (display, saved) in recent.iter().zip(rows.iter().rev()) {
        assert_eq!(&display.confirmation, saved);
        assert_eq!(display.timing.unwrap().tick, 1);
    }
    let cursor = recent.last().unwrap().confirmation.receipt_id;
    assert!(session
        .personal_trade_confirmations_page(AccountId(0), Some(cursor))
        .iter()
        .eq(rows[..2].iter().rev()));
}

#[test]
fn active_day_and_previous_close_share_one_baseline_cut() {
    let mut session = local(4, 0);
    let mut times = PlayerTradeTimes::default();
    cross(&mut session);
    let day = close(&mut session, &mut times);
    cross(&mut session);
    let live = session.step_frame().unwrap();
    let recent = times.capture(&session);
    assert_matches_frames(&recent, day.refresh.intraday.iter().chain([live.as_ref()]));
    assert_both_legs(&recent[..2], 1, 5);
    assert_both_legs(&recent[2..], 0, 1);
    assert_eq!(recent[0].confirmation.civil_date, day.boundary.next_date);
    assert_eq!(recent[2].confirmation.civil_date, day.boundary.settled_date);
}

#[test]
fn market_close_before_civil_settlement_keeps_the_trade_on_its_original_day() {
    let mut session = local(4, 0);
    let mut times = PlayerTradeTimes::default();
    cross(&mut session);
    for _ in 0..4 {
        session.step_frame().unwrap();
    }
    assert_eq!(session.day(), 1);
    assert_eq!(session.civil_date(), setup().start_date);
    let before = times.capture(&session);
    assert_both_legs(&before, 0, 1);
    close(&mut session, &mut times);
    assert_eq!(times.capture(&session), before);
}

#[test]
fn opening_a_save_matches_restore_without_reusing_retired_trade_times() {
    let mut session = local(4, 0);
    let mut times = PlayerTradeTimes::default();
    cross(&mut session);
    close(&mut session, &mut times);
    let before = times.capture(&session);
    assert_both_legs(&before, 0, 1);

    let slot = session.save().unwrap();
    let mut restored = ProtocolSession::restore(&slot).unwrap();
    let mut opened = ProtocolSession::restore_owned(slot).unwrap();
    let baseline = player_baseline(&opened);
    let expected = player_baseline(&restored);
    assert_eq!(baseline.snapshot, expected.snapshot);
    assert_eq!(baseline.civil_date, expected.civil_date);
    assert_eq!(baseline.working_orders, expected.working_orders);
    assert_eq!(baseline.stock_catalog, expected.stock_catalog);
    assert_eq!(baseline.company_catalog, expected.company_catalog);
    let recent = PlayerTradeTimes::default().capture(&opened);
    assert_eq!(recent, PlayerTradeTimes::default().capture(&restored));
    assert_eq!(recent.len(), 2);
    for (row, previous) in recent.iter().zip(before) {
        assert_eq!(row.confirmation, previous.confirmation);
        assert_eq!(row.timing, None);
    }
    let advance = |market: &mut ProtocolSession| {
        let batch = engine::session::runner::manual::manual_tick(market, false).unwrap();
        (batch.frames, market.published_player_runtime().unwrap())
    };
    let (frames, player) = advance(&mut opened);
    let (expected, expected_player) = advance(&mut restored);
    assert_eq!(frames, expected);
    assert_eq!(player.account(), expected_player.account());
}
