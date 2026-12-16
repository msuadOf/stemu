use super::*;

#[test]
fn one_capture_keeps_cursor_catalog_and_owner_projection_together() {
    let setup = crate::session::npc_working_quote_tests::quote_setup(0);
    let session = ProtocolSession::new(setup, 42).unwrap();
    let captured = CapturedBaseline::capture(&session, Some(AccountId(0)), None).unwrap();
    assert_eq!(captured.snapshot.tick, session.tick());
    assert_eq!(captured.civil_date, session.civil_date());
    assert_eq!(captured.stock_catalog, session.stock_catalog_view());
    let public = CapturedBaseline::capture(&session, None, None).unwrap();
    assert!(public.working_orders.is_empty());
    assert!(public.failure.is_none());
}

#[test]
fn observing_existing_recovery_does_not_discover_or_reapply_a_new_failure() {
    let session =
        ProtocolSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    let failure = HostFailure::archive("存储故障");
    let captured =
        CapturedBaseline::capture(&session, Some(AccountId(0)), Some(failure.clone())).unwrap();
    assert_eq!(captured.failure, Some(failure));
    assert!(!captured.discovered_failure);
}

#[test]
fn captured_baseline_retains_compact_opening_auction_and_continuous_intraday_frames() {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.ticks_per_day = 30;
    setup.auction_ticks = 9;
    setup.closing_auction_ticks = 3;
    let mut session = ProtocolSession::new(setup, 42).unwrap();
    let initial = CapturedBaseline::capture(&session, Some(AccountId(0)), None).unwrap();
    assert!(initial.intraday.is_empty(), "开盘前基线不应包含当日分时帧");

    // 推进穿过开盘集合竞价（ticks 1..=6）、PreOpen（7..=9）与连续竞价前几拍（10..=15）
    for _ in 0..15 {
        session.step_frame().unwrap();
    }
    let captured = CapturedBaseline::capture(&session, Some(AccountId(0)), None).unwrap();
    assert!(
        !captured.intraday.is_empty(),
        "盘中基线必须携带当日压缩分时帧"
    );
    assert!(
        captured
            .intraday
            .windows(2)
            .all(|pair| pair[0].tick < pair[1].tick),
        "当日分时帧必须严格按 tick 递增"
    );
    assert!(
        captured.intraday.iter().all(|frame| frame.facts.is_empty()
            && frame.timeseries_payload.markets.is_empty()
            && frame.timeseries_payload.closed_daily_candles.is_empty()),
        "基线分时帧应剥离 facts/markets/closed_daily_candles 以保持轻量化"
    );
    assert!(
        captured.intraday.iter().any(|frame| frame
            .timeseries_payload
            .auction_points
            .values()
            .flatten()
            .any(|p| p.phase == crate::TradingPhase::CallAuction
                && p.kind == crate::session::protocol::AuctionPointKind::Completion)),
        "基线分时帧必须保留开盘集合竞价 Completion 点，供恢复竞价曲线与累计量基准"
    );
    assert!(
        captured
            .intraday
            .iter()
            .any(|frame| !frame.timeseries_payload.continuous_points.is_empty()),
        "基线分时帧必须保留连续竞价分钟点"
    );
}
