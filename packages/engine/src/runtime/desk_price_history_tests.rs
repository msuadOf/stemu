//! price_history 只记录连续竞价逻辑 tick；Continue 与 Abort 保留精确值。

use super::*;

fn state(history_len: usize, ticks_per_day: u64, auction: u64, closing: u64) -> DeskState {
    state_with_groups(history_len, ticks_per_day, auction, closing, 1)
}

fn state_with_groups(
    history_len: usize,
    ticks_per_day: u64,
    auction: u64,
    closing: u64,
    groups: usize,
) -> DeskState {
    DeskState::new(
        DeskSetup {
            stock: 0,
            exchange: StockExchange::Shanghai,
            initial_price: 1000,
            limit_bps: 1000,
            max_order_qty_limit: 1_000_000,
            max_order_qty_market: 150_000,
            stamp_tax_exempt: false,
            ticks_per_day,
            auction_ticks: auction,
            closing_auction_ticks: closing,
            order_ttl_ticks: 10,
            history_len,
            initial_tick: 0,
            initial_day_start_tick: None,
            initial_orders: Vec::new(),
            initial_recent_prices: Vec::new(),
            initial_daily_bars: Vec::new(),
            initial_traded_days: 0,
            initial_market: None,
            initial_public_cutoff: 0,
            initial_next_serial: 1,
        },
        groups,
        Arc::new(GameConfig::proposed_defaults()),
    )
}

fn begin(state: &mut DeskState, tick: u64) {
    let context = super::super::calendar_test_support::open_tick(
        tick,
        state.setup.ticks_per_day,
        state.setup.auction_ticks,
        state.setup.closing_auction_ticks,
        1,
        crate::CivilDate::from_iso("2026-01-05").unwrap(),
    );
    state.begin_tick(tick, context).unwrap();
}

fn history(state: &DeskState) -> Vec<i64> {
    state.market.recent_prices.iter().copied().collect()
}

#[test]
fn history_samples_before_continuous_phase_and_excludes_both_auction_windows() {
    let mut state = state(8, 8, 3, 2);
    let mut expected = Vec::new();
    for tick in 1..=8 {
        begin(&mut state, tick);
        state.market.last_price = 1000 + tick as i64;
        state.market.trade_count = 1; // 本 fixture 直接给定已成交的价格事实。
        state.finish_round(tick).unwrap();
        if (4..=6).contains(&tick) {
            expected.push(1000 + tick as i64);
        }
        assert_eq!(history(&state), expected, "实际执行相位使用 tick-1：{tick}");
        assert_eq!(
            state.public_snapshot_arc(tick).unwrap().recent_prices,
            expected
        );
    }
}

fn finish_three_rounds(state: &mut DeskState) {
    for (round, price) in [1001, 1002, 1003].into_iter().enumerate() {
        state.cur_round = round as u32;
        state.market.last_price = price;
        state.market.trade_count = 1; // Continue 的给定价格代表当日已有成交。
        state.finish_round(1).unwrap();
    }
}

#[test]
fn continuous_continue_keeps_one_sample_with_the_final_round_price() {
    let mut state = state(4, 10, 0, 0);
    state.market.recent_prices = VecDeque::from([900, 950]);
    begin(&mut state, 1);
    finish_three_rounds(&mut state);
    assert_eq!(history(&state), vec![900, 950, 1003]);
    assert_eq!(
        state.public_snapshot_arc(1).unwrap().recent_prices,
        history(&state)
    );
}

#[test]
fn full_window_continue_abort_restores_every_original_price() {
    let mut state = state(3, 10, 0, 0);
    state.market.recent_prices = VecDeque::from([900, 925, 950]);
    let before = state.state_hash();
    begin(&mut state, 1);
    finish_three_rounds(&mut state);
    assert_eq!(history(&state), vec![925, 950, 1003]);
    state.rollback();
    assert_eq!(history(&state), vec![900, 925, 950]);
    assert_eq!(
        state.state_hash(),
        before,
        "Abort 必须恢复整值，不能只恢复长度"
    );
    begin(&mut state, 1);
    state.market.last_price = 1004;
    state.market.trade_count = 1;
    state.finish_round(1).unwrap();
    assert_eq!(history(&state), vec![925, 950, 1004]);
}

#[test]
fn rotating_a_full_nonuniform_history_invalidates_the_public_view() {
    let mut state = state(2, 1000, 0, 0);
    state.market.recent_prices = VecDeque::from([1000, 1200]);
    state.market.candle = Some(DeskCandle {
        open: 1000,
        high: 1200,
        low: 1000,
        close: 1000,
        volume: 0,
    });
    begin(&mut state, 1);
    let before = state.public_snapshot_arc(1).unwrap();
    state.finish_round(1).unwrap();
    let after = state.public_snapshot_arc(1).unwrap();
    assert_eq!(before.recent_prices, vec![1000, 1200]);
    assert_eq!(after.recent_prices, vec![1200, 1000]);
    assert!(!Arc::ptr_eq(&before, &after));
}

#[test]
fn direct_zero_capacity_history_is_rejected_before_sampling() {
    let mut state = state(0, 10, 0, 0);
    begin(&mut state, 1);
    let error = state.finish_round(1).unwrap_err();
    assert!(
        matches!(error, RuntimeError::ProtocolInvariant { detail } if detail.contains("history_len"))
    );
    assert!(state.market.recent_prices.is_empty());
}

#[test]
fn ex_rights_desk_prepare_is_private_and_abort_preserves_market() {
    let mut desk = state(4, 10, 0, 0);
    let id = super::super::protocol::AdminTransactionId(1);
    let before = desk.state_hash();
    let request = super::super::protocol::DeskExRightsRequest {
        stock: 0,
        expected_last_close: 1000,
        reference_price: 800,
    };
    desk.prepare_ex_rights(id, request).unwrap();
    assert_eq!(desk.market.last_close, 1000);
    desk.finish_ex_rights(id, false).unwrap();
    assert_eq!(desk.state_hash(), before);
}

#[test]
fn ex_rights_commit_changes_only_reference_and_rejects_stale_requests() {
    let mut desk = state(4, 10, 0, 0);
    let id = super::super::protocol::AdminTransactionId(2);
    let request = super::super::protocol::DeskExRightsRequest {
        stock: 0,
        expected_last_close: 1000,
        reference_price: 800,
    };
    desk.prepare_ex_rights(id, request).unwrap();
    desk.finish_ex_rights(id, true).unwrap();
    assert_eq!(desk.market.last_close, 800);
    assert_eq!(desk.market.last_price, 1000);
    let public = desk.build_public(1).unwrap();
    assert_eq!(public.last_price, 1000, "保留原始最后成交事实");
    assert_eq!(
        public.observation_price(),
        800,
        "无成交按除权参考价观察和估值"
    );
    desk.reset_market_for_new_day();
    assert_eq!(
        desk.market.last_close, 800,
        "无成交日不得把旧成交价覆盖除权锚"
    );
    assert!(desk.prepare_ex_rights(id, request).is_err());
}

#[test]
fn ex_reference_drives_empty_book_cage_until_first_trade() {
    let mut desk = state(4, 10, 0, 0);
    let id = super::super::protocol::AdminTransactionId(3);
    let request = super::super::protocol::DeskExRightsRequest {
        stock: 0,
        expected_last_close: 1000,
        reference_price: 800,
    };
    let candidate = desk.prepare_ex_rights(id, request).unwrap();
    assert_eq!(candidate.view.min_sell_price, 784);
    desk.finish_ex_rights(id, true).unwrap();
    assert_eq!(desk.continuous_reference(Side::Sell), 800);
    desk.market.trade_count = 1;
    desk.market.last_price = 820;
    assert_eq!(desk.continuous_reference(Side::Sell), 820);
    assert_eq!(
        desk.build_public(1).unwrap().observation_price(),
        820,
        "真实成交后恢复以成交价观察"
    );
}

#[test]
fn ex_prepare_rejects_overflow_before_install_and_commit_retires_old_undo() {
    let mut desk = state(4, 10, 0, 0);
    let id = super::super::protocol::AdminTransactionId(4);
    let mut request = super::super::protocol::DeskExRightsRequest {
        stock: 0,
        expected_last_close: 1000,
        reference_price: i64::MAX,
    };
    assert!(desk.prepare_ex_rights(id, request).is_err());
    assert_eq!(desk.market.last_close, 1000);
    desk.snapshot_drain_market();
    request.reference_price = 800;
    desk.prepare_ex_rights(id, request).unwrap();
    desk.finish_ex_rights(id, true).unwrap();
    assert!(desk.undo.is_empty());
    assert_eq!(desk.committed_tick, desk.cur_tick);
    assert_eq!(desk.sealed_drain_tick, Some(desk.cur_tick));
    desk.rollback();
    assert_eq!(desk.market.last_close, 800);
}

#[test]
fn ex_empty_tick_marks_new_reference_then_real_trade_preserves_old_history() {
    let mut desk = state(8, 10, 0, 0);
    desk.market.recent_prices = VecDeque::from([990, 1000]);
    let id = super::super::protocol::AdminTransactionId(5);
    desk.prepare_ex_rights(
        id,
        super::super::protocol::DeskExRightsRequest {
            stock: 0,
            expected_last_close: 1000,
            reference_price: 800,
        },
    )
    .unwrap();
    desk.finish_ex_rights(id, true).unwrap();
    begin(&mut desk, 1);
    desk.finish_round(1).unwrap();
    assert_eq!(desk.market.last_price, 1000, "空拍不能伪造原始成交");
    assert_eq!(desk.market.trade_count, 0);
    assert_eq!(
        desk.market.candle.unwrap(),
        DeskCandle {
            open: 800,
            high: 800,
            low: 800,
            close: 800,
            volume: 0
        }
    );
    assert_eq!(
        history(&desk),
        vec![990, 1000, 800],
        "只追加当前新单位观察点"
    );
    let empty_minutes = desk.market.minute_closes.clone();
    assert!(!empty_minutes.is_empty());
    assert!(empty_minutes.iter().all(|(_, price)| *price == 800));
    begin(&mut desk, 2);
    let purse = buy_purse_limit(&desk.config, Money::from_cents(810), 100, Money::ZERO)
        .unwrap()
        .cents();
    for (owner, side, purse) in [((0, 0), Side::Sell, 0), ((0, 1), Side::Buy, purse)] {
        desk.place(
            2,
            owner,
            side,
            RoutedPrice::Fixed(810),
            100,
            purse,
            None,
            false,
            None,
            #[cfg(feature = "simulation-diagnostics")]
            super::super::diagnostics::OperationSource::NonPlayerUnresolved,
        )
        .unwrap();
    }
    desk.finish_round(2).unwrap();
    assert_eq!(desk.market.last_price, 810);
    assert_eq!(desk.market.trade_count, 1, "只有真实成交计数");
    assert_eq!(
        desk.market.candle.unwrap(),
        DeskCandle {
            open: 810,
            high: 810,
            low: 810,
            close: 810,
            volume: 100
        }
    );
    assert_eq!(history(&desk), vec![990, 1000, 800, 810]);
    assert_eq!(
        &desk.market.minute_closes[..empty_minutes.len()],
        empty_minutes.as_slice(),
        "已有分钟观察不可追溯改写"
    );
    assert_eq!(desk.market.minute_closes.last().unwrap().1, 810);
    assert_eq!(desk.market.minute_bars.len(), 1);
    assert_eq!(desk.market.minute_bars[0].trade_count, 1);
}

#[test]
fn group_admission_preserves_fifo_when_later_group_arrives_first() {
    let mut desk = state_with_groups(8, 8, 3, 2, 2);
    begin(&mut desk, 1);
    let place = |owner| DeskIn::Place {
        player_order: false,
        motive: None,
        owner,
        side: Side::Sell,
        price: RoutedPrice::Fixed(1000),
        qty: 100,
        purse: 0,
        #[cfg(feature = "simulation-diagnostics")]
        source: super::super::diagnostics::OperationSource::NonPlayerUnresolved,
    };
    assert!(!desk
        .accept_group_ops(1, 1, vec![place((1, 0))], true)
        .unwrap());
    assert!(!desk
        .accept_group_ops(1, 0, vec![place((0, 1))], false)
        .unwrap());
    assert!(desk
        .accept_group_ops(1, 0, vec![place((0, 0))], true)
        .unwrap());
    let owners: Vec<_> = desk.lifecycle_facts.iter().map(|fact| fact.owner).collect();
    assert_eq!(owners, [(0, 1), (0, 0), (1, 0)]);
}

#[test]
fn one_sided_opening_preserves_unfilled_decision() {
    let mut desk = state(8, 8, 2, 2);
    begin(&mut desk, 1);
    desk.place(
        1,
        (0, 0),
        Side::Sell,
        RoutedPrice::Fixed(990),
        100,
        0,
        None,
        false,
        Some(super::super::opening_motive::OpeningMotive::Retail {
            account: crate::AccountId(17),
            style: crate::strategy::RetailStyle::Panic,
            reason: crate::behavior::DecisionReason::PositionRisk,
            action: crate::behavior::PositionAction::Exit,
            basis: Some((Money::from_cents(1000), Money::from_cents(913))),
            observed_bp: Some(-870),
            threshold_bp: Some(-800),
            driver: None,
            score: None,
        }),
        #[cfg(feature = "simulation-diagnostics")]
        super::super::diagnostics::OperationSource::NonPlayerUnresolved,
    )
    .unwrap();
    desk.finish_round(1).unwrap();
    begin(&mut desk, 2);
    desk.finish_round(2).unwrap();
    let book = desk
        .auction_facts
        .last()
        .unwrap()
        .opening_book
        .as_ref()
        .unwrap();
    let orders = book.orders.as_ref().unwrap();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].filled, 0);
    assert!(orders[0].motive.contains("触发个人止损线，计划清仓"));
    assert!(orders[0].motive.contains("成本 10.00 元，观察价 9.13 元"));
    assert!(orders[0].motive.contains("-8.70%"));
    assert!(orders[0].motive.contains("-8.00%"));
}

#[test]
fn opening_indicative_restore_uses_last_completed_tick_without_replaying_facts() {
    use crate::StrategyMode::{Real, Simple};
    let seed = |serial, side, qty, purse| DeskRestingSeed {
        owner: (0, u32::from(side == Side::Sell)),
        side,
        price: 950,
        qty,
        purse,
        filled_value: 0,
        filled_qty: 0,
        charged_commission: 0,
        charged_stamp_tax: 0,
        charged_transfer_fee: 0,
        accepted_delivered: true,
        serial,
    };
    for (tick, mode, expected) in [
        (0, Real, None),
        (2, Real, Some((950, 100))),
        (3, Real, Some((950, 100))),
        (4, Real, None),
        (2, Simple, None),
    ] {
        let mut setup = state(8, 30, 6, 3).setup;
        setup.initial_tick = tick;
        setup.initial_day_start_tick = Some(0);
        setup.initial_orders.push(seed(1, Side::Buy, 200, 191_000));
        if tick < 4 {
            setup.initial_orders.push(seed(2, Side::Sell, 100, 0));
        }
        let mut config = GameConfig::proposed_defaults();
        config.strategy_mode = mode;
        let (restored, view) = prepare_desk(setup, 1, Arc::new(config)).unwrap();
        assert_eq!(view.opening_indicative, expected, "tick={tick} {mode:?}");
        assert!(restored.auction_facts.is_empty());
        assert!(restored.lifecycle_facts.is_empty());
        if tick < 4 {
            assert_eq!((view.best_bid, view.best_ask), (None, None));
            assert!(view.depth_bids.is_empty() && view.depth_asks.is_empty());
        } else {
            assert_eq!(view.best_bid, Some(950));
        }
    }
}
