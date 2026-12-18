use crate::session::{RetailOrderDiagnosticEvent, StepFatal};
use crate::strategy::ZiNoiseStrategy;
use crate::{
    AccountId, Event, GameSession, Intent, Money, OrderId, RejectionReason, Side, StockId,
    TradingPhase,
};

#[cfg(all(test, libos_native))]
#[cfg(all(test, libos_native))]
#[cfg(all(test, libos_native))]
#[cfg(all(test, libos_native))]
#[test]
fn compute_context_shared_sessions_preserve_budget_and_failure_atomicity() {
    let compute = crate::ComputeContext::with_workers(2).unwrap();
    compute.install(|| {
        use crate::compute::parallel::*;
        (0..4).into_par_iter().for_each(|seed| {
            let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
            setup.npcs.retail_count = 2;
            let mut session = GameSession::new_with_compute(setup, seed, compute.clone()).unwrap();
            for account in 1..=2 {
                crate::session::npc_working_quote_tests::force_attention_candidate(
                    &mut session,
                    AccountId(account),
                    0,
                );
            }
            session.step_with_commit_evidence().unwrap();
            let before = session.business_state_hash().unwrap();
            session.inject_post_shadow_failure(StepFatal::InvariantViolation {
                description: "计算任务完成后注入失败".into(),
                location: "compute_context_atomicity".into(),
            });
            assert!(session.step().is_err());
            assert_eq!(session.business_state_hash().unwrap(), before);
            assert!(std::sync::Arc::ptr_eq(session.compute_context(), &compute));
        });
    });
}

fn empty_session_at(tick: u64, closing_auction_ticks: u64) -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(900);
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.closing_auction_ticks = closing_auction_ticks;
    let mut session = GameSession::new(setup, 42).unwrap();
    session.state.tick = tick;
    session.fixture_sync_market_modes_for_test();
    if tick > 0 {
        crate::session::pipeline::staged_decision::stage(
            crate::session::pipeline::NpcDecisionHandover::new(
                tick,
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ),
        );
    }
    session
}

fn reachable_session_at(tick: u64, closing_auction_ticks: u64) -> GameSession {
    if tick < 600 {
        return empty_session_at(tick, closing_auction_ticks);
    }
    let mut session = empty_session_at(599, closing_auction_ticks);
    session
        .step()
        .expect("opening completion must establish the day's candle state");
    session.state.tick = tick;
    session.fixture_sync_market_modes_for_test();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            tick,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
    );
    session
}

fn small_boundary_session() -> GameSession {
    boundary_session_with(3, 8, 1)
}

/// 日 K 相位状态机（方案 B）边界参数化底座：拍卖窗/收盘窗/tick 密度
/// 可调——tpd=1（每拍日界）与 closing=0（无收盘竞价）两型守卫。
fn boundary_session_with(auction_ticks: u64, tpd: u64, closing: u64) -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(auction_ticks);
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.ticks_per_day = tpd;
    setup.closing_auction_ticks = closing;
    GameSession::new(setup, 42).unwrap()
}

#[test]
fn public_step_dispatches_each_market_phase_and_commits_its_evidence() {
    let cases = [
        (0, 10, TradingPhase::CallAuction),
        (600, 10, TradingPhase::PreOpen),
        (900, 10, TradingPhase::Continuous),
        (15_290, 10, TradingPhase::ClosingAuction),
    ];

    for (tick, closing_auction_ticks, expected_phase) in cases {
        let mut session = reachable_session_at(tick, closing_auction_ticks);
        assert_eq!(session.phase(), expected_phase);
        let (events, evidence) = session.step_with_commit_evidence().unwrap();

        assert_eq!(session.tick(), tick + 1);
        assert_eq!(
            evidence.next_receipt_index(),
            session.save().unwrap().runtime_state.next_receipt_base
        );
        match expected_phase {
            TradingPhase::CallAuction | TradingPhase::ClosingAuction => assert!(events.iter().any(
                |event| matches!(event, Event::AuctionTick { phase, .. } if *phase == expected_phase)
            )),
            TradingPhase::PreOpen => assert!(events.is_empty()),
            TradingPhase::Continuous => assert!(
                events
                    .iter()
                    .any(|event| matches!(event, Event::PriceTick { .. }))
            ),
        }
    }
}

#[test]
fn preparing_each_market_phase_leaves_authority_untouched_until_commit() {
    for (tick, closing_auction_ticks) in [(0, 10), (600, 10), (900, 10), (15_290, 10)] {
        let mut session = reachable_session_at(tick, closing_auction_ticks);
        let business_before = session.business_state_hash().unwrap();
        let session_before = session.session_state_hash().unwrap();
        match session.phase() {
            TradingPhase::Continuous => {
                drop(super::market_tick_transaction::prepare_market_tick(&mut session).unwrap());
            }
            TradingPhase::CallAuction | TradingPhase::ClosingAuction => {
                drop(super::market_tick_transaction::prepare_market_tick(&mut session).unwrap());
            }
            TradingPhase::PreOpen => {
                drop(
                    super::market_tick_transaction::prepare_market_tick_with_evidence(
                        &mut session,
                        true,
                    )
                    .unwrap(),
                );
            }
        }
        assert_eq!(session.business_state_hash().unwrap(), business_before);
        assert_eq!(session.session_state_hash().unwrap(), session_before);
        assert_eq!(session.tick(), tick);
    }
}

#[test]
fn two_npc_requests_and_player_request_share_stock_price_time_rules() {
    let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
    setup.npcs.retail_count = 2;
    let code = setup.stocks[0].code.clone();
    let mut session = GameSession::new(setup, 8).unwrap();
    let code = session.stock_id(&code.0).unwrap();
    let first = AccountId(1);
    let second = AccountId(2);
    let player = AccountId(0);
    for account in [first, second] {
        session
            .fixture_account_mut(&account)
            .unwrap()
            .fixture_set_cash(Money::from_cents(1_000_000));
    }
    let intents = [first, second]
        .into_iter()
        .map(|account| {
            session
                .state
                .ingress_receipt_cursors
                .receive(
                    account,
                    Intent::PlaceLimit {
                        code,
                        side: Side::Buy,
                        price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                        qty: 200,
                    },
                )
                .unwrap()
        })
        .collect();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            session.state.tick,
            vec![first, second],
            intents,
            Vec::new(),
        ),
    );
    session
        .enqueue_player_intent(
            player,
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 100,
            },
        )
        .unwrap();

    let events = session.step().unwrap();

    let mut accepted = events
        .iter()
        .filter_map(|event| match event {
            Event::OrderAccepted {
                account,
                id,
                remaining_qty,
                ..
            } => Some((*account, *id, *remaining_qty)),
            _ => None,
        })
        .collect::<Vec<_>>();
    accepted.sort_by_key(|(account, _, _)| *account);
    assert_eq!(
        accepted
            .iter()
            .map(|(account, _, qty)| (*account, *qty))
            .collect::<Vec<_>>(),
        vec![(player, 100), (first, 200), (second, 200)]
    );
    let ids = accepted
        .iter()
        .map(|(_, id, _)| *id)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        ids,
        [OrderId(1), OrderId(2), OrderId(3)].into_iter().collect()
    );
    // D5 读面适配：runtime 下簿权威在 desk（session 旧簿恒空）——
    // bid_depth/resting_orders_for 断言经 desk 簿事实读面承载。
    if crate::runtime::step_runtime_enabled() {
        let book = session.runtime_resting_book_for_test(&code);
        let bid_total: u64 = book
            .iter()
            .filter(|(_, side, price, _)| *side == Side::Buy && *price == Money::from_cents(900))
            .map(|(_, _, _, qty)| *qty)
            .sum();
        assert_eq!(bid_total, 500);
        for (owner, expected) in [(first, 200u64), (second, 200), (player, 100)] {
            assert_eq!(
                book.iter()
                    .find(|(account, side, _, _)| *account == owner && *side == Side::Buy)
                    .map(|(_, _, _, qty)| *qty)
                    .unwrap_or(0),
                expected,
                "desk 簿 {owner:?} 的买侧余量"
            );
        }
    } else {
        assert_eq!(
            session.state.markets[&code].bid_depth(),
            vec![(Money::from_cents(900), 500)]
        );
        assert_eq!(
            session.state.markets[&code].resting_orders_for(first)[0].qty,
            200
        );
        assert_eq!(
            session.state.markets[&code].resting_orders_for(second)[0].qty,
            200
        );
        assert_eq!(
            session.state.markets[&code].resting_orders_for(player)[0].qty,
            100
        );
    }
    assert!(session.state.pending_player.is_empty());
}

#[test]
fn npc_request_uses_available_cash_when_it_enters_the_next_tick() {
    // D5 pin+登记（旧管线专有机制）：staged_decision 桥=旧管线 NPC
    // 准备域的队列产物面（runtime 下 staged 仅构造期消费一次——
    // peek_any 的"驱动中检视"形态不适用）。等价锚：组端 purse 校验
    // 与 qty0 拒收承载下单侧防御；ADR-0022 尺度复核面由翻转批
    // batch1 现金对拍承载。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    for has_exact_cash in [true, false] {
        let mut session = GameSession::new(
            crate::session::npc_working_quote_tests::retail_quote_setup(),
            8,
        )
        .unwrap();
        let account = AccountId(1);
        session
            .fixture_account_mut(&account)
            .unwrap()
            .set_strategy(Box::new(ZiNoiseStrategy::new(1.0, 900, 0.5).unwrap()));
        super::npc_state_projection_tests::use_buy_imbalance_analysis(&mut session, account);
        let observed_tick = session.tick();
        crate::session::npc_working_quote_tests::force_attention_candidate(
            &mut session,
            account,
            observed_tick + 1,
        );

        // T3 形状适配（A4 失败 4 处置+B 类登记）：D(a) 不再跨调用可见——先推
        // 进到消费 tick 前一拍，再经 cfg(test) 适配器把该 epoch 批次显式排队
        // （等价旧 tail 产物的可检视窗口），保留「已知数量订单 vs 现金额外
        // 复核（ADR-0022）」的原始断言面；生产路径不受影响。
        session.step().unwrap();
        crate::session::pipeline::queue_npc_for_next_tick(&mut session).unwrap();
        let queued = crate::session::pipeline::staged_decision::peek_any().unwrap();
        assert_eq!(queued.observed_tick(), session.tick());
        let [crate::session::ReceiptBearingIntent {
            owner,
            intent:
                Intent::PlaceLimit {
                    code,
                    side: Side::Buy,
                    price: crate::LimitPrice::Highest,
                    qty,
                },
            ..
        }] = queued.intents()
        else {
            panic!(
                "expected one queued Highest buy, got {:?}",
                queued.intents()
            );
        };
        assert_eq!(*owner, account);
        assert!(*qty > 0 && *qty % 100 == 0);
        // ADR-0022 sizes Highest buys against the daily upper limit including fees.
        // The test concerns next-tick admission, not the strategy's chosen position size.
        let required_cash = crate::session::buy_order_reservation(
            &session.state.setup.config,
            session.state.markets[code].up_stop().unwrap(),
            *qty,
            Money::ZERO,
        )
        .unwrap();
        assert!(session.state.accounts[&account].cash() >= required_cash);
        let expected_qty = *qty;
        session
            .fixture_account_mut(&account)
            .unwrap()
            .fixture_set_cash(if has_exact_cash {
                required_cash
            } else {
                required_cash.sub(Money::from_cents(1)).unwrap()
            });
        let events = session.step().unwrap();
        if has_exact_cash {
            assert!(events.iter().any(|event| matches!(
                event,
                Event::OrderAccepted { account: owner, remaining_qty, .. }
                    if *owner == account && *remaining_qty == expected_qty
            )));
        } else {
            assert!(events.iter().any(|event| matches!(
                event,
                Event::IntentRejected {
                    account: rejected,
                    reason: RejectionReason::InsufficientCash,
                    ..
                } if *rejected == account
            )));
        }
    }
}

#[test]
fn public_step_commits_phase_boundaries_once_and_leaves_a_saveable_quiet_point() {
    let boundaries = [
        (2, TradingPhase::PreOpen, 0),
        (3, TradingPhase::Continuous, 0),
        (7, TradingPhase::ClosingAuction, 0),
        (8, TradingPhase::CallAuction, 1),
    ];
    let mut session = small_boundary_session();

    for (tick_after, expected_phase, expected_day) in boundaries {
        while session.tick() < tick_after {
            // 双时钟契约驱动（known-6 #1 处置，同增量八十九 tests/session.rs）：
            // 开局 2030-01-01 为元旦休市，直接步进会使已入账日 K 钉休市日、
            // 恢复校验 fault2066 拒绝自产档；休市日/已收盘日先 end_civil_day，
            // 盘中为无操作（判据 completed_trading_sessions_expected==day+1）。
            while session.civil_clock().phase() == crate::session::CivilPhase::ClosedDay
                || session
                    .civil_clock()
                    .completed_trading_sessions_expected()
                    .unwrap()
                    != session.day() + 1
            {
                session.end_civil_day().unwrap();
            }
            session.step().unwrap();
        }

        assert_eq!(session.tick(), tick_after);
        assert_eq!(session.phase(), expected_phase);
        assert_eq!(session.day(), expected_day);

        let save = session.save().unwrap_or_else(|error| {
            panic!("tick {tick_after} 的 CommitTick 必须留下合法存档静止点：{error}")
        });
        let restored = GameSession::restore(&save).unwrap_or_else(|error| {
            panic!("tick {tick_after} committed phase must restore: {error}")
        });
        assert_eq!(
            serde_json::to_value(restored.save().unwrap()).unwrap(),
            serde_json::to_value(save).unwrap(),
        );
    }
}

/// 方案 B 守卫（协调者批复③）：极端相位几何下日 K 状态机不变式
/// 保持——每拍即日界（tpd=1）与无收盘竞价（closing=0）两型，逐拍
/// save/restore 往返一致（fault2064/2076 全程不触发）。
fn assert_extreme_phase_geometry(auction_ticks: u64, tpd: u64, closing: u64, ticks: u64) {
    let mut session = boundary_session_with(auction_ticks, tpd, closing);
    for _ in 0..ticks {
        // 双时钟契约驱动（同 public_step_commits：休市日/已收盘日
        // 先 end_civil_day 对齐交易日序）。
        while session.civil_clock().phase() == crate::session::CivilPhase::ClosedDay
            || session
                .civil_clock()
                .completed_trading_sessions_expected()
                .unwrap()
                != session.day() + 1
        {
            session.end_civil_day().unwrap();
        }
        session.step().unwrap();
        let save = session.save().unwrap_or_else(|error| {
            panic!(
                "tpd={tpd} closing={closing} tick {} 静点存档失败：{error}",
                session.tick()
            )
        });
        let restored = GameSession::restore(&save).unwrap_or_else(|error| {
            panic!(
                "tpd={tpd} closing={closing} tick {} 静点恢复失败：{error}",
                session.tick()
            )
        });
        assert_eq!(
            serde_json::to_value(restored.save().unwrap()).unwrap(),
            serde_json::to_value(save).unwrap(),
            "tpd={tpd} closing={closing} tick {} 往返一致",
            session.tick()
        );
    }
}

#[test]
fn extreme_phase_geometry_single_tick_day() {
    assert_extreme_phase_geometry(0, 1, 0, 4);
}

#[test]
fn extreme_phase_geometry_no_closing_auction() {
    assert_extreme_phase_geometry(0, 4, 0, 9);
}

#[test]
fn extreme_phase_geometry_closing_auction() {
    assert_extreme_phase_geometry(1, 4, 1, 9);
}

#[test]
fn public_step_discards_each_phase_candidate_when_commit_preparation_fails() {
    let cases = [(0, 10), (600, 10), (900, 10), (15_290, 10)];

    for (tick, closing_auction_ticks) in cases {
        let mut session = reachable_session_at(tick, closing_auction_ticks);
        let expected_business = session.business_state_hash().unwrap();
        let fatal = StepFatal::InvariantViolation {
            description: format!("reject prepared phase {:?}", session.phase()),
            location: "authoritative_tick_tests::post_shadow".to_owned(),
        };
        session.inject_post_shadow_failure(fatal.clone());
        assert!(matches!(
            session.step_with_commit_evidence(),
            Err(error) if error == fatal
        ));

        assert_eq!(session.tick(), tick);
        assert_eq!(session.business_state_hash().unwrap(), expected_business);
        assert_eq!(session.poison_reason(), Some(&fatal));
        assert!(
            matches!(session.save(), Err(crate::SessionError::Step(actual)) if actual == fatal)
        );
    }
}

#[test]
fn public_step_routes_pre_open_rejection_and_continuous_place_cancel_lifecycle() {
    let mut session = small_boundary_session();
    while session.tick() < 2 {
        session.step().unwrap();
    }
    assert_eq!(session.phase(), TradingPhase::PreOpen);
    let code = *session.state.markets.keys().next().unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 100,
            },
        )
        .unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code,
                id: OrderId(77),
            },
        )
        .unwrap();
    let rejected = session.step().unwrap();
    assert!(rejected.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            account: AccountId(0),
            code: rejected_code,
            reason: RejectionReason::AuctionOrderEntryClosed,
            ..
        } if rejected_code == &code
    )));
    assert!(rejected.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            account: AccountId(0),
            code: rejected_code,
            reason: RejectionReason::AuctionOrderNotCancelable,
            ..
        } if rejected_code == &code
    )));
    assert!(
        session.last_retail_order_events().is_empty(),
        "Player 拒单不属于 Retail 生命周期诊断"
    );
    assert_eq!(session.phase(), TradingPhase::Continuous);

    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 100,
            },
        )
        .unwrap();
    let accepted = session.step().unwrap();
    let order_id = accepted
        .iter()
        .find_map(|event| match event {
            Event::OrderAccepted {
                account: AccountId(0),
                code: accepted_code,
                id,
                remaining_qty: 100,
                ..
            } if accepted_code == &code => Some(*id),
            _ => None,
        })
        .expect("continuous public step must publish the accepted resting order");
    if crate::runtime::step_runtime_enabled() {
        assert_eq!(session.state.desk_book_mirror[&code].orders.len(), 1);
    } else {
        assert_eq!(session.state.markets[&code].resting_order_count(), 1);
    }

    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code,
                id: OrderId(order_id.0),
            },
        )
        .unwrap();
    let canceled = session.step().unwrap();
    assert!(canceled.iter().any(|event| matches!(
        event,
        Event::OrderCanceled {
            account: AccountId(0),
            code: canceled_code,
            id,
            remaining_qty: 100,
            ..
        } if canceled_code == &code && *id == order_id
    )));
    if crate::runtime::step_runtime_enabled() {
        assert_eq!(session.state.desk_book_mirror[&code].orders.len(), 0);
    } else {
        assert_eq!(session.state.markets[&code].resting_order_count(), 0);
    }
}

#[test]
fn unified_market_auction_keeps_orders_in_the_production_book_without_matching() {
    let mut session = small_boundary_session();
    let code = *session.state.markets.keys().next().unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 200,
            },
        )
        .unwrap();
    let (events, evidence) = session.step_with_commit_evidence().unwrap();
    assert!(!events
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    let market = &session.state.markets[&code];
    assert_eq!(
        market.matching_mode(),
        crate::orderbook::MatchingMode::Auction
    );
    assert_eq!(
        market.resting_order_count(),
        1,
        "生产竞价委托必须直接进入持久 OrderBook"
    );
    let order = market.resting_orders()[0].clone();
    assert_eq!(order.qty, 200);
    assert_eq!(evidence.auction_finalizers().len(), 1);
    let save = session.save().unwrap();
    let mut restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        restored.state.markets[&code].matching_mode(),
        crate::orderbook::MatchingMode::Auction
    );
    assert_eq!(
        restored.state.markets[&code].resting_orders(),
        vec![order.clone()]
    );
    let (_, clearing) = restored.step_with_commit_evidence().unwrap();
    assert_eq!(
        clearing.auction_finalizers()[0].auction_completion_passes(),
        1
    );
    assert_eq!(
        restored.state.markets[&code].matching_mode(),
        crate::orderbook::MatchingMode::Continuous
    );
    assert_eq!(restored.state.markets[&code].resting_orders(), vec![order]);
}

#[test]
fn unified_market_post_clearing_failure_preserves_book_mode_cash_and_shares() {
    // D5 pin+登记（candidate 证据面旧管线专有）：本用例的注入失败回滚
    // 断言经 step_with_commit_evidence（candidate 投影契约/Escrow 验证
    // ——恒走旧管线为 fallback，见 step_via_runtime doc）；runtime 的
    // 失败回滚=组端 Abort 可逆日志。等价锚：翻转批 batch4 civil 失败
    // 回滚全量对账。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(3);
    setup.ticks_per_day = 8;
    setup.closing_auction_ticks = 1;
    setup.stocks[0].float_shares = 1_000;
    let mut session = GameSession::new(setup, 909).unwrap();
    let code = StockId(0);
    session
        .fixture_account_mut(&AccountId(1))
        .unwrap()
        .fixture_insert_position(code, crate::Position::from_restored_parts(1_000, 0, 0, 0));
    crate::session::npc_working_quote_tests::force_attention_candidate(
        &mut session,
        AccountId(1),
        100,
    );
    let mut seeded = Vec::new();
    for (owner, side, qty) in [
        (AccountId(0), Side::Buy, 200),
        (AccountId(1), Side::Sell, 100),
    ] {
        session.seed_auction_order_for_test(
            owner,
            Intent::PlaceLimit {
                code,
                side,
                price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
                qty,
            },
            &mut seeded,
        );
    }
    let first = session.step().unwrap();
    assert!(!first
        .iter()
        .any(|event| matches!(event, Event::Trade { .. })));
    let before_hash = session.business_state_hash().unwrap();
    let before_orders = session.state.markets[&code].resting_orders();
    let before_snapshot = session.snapshot_inner(false, true);
    let failure = StepFatal::InvariantViolation {
        description: "清算和结算完成后拒绝 CommitTick".to_owned(),
        location: "unified_market_post_clearing_failure".to_owned(),
    };
    session.inject_post_shadow_failure(failure.clone());
    assert_eq!(session.step_with_commit_evidence().unwrap_err(), failure);
    assert_eq!(session.business_state_hash().unwrap(), before_hash);
    assert_eq!(session.tick(), 1);
    assert_eq!(
        session.state.markets[&code].matching_mode(),
        crate::orderbook::MatchingMode::Auction
    );
    assert_eq!(session.state.markets[&code].resting_orders(), before_orders);
    let after = session.snapshot_inner(false, true);
    for account in [AccountId(0), AccountId(1)] {
        assert_eq!(
            after.accounts[&account].cash,
            before_snapshot.accounts[&account].cash
        );
        assert_eq!(
            serde_json::to_value(&after.accounts[&account].positions).unwrap(),
            serde_json::to_value(&before_snapshot.accounts[&account].positions).unwrap()
        );
        assert_eq!(
            after.accounts[&account].reserved_cash,
            before_snapshot.accounts[&account].reserved_cash
        );
        assert_eq!(
            after.accounts[&account].reserved_sell_qty,
            before_snapshot.accounts[&account].reserved_sell_qty
        );
    }
}

#[test]
fn unified_market_closing_auction_uses_the_same_resting_order_lifecycle() {
    // D5 pin+登记（candidate 证据面旧管线专有）：auction_finalizers 证据
    // （completion/day_end passes 计数）是 step_with_commit_evidence 的
    // candidate 投影契约（恒走旧管线）；runtime 的竞价编排权威=desk
    // 相位面。等价锚：desk 竞价语义（desk_semantics_tests）+翻转批对拍。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = small_boundary_session();
    while session.tick() < 3 {
        session.step().unwrap();
    }
    let code = *session.state.markets.keys().next().unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 100,
            },
        )
        .unwrap();
    session.step().unwrap();
    let before = session.state.markets[&code].resting_orders();
    while session.tick() < 7 {
        session.step().unwrap();
    }
    assert_eq!(session.phase(), TradingPhase::ClosingAuction);
    assert_eq!(
        session.state.markets[&code].matching_mode(),
        crate::orderbook::MatchingMode::Auction,
        "切到收盘竞价必须切换已有订单簿，不建立第二份活动委托"
    );
    assert_eq!(session.state.markets[&code].resting_orders(), before);
    let (events, evidence) = session.step_with_commit_evidence().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::AuctionCompleted { .. }))
            .count(),
        1
    );
    assert_eq!(
        evidence.auction_finalizers()[0].auction_completion_passes(),
        1
    );
    assert_eq!(evidence.auction_finalizers()[0].day_end_passes(), 1);
    assert_eq!(session.state.markets[&code].resting_order_count(), 0);
    assert_eq!(
        session.state.markets[&code].matching_mode(),
        crate::orderbook::MatchingMode::Auction
    );
    assert_eq!(session.day(), 1);
    session.hydrate_or_validate_envelope_ledger().unwrap();
}

#[test]
fn public_step_routes_real_retail_rejections_to_retail_diagnostics() {
    let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
    setup.auction_ticks = 3;
    setup.ticks_per_day = 8;
    setup.closing_auction_ticks = 1;
    setup.strategy_params.retail.arrival_rate = 0.0;
    let mut session = GameSession::new(setup, 42).unwrap();
    session.state.tick = 2;
    session.fixture_sync_market_modes_for_test();
    assert!(session.runtime_driver_for_test().is_none());
    let owner = AccountId(1);
    let code = StockId(0);
    assert_eq!(
        session.account(owner).unwrap().kind(),
        crate::AccountKind::Retail
    );

    assert_eq!(session.phase(), TradingPhase::PreOpen);
    let intents = [
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(900)),
            qty: 100,
        },
        Intent::Cancel {
            code,
            id: OrderId(77),
        },
    ]
    .into_iter()
    .map(|intent| {
        session
            .state
            .ingress_receipt_cursors
            .receive(owner, intent)
            .unwrap()
    })
    .collect();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            session.tick(),
            vec![owner],
            intents,
            Vec::new(),
        ),
    );

    let events = session.step().unwrap();
    for reason in [
        RejectionReason::AuctionOrderEntryClosed,
        RejectionReason::AuctionOrderNotCancelable,
    ] {
        assert!(events.iter().any(|event| matches!(
            event,
            Event::IntentRejected { account, code: event_code, reason: event_reason, .. }
                if *account == owner && *event_code == code && *event_reason == reason
        )));
        assert!(session.last_retail_order_events().contains(
            &RetailOrderDiagnosticEvent::Rejected {
                account: owner,
                code,
                reason
            }
        ));
    }
}

#[test]
fn public_step_reports_zero_quantity_in_event_and_retail_diagnostic() {
    let mut session = empty_session_at(900, 10);
    let code = *session.state.markets.keys().next().unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 0,
            },
        )
        .unwrap();

    let events = session.step().unwrap();

    assert!(events.iter().any(|event| matches!(
        event,
        Event::IntentRejected {
            account: AccountId(0),
            code: rejected_code,
            reason: RejectionReason::InvalidQuantity,
            ..
        } if rejected_code == &code
    )));
    assert!(
        session.last_retail_order_events().is_empty(),
        "Player 的零股拒单不应伪造 Retail 诊断"
    );
    assert_eq!(session.state.markets[&code].resting_order_count(), 0);
}

#[test]
fn public_step_reports_real_retail_zero_quantity_diagnostic() {
    let mut setup = crate::session::npc_working_quote_tests::retail_quote_setup();
    setup.strategy_params.retail.arrival_rate = 0.0;
    let mut session = GameSession::new(setup, 42).unwrap();
    let owner = AccountId(1);
    let code = StockId(0);
    assert_eq!(
        session.account(owner).unwrap().kind(),
        crate::AccountKind::Retail
    );
    let intent = session
        .state
        .ingress_receipt_cursors
        .receive(
            owner,
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(900)),
                qty: 0,
            },
        )
        .unwrap();
    crate::session::pipeline::staged_decision::stage(
        crate::session::pipeline::NpcDecisionHandover::new(
            session.tick(),
            vec![owner],
            vec![intent],
            Vec::new(),
        ),
    );

    let events = session.step().unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        Event::IntentRejected { account, code: event_code, reason: RejectionReason::InvalidQuantity, .. }
            if *account == owner && *event_code == code
    )));
    assert!(session
        .last_retail_order_events()
        .contains(&RetailOrderDiagnosticEvent::Rejected {
            account: owner,
            code,
            reason: RejectionReason::InvalidQuantity,
        }));
}
