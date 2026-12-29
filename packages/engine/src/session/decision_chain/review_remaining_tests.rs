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
