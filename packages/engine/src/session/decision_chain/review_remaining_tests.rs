// 固定每股价格和账户权益，使 1 bp 对应 100 股。改变的是已交割持仓与计划真实进度。
fn review_after_fills(
    session: &GameSession,
    plans: &PlanBook,
    held: u64,
    score: i32,
) -> Vec<PlanLifecycleAction> {
    let market = session.build_market_view();
    let owner = AccountId(1);
    let code = StockId(0);
    let mut review = PlanLifecycleReview::capture(session, owner, &market, plans).unwrap();
    review.equity = market.stocks[&code]
        .last_price
        .mul_shares(1_000_000)
        .unwrap();
    review.chain_params.position_step_bp = 10_000;
    review.held_by_code.insert(code, held);
    let plan = plans.active_investor_plan(owner, &code).unwrap();
    review
        .stock_days
        .insert(code, Some(plan.last_event_trading_day()));
    review.collect(
        &SessionReviewHost {
            session,
            account: owner,
        },
        &reversal_assessment(score),
    )
}

fn review_book(side: Side) -> (PlanBook, PlanId) {
    let mut book = PlanBook::default();
    let id = book
        .create(PlanOpen {
            account: AccountId(1),
            code: StockId(0),
            direction: side,
            target: PlanTarget::ShareCount(300_000),
            opinion: PlanOpinion {
                signal_score_bp: if side == Side::Buy { 3000 } else { -3000 },
                source: OpinionSource::Blended,
            },
            confidence_bp: 8000,
            urgency: Urgency::Normal,
            horizon_trading_days: 5,
            created_trading_day: 0,
        })
        .unwrap();
    (book, id)
}

fn review_fill(book: &mut PlanBook, id: PlanId, order: u64, qty: u64) {
    let order_id = OrderId(order);
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id,
            trading_day: 0,
        },
    )
    .unwrap();
    book.apply(
        id,
        PlanEvent::ChildOrderFilled {
            order_id,
            qty,
            child_complete: true,
            trading_day: 0,
        },
    )
    .unwrap();
}

fn check_repeated_reviews(side: Side) {
    let session = seeded_buy_plan_with_child();
    let (mut book, id) = review_book(side);
    let buy = side == Side::Buy;
    let mut filled = 0;
    for (order, qty, score, expected) in [
        (1, 24_900, 1000, 100_000),
        (2, 15_100, 200, 20_000),
        (3, 100, 4000, 400_000),
    ] {
        review_fill(&mut book, id, order, qty);
        filled += qty;
        let held = if buy {
            400_000 + filled
        } else {
            600_000 - filled
        };
        let mut actions =
            review_after_fills(&session, &book, held, if buy { score } else { -score });
        assert_eq!(actions.len(), 1);
        let Some(PlanLifecycleAction::Revise { revision, .. }) = actions.pop() else {
            panic!("仍有同向需求，不应撤销或终止")
        };
        assert_eq!(revision.target, PlanTarget::ShareCount(filled + expected));
        assert_eq!(revision.below_filled_rationale, None);
        book.apply(id, PlanEvent::Revised { revision }).unwrap();
        let plan = book.plan(id).unwrap();
        assert_eq!(plan.filled_qty(), filled);
        assert_eq!(plan.remaining_share_qty(), Some(expected));
        assert_eq!(plan.status(), PlanStatus::Active);
        let bytes = serde_json::to_vec(&book).unwrap();
        let restored: PlanBook = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(book, restored);
        book = restored;
    }
}

#[test]
fn review_remaining_buy_repeated_fills_shrink_expand_and_restore() {
    check_repeated_reviews(Side::Buy);
}
#[test]
fn review_remaining_sell_repeated_fills_shrink_expand_and_restore() {
    check_repeated_reviews(Side::Sell);
}

#[test]
fn review_remaining_odd_sell_and_reverse_restart_do_not_mix_legs() {
    let session = seeded_buy_plan_with_child();
    let (mut book, id) = review_book(Side::Sell);
    review_fill(&mut book, id, 1, 24_900);
    let mut actions = review_after_fills(&session, &book, 375_173, -1000);
    let Some(PlanLifecycleAction::Revise { revision, .. }) = actions.pop() else {
        panic!("应保留卖出零股差额")
    };
    assert_eq!(revision.target, PlanTarget::ShareCount(124_973));
    book.apply(id, PlanEvent::Revised { revision }).unwrap();
    assert_eq!(book.plan(id).unwrap().remaining_share_qty(), Some(100_073));
    let mut actions = review_after_fills(&session, &book, 375_173, 3000);
    let Some(PlanLifecycleAction::Restructure {
        revision,
        terminating: false,
        ..
    }) = actions.pop()
    else {
        panic!("应反向重启")
    };
    assert_eq!(revision.target, PlanTarget::ShareCount(299_900));
    book.apply(id, PlanEvent::Revised { revision }).unwrap();
    let plan = book.plan(id).unwrap();
    assert_eq!(plan.filled_qty(), 0);
    assert_eq!(plan.remaining_share_qty(), Some(299_900));
    assert_eq!(plan.direction(), Side::Buy);
}

#[test]
fn review_remaining_live_child_cancels_only_the_excess_exposure() {
    let session = seeded_buy_plan_with_child();
    for remaining in [19_900, 20_000, 20_100] {
        let (mut book, id) = review_book(Side::Buy);
        let qty = 24_900 + remaining;
        book.install_execution(id, qty, Money::from_cents(285), 60)
            .unwrap();
        assert!(book
            .record_child_submitted(id.owner, &StockId(0), Side::Buy, OrderId(11), qty, 0)
            .unwrap());
        assert!(book
            .record_child_fill(id.owner, &StockId(0), Side::Buy, OrderId(11), 24_900, 0)
            .unwrap());
        let mut actions = review_after_fills(&session, &book, 424_900, 200);
        let revision = match actions.pop().unwrap() {
            PlanLifecycleAction::Revise { revision, .. } if remaining <= 20_000 => revision,
            PlanLifecycleAction::Restructure {
                child_order_id: Some(OrderId(11)),
                terminating: false,
                revision,
                ..
            } if remaining > 20_000 => revision,
            _ => panic!("只应撤销超出剩余需求的在途子单，当前在途 {remaining}"),
        };
        assert_eq!(revision.target, PlanTarget::ShareCount(44_900));
        assert_eq!(
            book.plan(id).unwrap().active_child_remaining_qty(),
            Some(remaining)
        );
    }
}

#[test]
fn review_remaining_pause_restore_and_rejected_batch_preserve_the_leg() {
    let session = seeded_buy_plan_with_child();
    let (mut book, id) = review_book(Side::Buy);
    review_fill(&mut book, id, 1, 24_900);
    book.apply(
        id,
        PlanEvent::Paused {
            reason: crate::plans::PauseReason::IntradayDropAcceleration,
            trading_day: 0,
        },
    )
    .unwrap();
    book.apply(id, PlanEvent::TradingDayEnded { trading_day: 0 })
        .unwrap();
    let saved = serde_json::to_vec(&book).unwrap();
    let mut restored: PlanBook = serde_json::from_slice(&saved).unwrap();
    for state in [&mut book, &mut restored] {
        state
            .apply(
                id,
                PlanEvent::Resumed {
                    reason: ResumeReason::TriggerCleared,
                    trading_day: 1,
                },
            )
            .unwrap();
        let Some(PlanLifecycleAction::Revise { revision, .. }) =
            review_after_fills(&session, state, 424_900, 200).pop()
        else {
            panic!("恢复后仍有正向需求")
        };
        let event = PlanEvent::Revised { revision };
        let snapshot = state.clone();
        assert!(state
            .apply_active_events_atomically(&[(id, event.clone()), (id, event.clone())])
            .is_err());
        assert_eq!(*state, snapshot);
        state.apply(id, event).unwrap();
        let plan = state.plan(id).unwrap();
        assert_eq!(plan.filled_qty(), 24_900);
        assert_eq!(plan.remaining_share_qty(), Some(20_000));
        assert!(matches!(
            review_after_fills(&session, state, 424_900, 200).as_slice(),
            [PlanLifecycleAction::Observe { .. }]
        ));
    }
    assert_eq!(
        serde_json::to_vec(&book).unwrap(),
        serde_json::to_vec(&restored).unwrap()
    );
}

#[test]
#[should_panic(expected = "累计目标超出存档可表示范围")]
fn review_remaining_rejects_an_unserializable_cumulative_target() {
    let session = seeded_buy_plan_with_child();
    let (mut book, id) = review_book(Side::Buy);
    let max = crate::orderbook::js_safe_u64::MAX;
    let p = book.plan(id).unwrap();
    let revision = PlanRevision {
        reason: RevisionReason::SignalShift,
        trading_day: 0,
        direction: Side::Buy,
        target: PlanTarget::ShareCount(max),
        opinion: p.opinion(),
        confidence_bp: p.confidence_bp(),
        urgency: p.urgency(),
        below_filled_rationale: None,
    };
    book.apply(id, PlanEvent::Revised { revision }).unwrap();
    review_fill(&mut book, id, 1, max - 100);
    let _ = review_after_fills(&session, &book, 400_000, 200);
}

// 使用真实机构的个人条目，只把估值改为不可用，保留其余分析权重。
fn stale_sale_review(
    session: &GameSession,
    book: &PlanBook,
    score: Option<i32>,
) -> Vec<PlanLifecycleAction> {
    let market = session.build_market_view();
    let owner = AccountId(1);
    let code = StockId(0);
    let mut review = PlanLifecycleReview::capture(session, owner, &market, book).unwrap();
    review.stock_days.insert(code, Some(0));
    review.held_by_code.insert(code, 400_000);
    assert!(review.belief.analysis().weights().fundamental_bp() > 0);
    assert!(review.belief.entry(&code).is_some());
    let mut data = serde_json::to_value(review.belief).unwrap();
    data["entries"]["0"]["valuation"] =
        serde_json::to_value(crate::strategy::ValuationOutcome::Unavailable {
            reason: crate::strategy::ValuationUnavailable::NonPositiveNetIncome,
        })
        .unwrap();
    let belief = serde_json::from_value(data).unwrap();
    review.belief = &belief;
    assert!(matches!(
        review.belief.entry(&code).unwrap().valuation,
        ValuationOutcome::Unavailable { .. }
    ));
    let assessments = match score {
        Some(value) => reversal_assessment(value),
        None => BTreeMap::from([(
            code,
            CandidateAssessment::InsufficientInformation { excluded: vec![] },
        )]),
    };
    review.collect(
        &SessionReviewHost {
            session,
            account: owner,
        },
        &assessments,
    )
}

#[test]
fn stale_sale_review_reconsiders_without_valuation() {
    let session = seeded_buy_plan_with_child();
    let (mut book, id) = review_book(Side::Sell);
    let child = OrderId(42);
    for pending in [None, Some(child)] {
        if let Some(order_id) = pending {
            book.apply(
                id,
                PlanEvent::ChildOrderAccepted {
                    order_id,
                    trading_day: 0,
                },
            )
            .unwrap();
        }
        for score in [3000, 1, 0] {
            let actions = stale_sale_review(&session, &book, Some(score));
            assert!(
                matches!(actions.as_slice(), [PlanLifecycleAction::Terminate {
                plan_id, child_order_id, reason: TerminationReason::Cancelled, ..
            }] if *plan_id == id && *child_order_id == pending),
                "旧卖计划应撤停且不反向开仓 {score}"
            );
        }
    }
}

#[test]
fn stale_sale_review_negative_or_unknown_does_not_infer_withdrawal() {
    let session = seeded_buy_plan_with_child();
    let (book, id) = review_book(Side::Sell);
    for score in [Some(-3000), Some(-1), None] {
        let actions = stale_sale_review(&session, &book, score);
        assert!(
            matches!(actions.as_slice(), [PlanLifecycleAction::Observe {plan_id,..}] if *plan_id == id)
        );
    }
    for score in [-3000, 3000] {
        assert!(stale_sale_review(&session, &PlanBook::default(), Some(score)).is_empty());
    }
}

#[test]
fn stale_sale_review_preserves_personal_drawdown_reduction() {
    let mut session = seeded_buy_plan_with_child();
    let account = AccountId(1);
    let equity = session.account_equity(account).unwrap();
    session
        .state
        .belief_participants
        .get_mut(&account)
        .unwrap()
        .belief_mut()
        .experience_mut()
        .observe_equity(Money::from_cents(equity.cents() * 5 / 4))
        .unwrap();
    let (book, id) = review_book(Side::Sell);
    let (urgency, _) = session.plan_execution_urgency(book.plan(id).unwrap(), None, None);
    assert_eq!(
        urgency.reason,
        crate::plans::UrgencyReason::RiskReductionDrawdown
    );
    let actions = stale_sale_review(&session, &book, Some(3000));
    assert!(
        matches!(actions.as_slice(), [PlanLifecycleAction::Observe { plan_id, .. }] if *plan_id == id),
        "非负分不能覆盖本人风险减仓"
    );
}

#[test]
fn stale_sale_review_cannot_release_a_child_in_closing_auction() {
    let mut session = seeded_buy_plan_with_child();
    for _ in 0..session.state.setup.ticks_per_day {
        if session.phase() == TradingPhase::ClosingAuction {
            break;
        }
        session.step().unwrap();
    }
    assert_eq!(session.phase(), TradingPhase::ClosingAuction);
    let (mut book, id) = review_book(Side::Sell);
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(42),
            trading_day: 0,
        },
    )
    .unwrap();
    assert!(stale_sale_review(&session, &book, Some(3000)).is_empty());
}

// 只替换认知风格，保留原账户的执行策略，复核与组线程均应以本人分析为准。
fn intraday_sale_session() -> GameSession {
    let mut session = probe_session();
    let owner = AccountId(1);
    let profile = crate::strategy::StrategyProfile::Institution(
        crate::strategy::InstitutionStyle::ActiveTrader,
    );
    let mut rng = SplitMix64::new(17);
    let analysis = crate::strategy::derive_analysis_profile(&profile, owner, &mut rng).unwrap();
    assert_eq!(analysis.weights().fundamental_bp(), 0);
    let belief = BeliefBook::new(owner, profile, analysis, &mut rng);
    assert!(belief.entry(&StockId(0)).is_none());
    *session
        .state
        .belief_participants
        .get_mut(&owner)
        .unwrap()
        .belief_mut() = belief;
    session
}

#[test]
fn intraday_sale_positive_review_cancels_unless_reversing() {
    let session = intraday_sale_session();
    let (mut book, id) = review_book(Side::Sell);
    let threshold = book.policy().reverse_revision_threshold_bp;
    let child = OrderId(42);
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: child,
            trading_day: 0,
        },
    )
    .unwrap();
    // 400001 股时 +1 bp 只差 99 股，满仓时即使强信号也无增持空间。
    for (held, score) in [
        (400_001, 1),
        (400_000, threshold - 1),
        (1_000_000, threshold),
    ] {
        let actions = review_after_fills(&session, &book, held, score);
        assert!(
            matches!(actions.as_slice(), [PlanLifecycleAction::Terminate {
            plan_id, child_order_id: Some(order), reason: TerminationReason::Cancelled, ..
        }] if *plan_id == id && *order == child),
            "持有 {held} 股，评分 {score} 时仅撤旧卖单"
        );
    }
    assert!(matches!(
        review_after_fills(&session, &book, 400_000, threshold).as_slice(),
        [PlanLifecycleAction::Restructure { revision, child_order_id: Some(order), terminating: false, .. }]
            if revision.direction == Side::Buy && *order == child
    ));
}

#[test]
fn intraday_sale_requires_positive_known_signal_and_cancellable_child() {
    let mut session = intraday_sale_session();
    let (mut book, id) = review_book(Side::Sell);
    assert!(matches!(
        review_after_fills(&session, &book, 400_000, 0).as_slice(),
        [PlanLifecycleAction::Observe { .. }]
    ));
    assert!(matches!(
        review_after_fills(&session, &book, 400_000, -1).as_slice(),
        [PlanLifecycleAction::Revise { revision, .. }] if revision.direction == Side::Sell
    ));
    let unknown = BTreeMap::from([(
        StockId(0),
        CandidateAssessment::InsufficientInformation { excluded: vec![] },
    )]);
    assert!(matches!(
        session
            .collect_plan_lifecycle_actions(
                AccountId(1),
                &unknown,
                &session.build_market_view(),
                &book
            )
            .as_slice(),
        [PlanLifecycleAction::Observe { .. }]
    ));
    assert!(matches!(
        review_after_fills(&session, &book, 400_000, 1).as_slice(),
        [PlanLifecycleAction::Terminate {
            child_order_id: None,
            reason: TerminationReason::Cancelled,
            ..
        }]
    ));
    book.apply(
        id,
        PlanEvent::ChildOrderAccepted {
            order_id: OrderId(42),
            trading_day: 0,
        },
    )
    .unwrap();
    session.state.tick = session.state.setup.ticks_per_day - 1;
    session.fixture_sync_market_modes_for_test();
    assert_eq!(session.phase(), TradingPhase::ClosingAuction);
    assert!(review_after_fills(&session, &book, 400_000, 1).is_empty());
}

#[test]
fn intraday_sale_preserves_drawdown_reduction_and_other_styles() {
    let (book, id) = review_book(Side::Sell);
    let other = seeded_buy_plan_with_child();
    assert!(matches!(
        review_after_fills(&other, &book, 400_000, 1).as_slice(),
        [PlanLifecycleAction::Observe { .. }]
    ));
    let mut session = intraday_sale_session();
    let owner = AccountId(1);
    let equity = session.account_equity(owner).unwrap();
    session
        .state
        .belief_participants
        .get_mut(&owner)
        .unwrap()
        .belief_mut()
        .experience_mut()
        .observe_equity(Money::from_cents(equity.cents() * 2))
        .unwrap();
    let (urgency, _) = session.plan_execution_urgency(book.plan(id).unwrap(), None, None);
    assert_eq!(
        urgency.reason,
        crate::plans::UrgencyReason::RiskReductionDrawdown
    );
    assert!(matches!(
        review_after_fills(&session, &book, 400_000, 1).as_slice(),
        [PlanLifecycleAction::Observe { .. }]
    ));
}
