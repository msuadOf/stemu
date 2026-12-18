use super::continuous_matching::*;
use super::*;
use crate::{
    AccountId, GameConfig, Intent, LimitPrice, Market, Money, Order, OrderId, RejectionReason,
    SecurityCategory, Side, StockId, Trade, TradingPhase,
};

#[test]
fn unified_stock_worker_accepts_and_reserves_crossed_auction_quotes_without_fill() {
    let code = StockId(0);
    let mut game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    game.fixture_account_mut(&AccountId(0))
        .unwrap()
        .grant_position(code, 100, Money::from_cents(1000))
        .unwrap();
    let (operations, config) = validated_operations_in_session(
        &game,
        &code,
        vec![
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1050)),
                qty: 100,
            },
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(950)),
                qty: 100,
            },
        ],
    );
    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::CallAuction, 0, 1),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .expect("集合竞价受理须沿共同资源预留与股票执行路径");
    assert_eq!(output.created_envelopes.len(), 2);
    assert!(output.trades.is_empty());
    assert!(output
        .receipts
        .iter()
        .all(|receipt| receipt.kind != ReceiptKind::Fill));
    assert!(output.terminal_keys.is_empty());
    assert_eq!(output.market.resting_order_count(), 2);
    assert_eq!(output.market.last_price(), Money::from_cents(1000));
    assert!(output
        .place_facts
        .iter()
        .all(|fact| matches!(fact, ContinuousPlaceFact::Resting { .. })));
    validate_worker_receipts(&[], &output);
}

#[test]
fn highest_buy_resolves_at_receipt_time_and_releases_only_the_excess_reservation() {
    // 数值身份后无字符串可断言：本文件纯 fixture 单股按目录 rank 恒取 StockId(0)。
    let code = StockId(0);
    let market = empty_market(&code);
    let resolved = market.limit_order_price_bound(Side::Buy, true).unwrap();
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: LimitPrice::Highest,
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();
    let budget = draft.required().cash;
    let expected_live =
        crate::session::buy_order_reservation(&config, resolved, 100, Money::ZERO).unwrap();
    assert!(expected_live < budget);

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert_eq!(output.receipts.len(), 1);
    let receipt = &output.receipts[0];
    assert_eq!(
        receipt.kind,
        ReceiptKind::PriceResolved {
            requested: LimitPrice::Highest,
            before: draft.limit(),
            after: resolved
        }
    );
    assert_eq!(receipt.local_key.transition_ordinal(), 0);
    assert_eq!(receipt.delta.spent, ResVec::ZERO);
    assert_eq!(
        receipt.delta.released.cash,
        budget.sub(expected_live).unwrap()
    );
    assert_eq!(receipt.delta.live_after.cash, expected_live);
    assert!(output.terminal_keys.is_empty());
    let order = &output.market.resting_orders()[0];
    assert_eq!(order.price, resolved);
    assert_eq!(output.place_facts.len(), 1);
    assert_eq!(output.created_envelopes[0].audit().limit, draft.limit());
    validate_worker_receipts(&[], &output);
}

#[test]
fn tick_start_owner_cancel_releases_the_full_envelope_and_returns_a_terminal_fact() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));
    let ledger_envelope = fixture.snapshot.envelope.clone();
    let key = ledger_envelope.key().clone();

    let output = cancel_continuous_order(fixture.input(42, AccountId(1), OrderId(7)))
        .expect("a tick-start order owned by the caller must be cancellable");

    assert!(output.market.resting_orders().is_empty());
    assert_eq!(
        output.fact,
        ContinuousCancelFact::Canceled {
            sealed_index: 42,
            account: AccountId(1),
            code: fixture.code,
            order_id: OrderId(7),
            side: Side::Buy,
            remaining_qty: 100,
        }
    );
    assert_eq!(output.terminal_key.as_ref(), Some(&key));
    let receipt = output
        .receipt
        .expect("successful cancellation emits a release");
    assert_eq!(receipt.kind, ReceiptKind::Release);
    assert_eq!(receipt.envelope, key);
    assert_eq!(receipt.qty_before, 100);
    assert_eq!(receipt.qty_after, 100);
    assert_eq!(receipt.value_before, Money::ZERO);
    assert_eq!(receipt.value_after, Money::ZERO);
    assert_eq!(receipt.delta.spent, ResVec::ZERO);
    assert_eq!(
        receipt.delta.released,
        ResVec::new(Money::from_cents(99_500), 0)
    );
    assert_eq!(receipt.delta.live_after, ResVec::ZERO);
    assert_eq!(receipt.nominal, FeeComponents::ZERO);
    assert_eq!(receipt.charged, FeeComponents::ZERO);
    assert_eq!(receipt.charged_before, FeeComponents::ZERO);
    assert_eq!(receipt.charged_after, FeeComponents::ZERO);
    assert_eq!(receipt.deliver_qty, 0);
    assert_eq!(receipt.deliver_cash, Money::ZERO);
    assert_eq!(
        receipt.local_key,
        ReceiptLocalKey::new(
            JournalRank::SealedBatch,
            ReceiptSource::SealedIntent(42),
            ReceiptTransition {
                envelope: receipt.envelope.clone(),
                ordinal: 0,
            },
        )
        .unwrap()
    );

    let mut ledger = EnvelopeLedger::new(9, [ledger_envelope]).unwrap();
    let mut receipts = [receipt];
    ledger.apply(&mut receipts).unwrap();
    ledger.remove_terminal(&[key]).unwrap();
    assert_eq!(ledger.next_receipt_index(), 10);
    assert_eq!(ledger.terminal_count(), 1);
}

#[test]
fn wrong_owner_cancel_is_a_typed_rejection_and_leaves_the_market_unchanged() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));
    let key = fixture.snapshot.envelope.key().clone();

    let output = cancel_continuous_order(fixture.input(8, AccountId(2), OrderId(7)))
        .expect("wrong ownership is a business rejection, not a fatal error");

    assert_unchanged_resting_order(&output.market, OrderId(7), AccountId(1), 100);
    assert!(output.receipt.is_none());
    assert_eq!(output.terminal_key, None);
    assert_eq!(
        output.fact,
        ContinuousCancelFact::Rejected {
            sealed_index: 8,
            account: AccountId(2),
            code: fixture.code,
            order_id: OrderId(7),
            reason: ContinuousCancelRejection::NotOrderOwner,
        }
    );

    let ledger = EnvelopeLedger::new(3, [fixture.snapshot.envelope]).unwrap();
    assert_eq!(
        ledger.get(&key).unwrap().live(),
        ResVec::new(Money::from_cents(99_500), 0)
    );
    assert_eq!(ledger.next_receipt_index(), 3);
}

#[test]
fn missing_order_cancel_is_a_typed_rejection_and_leaves_the_market_unchanged() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));

    let output = cancel_continuous_order(fixture.input(9, AccountId(1), OrderId(999)))
        .expect("a missing order is a business rejection, not a fatal error");

    assert_unchanged_resting_order(&output.market, OrderId(7), AccountId(1), 100);
    assert!(output.receipt.is_none());
    assert_eq!(output.terminal_key, None);
    assert_eq!(
        output.fact,
        ContinuousCancelFact::Rejected {
            sealed_index: 9,
            account: AccountId(1),
            code: fixture.code,
            order_id: OrderId(999),
            reason: ContinuousCancelRejection::OrderNotFound,
        }
    );
}

#[test]
fn fully_filled_cancel_has_a_distinct_business_failure_for_its_owner() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));
    let mut market = fixture.market.clone();
    market
        .place(Order {
            id: OrderId(8),
            side: Side::Sell,
            price: Money::from_cents(1_000),
            qty: 100,
            original_qty: 100,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: AccountId(2),
            seq: 0,
        })
        .unwrap();
    assert!(market.resting_orders().is_empty());
    for (account, expected) in [
        (AccountId(1), ContinuousCancelRejection::OrderAlreadyFilled),
        (AccountId(3), ContinuousCancelRejection::NotOrderOwner),
    ] {
        let output = cancel_continuous_order(ContinuousCancelInput {
            market: market.clone(),
            envelopes: Vec::new(),
            operation: ContinuousCancelOperation {
                sealed_index: 9,
                account,
                code: fixture.code,
                order_id: OrderId(7),
            },
        })
        .unwrap();
        assert!(output.receipt.is_none());
        assert_eq!(
            output.fact,
            ContinuousCancelFact::Rejected {
                sealed_index: 9,
                account,
                code: fixture.code,
                order_id: OrderId(7),
                reason: expected,
            }
        );
    }
}

#[test]
fn same_tick_account_validation_envelope_can_be_canceled_and_released() {
    let fixture = CancelFixture::created_at_validation(8, 100, Money::from_cents(99_500));
    let key = fixture.snapshot.envelope.key().clone();

    let output = cancel_continuous_order(fixture.input(10, AccountId(1), OrderId(8)))
        .expect("the stock book accepts a live same-tick cancellation");

    assert_eq!(output.market.resting_order_count(), 0);
    assert_eq!(output.terminal_key, Some(key.clone()));
    assert_eq!(
        output.fact,
        ContinuousCancelFact::Canceled {
            sealed_index: 10,
            account: AccountId(1),
            code: fixture.code,
            order_id: OrderId(8),
            side: Side::Buy,
            remaining_qty: 100,
        }
    );

    let mut ledger = EnvelopeLedger::new(4, [fixture.snapshot.envelope]).unwrap();
    let mut receipt = output.receipt.into_iter().collect::<Vec<_>>();
    ledger.apply(&mut receipt).unwrap();
    ledger.remove_terminal(&[key]).unwrap();
    assert_eq!(ledger.next_receipt_index(), 5);
}

#[test]
fn cancellation_after_an_earlier_fill_continues_the_receipt_audit_chain() {
    let code = StockId(0);
    let key = envelope_key(&code, OrderId(7));
    let start_audit = audit(100, 0, Money::ZERO);
    let start =
        Envelope::tick_start_existing(key.clone(), Money::from_cents(100_000), 0, start_audit);
    let after_fill_audit = audit(90, 10, Money::from_cents(10_000));
    let after_fill =
        Envelope::tick_start_existing(key.clone(), Money::from_cents(90_000), 0, after_fill_audit);
    let market = resting_market(
        &code,
        Order {
            id: OrderId(7),
            side: Side::Buy,
            price: Money::from_cents(1_000),
            qty: 90,
            original_qty: 100,
            filled_qty: 10,
            filled_value: Money::from_cents(10_000),
            owner: AccountId(1),
            seq: 0,
        },
    );
    let input = ContinuousCancelInput {
        market,
        envelopes: vec![ContinuousEnvelopeSnapshot {
            envelope: after_fill,
        }],
        operation: ContinuousCancelOperation {
            sealed_index: 41,
            account: AccountId(1),
            code,
            order_id: OrderId(7),
        },
    };

    let output = cancel_continuous_order(input).unwrap();
    let cancel = output.receipt.expect("cancel after fill emits a release");
    assert_eq!(cancel.qty_before, 90);
    assert_eq!(cancel.qty_after, 90);
    assert_eq!(cancel.value_before, Money::from_cents(10_000));
    assert_eq!(cancel.value_after, Money::from_cents(10_000));
    assert_eq!(
        cancel.delta.released,
        ResVec::new(Money::from_cents(90_000), 0)
    );
    assert_eq!(
        cancel.local_key,
        ReceiptLocalKey::new(
            JournalRank::SealedBatch,
            ReceiptSource::SealedIntent(41),
            ReceiptTransition {
                envelope: key.clone(),
                ordinal: 0,
            },
        )
        .unwrap()
    );

    let fill = EnvelopeReceipt {
        index: 0,
        local_key: ReceiptLocalKey::new(
            JournalRank::SealedBatch,
            ReceiptSource::SealedIntent(40),
            ReceiptTransition {
                envelope: key.clone(),
                ordinal: 0,
            },
        )
        .unwrap(),
        envelope: key.clone(),
        kind: ReceiptKind::Fill,
        qty_before: 100,
        qty_after: 90,
        value_before: Money::ZERO,
        value_after: Money::from_cents(10_000),
        delta: ReceiptDelta::sealed(
            ResVec::new(Money::from_cents(10_000), 0),
            ResVec::ZERO,
            ResVec::new(Money::from_cents(90_000), 0),
        ),
        nominal: FeeComponents::ZERO,
        charged: FeeComponents::ZERO,
        charged_before: FeeComponents::ZERO,
        charged_after: FeeComponents::ZERO,
        deliver_qty: 10,
        deliver_cash: Money::ZERO,
    };
    let mut ledger = EnvelopeLedger::new(11, [start]).unwrap();
    let mut receipts = [fill, cancel];
    ledger.apply(&mut receipts).unwrap();
    ledger.remove_terminal(&[key]).unwrap();
    assert_eq!(ledger.next_receipt_index(), 13);
    assert_eq!(ledger.terminal_count(), 1);
}

#[test]
fn seller_cancel_after_partial_fill_preserves_nonzero_nominal_and_charged_audit() {
    let code = StockId(0);
    let config = GameConfig::proposed_defaults();
    let transition = transition::FillTransition::sell(transition::SellFillInput {
        config: &config,
        fill_qty: 50,
        remaining_qty_after: 50,
        filled_value_before: Money::ZERO,
        gross_delta: Money::from_cents(50_000),
        nominal_before: FeeComponents::ZERO,
        charged_before: FeeComponents::ZERO,
    })
    .unwrap();
    assert!(transition.nominal_after.total().unwrap() > Money::ZERO);
    assert!(transition.charged_after.total().unwrap() > Money::ZERO);
    let key = EnvelopeKey {
        account: AccountId(1),
        stock: code,
        order: OrderId(17),
        side: Side::Sell,
    };
    let partial_audit = EnvelopeAudit {
        limit: Money::from_cents(1_000),
        remaining_qty: 50,
        filled_qty: 50,
        filled_value: Money::from_cents(50_000),
        nominal: transition.nominal_after,
        charged: transition.charged_after,
    };
    let envelope = Envelope::tick_start_existing(key.clone(), Money::ZERO, 50, partial_audit);
    let market = resting_market(
        &code,
        Order {
            id: OrderId(17),
            side: Side::Sell,
            price: Money::from_cents(1_000),
            qty: 50,
            original_qty: 100,
            filled_qty: 50,
            filled_value: Money::from_cents(50_000),
            owner: AccountId(1),
            seq: 0,
        },
    );

    let output = cancel_continuous_order(ContinuousCancelInput {
        market,
        envelopes: vec![ContinuousEnvelopeSnapshot {
            envelope: envelope.clone(),
        }],
        operation: ContinuousCancelOperation {
            sealed_index: 88,
            account: AccountId(1),
            code,
            order_id: OrderId(17),
        },
    })
    .unwrap();
    let receipt = output.receipt.unwrap();
    assert_eq!(receipt.charged_before, transition.charged_after);
    assert_eq!(receipt.charged_after, transition.charged_after);
    assert_eq!(receipt.nominal, FeeComponents::ZERO);
    assert_eq!(receipt.charged, FeeComponents::ZERO);
    assert_eq!(receipt.delta.released, ResVec::new(Money::ZERO, 50));

    let mut ledger = EnvelopeLedger::new(20, [envelope]).unwrap();
    let mut receipts = [receipt];
    ledger.apply(&mut receipts).unwrap();
    ledger.remove_terminal(&[key]).unwrap();
}

#[test]
fn cancellation_fails_closed_for_missing_duplicate_or_drifted_snapshots() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));
    let operation = ContinuousCancelOperation {
        sealed_index: 1,
        account: AccountId(1),
        code: fixture.code,
        order_id: OrderId(7),
    };
    let missing = cancel_continuous_order(ContinuousCancelInput {
        market: fixture.market.clone(),
        envelopes: Vec::new(),
        operation: operation.clone(),
    });
    assert!(missing.is_err());

    let duplicate = cancel_continuous_order(ContinuousCancelInput {
        market: fixture.market.clone(),
        envelopes: vec![fixture.snapshot.clone(), fixture.snapshot.clone()],
        operation: operation.clone(),
    });
    assert!(duplicate.is_err());

    // 任务65 #1：supplied-audit 双存已删除；漂移用例改为 envelope 审计与簿进度不一致，
    // 由 validate_snapshot 的 4 字段交叉核对负责 fail closed（语义等价迁移）。
    let drift = cancel_continuous_order(ContinuousCancelInput {
        market: fixture.market,
        envelopes: vec![ContinuousEnvelopeSnapshot {
            envelope: Envelope::tick_start_existing(
                envelope_key(&fixture.code, OrderId(7)),
                Money::from_cents(99_500),
                0,
                audit(99, 0, Money::ZERO),
            ),
        }],
        operation,
    });
    assert!(drift.is_err());
}

#[test]
fn cancellation_with_another_stock_code_is_an_explicit_unknown_stock_rejection() {
    let fixture = CancelFixture::tick_start(7, 100, 0, Money::ZERO, Money::from_cents(99_500));
    // 数值身份后无字符串可断言：目录外未知股票哨兵取 StockId(9)。
    let unknown = StockId(9);
    let output = cancel_continuous_order(ContinuousCancelInput {
        market: fixture.market,
        envelopes: vec![fixture.snapshot],
        operation: ContinuousCancelOperation {
            sealed_index: 2,
            account: AccountId(1),
            code: unknown,
            order_id: OrderId(7),
        },
    })
    .unwrap();

    assert_eq!(
        output.fact,
        ContinuousCancelFact::Rejected {
            sealed_index: 2,
            account: AccountId(1),
            code: unknown,
            order_id: OrderId(7),
            reason: ContinuousCancelRejection::UnknownStock,
        }
    );
    assert!(output.receipt.is_none());
    assert_unchanged_resting_order(&output.market, OrderId(7), AccountId(1), 100);
}

#[test]
fn stock_worker_assigns_time_priority_from_supplied_order_not_sealed_identity() {
    let code = StockId(0);
    let (mut operations, config) = validated_operations(vec![
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(990)),
            qty: 100,
        },
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(990)),
            qty: 100,
        },
    ]);
    operations.swap(0, 1);
    let expected = operations
        .iter()
        .map(|operation| place_draft(operation).order_id())
        .collect::<Vec<_>>();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert_eq!(
        output
            .market
            .resting_orders()
            .iter()
            .map(|order| order.id)
            .collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn continuous_limit_place_rests_with_its_preallocated_id_and_live_draft() {
    let code = StockId(0);
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(990)),
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert_eq!(output.created_envelopes.len(), 1);
    assert_eq!(output.created_envelopes[0].key(), draft.key());
    assert_eq!(output.created_envelopes[0].live(), draft.required());
    assert!(output.receipts.is_empty());
    assert!(output.terminal_keys.is_empty());
    assert!(output.trades.is_empty());
    assert!(output.cancel_facts.is_empty());
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Resting {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            side: Side::Buy,
            price: Money::from_cents(990),
            remaining_qty: 100,
        }]
    );
    assert_unchanged_resting_order(&output.market, draft.order_id(), draft.owner(), 100);
}

#[test]
fn price_cage_reject_consumes_the_preallocated_id_and_releases_the_draft() {
    let code = StockId(0);
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(1_021)),
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert!(output.market.resting_orders().is_empty());
    assert_created_draft(&output, &draft);
    assert_eq!(output.receipts.len(), 1);
    assert_eq!(output.receipts[0].index, 0);
    assert_eq!(output.receipts[0].kind, ReceiptKind::Reject);
    assert_eq!(output.receipts[0].envelope, *draft.key());
    assert_eq!(output.receipts[0].delta.released, draft.required());
    assert_eq!(output.receipts[0].delta.live_after, ResVec::ZERO);
    assert_eq!(output.terminal_keys, vec![draft.key().clone()]);
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Rejected {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            reason: RejectionReason::PriceCageExceeded,
        }]
    );
    validate_worker_receipts(&[], &output);
}

#[test]
fn price_cage_rechecks_an_observed_buy_after_the_earlier_admitted_sell() {
    let code = StockId(0);
    let mut game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    game.fixture_account_mut(&AccountId(0))
        .unwrap()
        .grant_position(code, 100, Money::from_cents(1000))
        .unwrap();
    let (operations, config) = validated_operations_in_session(
        &game,
        &code,
        vec![
            Intent::PlaceLimit {
                code,
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1020)),
                qty: 100,
            },
        ],
    );
    let sell = place_draft(&operations[0]).clone();
    let buy = place_draft(&operations[1]).clone();
    // This worker input fixes actual admission order within one batch, keeping
    // the matching-time recheck coverage independent of free scheduling.
    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();
    assert_eq!(
        output.place_facts,
        vec![
            ContinuousPlaceFact::Resting {
                sealed_index: sell.sealed_index(),
                account: sell.owner(),
                code,
                order_id: sell.order_id(),
                side: Side::Sell,
                price: Money::from_cents(990),
                remaining_qty: 100
            },
            ContinuousPlaceFact::Rejected {
                sealed_index: buy.sealed_index(),
                account: buy.owner(),
                code,
                order_id: buy.order_id(),
                reason: RejectionReason::PriceCageExceeded
            },
        ]
    );
    assert!(output.trades.is_empty());
    assert_eq!(output.market.resting_orders().len(), 1);
    assert_unchanged_resting_order(&output.market, sell.order_id(), sell.owner(), 100);
    assert_eq!(output.receipts.len(), 1);
    let rejected = &output.receipts[0];
    assert_eq!(rejected.kind, ReceiptKind::Reject);
    assert_eq!(rejected.envelope, *buy.key());
    assert_eq!(rejected.delta.released, buy.required());
    assert_eq!(rejected.delta.live_after, ResVec::ZERO);
    assert_eq!(output.terminal_keys, vec![buy.key().clone()]);
    validate_worker_receipts(&[], &output);
}

#[test]
fn limit_reject_after_dynamic_cage_still_terminates_the_preallocated_draft() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let maker = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(2),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_100),
        100,
    );
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(1_101)),
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![maker.clone()],
        operations,
        config,
    })
    .unwrap();

    assert_unchanged_resting_order(&output.market, OrderId(100), AccountId(2), 100);
    assert_created_draft(&output, &draft);
    assert_eq!(output.receipts.len(), 1);
    assert_eq!(output.receipts[0].kind, ReceiptKind::Reject);
    assert_eq!(output.terminal_keys, vec![draft.key().clone()]);
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Rejected {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            reason: RejectionReason::LimitExceeded,
        }]
    );
    validate_worker_receipts(&[maker], &output);
}

#[test]
fn auction_market_reject_releases_the_draft_without_routing_to_the_book() {
    let code = StockId(0);
    let (operations, config) = validated_operations(vec![Intent::PlaceMarket {
        code,
        side: Side::Buy,
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::CallAuction, 0, 1),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert!(output.market.resting_orders().is_empty());
    assert_created_draft(&output, &draft);
    assert_eq!(output.receipts.len(), 1);
    assert_eq!(output.receipts[0].kind, ReceiptKind::Reject);
    assert_eq!(output.terminal_keys, vec![draft.key().clone()]);
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Rejected {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            reason: RejectionReason::AuctionLimitOrderRequired,
        }]
    );
    validate_worker_receipts(&[], &output);
}

#[test]
fn continuous_market_without_liquidity_releases_the_draft_and_reports_zero_filled() {
    let code = StockId(0);
    let (operations, config) = validated_operations(vec![Intent::PlaceMarket {
        code,
        side: Side::Buy,
        qty: 100,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market: empty_market(&code),
        envelopes: Vec::new(),
        operations,
        config,
    })
    .unwrap();

    assert!(output.market.resting_orders().is_empty());
    assert!(output.trades.is_empty());
    assert_created_draft(&output, &draft);
    assert_eq!(output.receipts.len(), 1);
    let release = &output.receipts[0];
    assert_eq!(release.kind, ReceiptKind::Release);
    assert_eq!(release.envelope, *draft.key());
    assert_eq!(
        release.local_key,
        sealed_key(draft.sealed_index(), draft.key().clone(), 0)
    );
    assert_eq!(release.delta.spent, ResVec::ZERO);
    assert_eq!(release.delta.released, draft.required());
    assert_eq!(release.delta.live_after, ResVec::ZERO);
    assert_eq!(output.terminal_keys, vec![draft.key().clone()]);
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Filled {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            side: Side::Buy,
            // `Filled` describes market-order execution quantity; zero is an explicit accepted,
            // unfilled result whose escrow is released, not a rejection or a resting order.
            filled_qty: 0,
        }]
    );
    validate_worker_receipts(&[], &output);
}

#[test]
fn continuous_market_partial_fill_releases_remainder_with_the_next_ordinal() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let maker = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(1),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_000),
        100,
    );
    let (operations, config) = validated_operations(vec![Intent::PlaceMarket {
        code,
        side: Side::Buy,
        qty: 200,
    }]);
    let draft = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![maker.clone()],
        operations,
        config,
    })
    .unwrap();

    assert!(output.market.resting_orders().is_empty());
    assert_eq!(output.trades.len(), 1);
    assert_created_draft(&output, &draft);
    assert_eq!(output.receipts.len(), 3);
    let incoming: Vec<_> = output
        .receipts
        .iter()
        .filter(|receipt| receipt.envelope == *draft.key())
        .collect();
    assert_eq!(incoming.len(), 2);
    assert_eq!(incoming[0].kind, ReceiptKind::Fill);
    assert_eq!(incoming[0].qty_before, 200);
    assert_eq!(incoming[0].qty_after, 100);
    assert_eq!(
        incoming[0].local_key,
        sealed_key(draft.sealed_index(), draft.key().clone(), 0)
    );
    assert_eq!(incoming[1].kind, ReceiptKind::Release);
    assert_eq!(incoming[1].qty_before, 100);
    assert_eq!(incoming[1].qty_after, 100);
    assert_eq!(
        incoming[1].local_key,
        sealed_key(draft.sealed_index(), draft.key().clone(), 1)
    );
    assert_eq!(incoming[1].delta.spent, ResVec::ZERO);
    assert_ne!(incoming[1].delta.released, ResVec::ZERO);
    assert_eq!(incoming[1].delta.live_after, ResVec::ZERO);
    assert!(output.terminal_keys.contains(draft.key()));
    assert!(output.terminal_keys.contains(maker.envelope.key()));
    assert_eq!(
        output.place_facts,
        vec![ContinuousPlaceFact::Filled {
            sealed_index: draft.sealed_index(),
            account: draft.owner(),
            code,
            order_id: draft.order_id(),
            side: Side::Buy,
            filled_qty: 100,
        }]
    );
    validate_worker_receipts(&[maker], &output);
}

#[test]
fn continuous_match_emits_per_envelope_ordinals_and_unnumbered_valid_receipts() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let first = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(1),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_000),
        100,
    );
    let second = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(2),
        OrderId(101),
        Side::Sell,
        Money::from_cents(1_000),
        100,
    );
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
        qty: 200,
    }]);
    let draft = place_draft(&operations[0]).clone();
    let sealed_index = draft.sealed_index();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![first.clone(), second.clone()],
        operations,
        config,
    })
    .unwrap();

    assert_created_draft(&output, &draft);
    assert_eq!(output.trades.len(), 2);
    assert_eq!(output.trades[0].stock, code);
    assert_eq!(output.trades[1].stock, code);
    assert_eq!(output.trades[0].triggering_sealed_index, sealed_index);
    assert_eq!(output.trades[1].triggering_sealed_index, sealed_index);
    assert_eq!(output.trades[0].stock_local_trade_event_index, 0);
    assert_eq!(output.trades[1].stock_local_trade_event_index, 1);
    assert_eq!(output.trades[0].trade.maker_order_id, OrderId(100));
    assert_eq!(output.trades[1].trade.maker_order_id, OrderId(101));
    assert_eq!(output.receipts.len(), 4);
    assert!(output.receipts.iter().all(|receipt| receipt.index == 0));
    let mut actual_keys: Vec<_> = output
        .receipts
        .iter()
        .map(|receipt| receipt.local_key.clone())
        .collect();
    actual_keys.sort();
    let mut expected_keys = vec![
        sealed_key(sealed_index, first.envelope.key().clone(), 0),
        sealed_key(sealed_index, second.envelope.key().clone(), 0),
        sealed_key(sealed_index, draft.key().clone(), 0),
        sealed_key(sealed_index, draft.key().clone(), 1),
    ];
    expected_keys.sort();
    assert_eq!(actual_keys, expected_keys);
    assert_eq!(output.terminal_keys.len(), 3);
    assert!(output.terminal_keys.contains(first.envelope.key()));
    assert!(output.terminal_keys.contains(second.envelope.key()));
    assert!(output.terminal_keys.contains(draft.key()));
    let seller_receipts: Vec<_> = output
        .receipts
        .iter()
        .filter(|receipt| receipt.envelope.side == Side::Sell)
        .collect();
    assert_eq!(seller_receipts.len(), 2);
    assert!(seller_receipts
        .iter()
        .all(|receipt| receipt.nominal.total().unwrap() > Money::ZERO));
    assert!(seller_receipts
        .iter()
        .all(|receipt| receipt.charged.total().unwrap() > Money::ZERO));
    assert!(output.market.resting_orders().is_empty());
    for (trade_fact, receipt_pair) in output.trades.iter().zip(output.receipts.chunks_exact(2)) {
        assert_eq!(
            receipt_pair[0].qty_before - receipt_pair[0].qty_after,
            trade_fact.trade.qty
        );
        assert_eq!(
            receipt_pair[1].qty_before - receipt_pair[1].qty_after,
            trade_fact.trade.qty
        );
        let gross = trade_fact
            .trade
            .price
            .mul_shares(trade_fact.trade.qty)
            .unwrap();
        assert_eq!(
            receipt_pair[0]
                .value_after
                .sub(receipt_pair[0].value_before)
                .unwrap(),
            gross
        );
        assert_eq!(
            receipt_pair[1]
                .value_after
                .sub(receipt_pair[1].value_before)
                .unwrap(),
            gross
        );
    }
    validate_worker_receipts(&[first, second], &output);
}

#[test]
fn fill_receipts_loads_only_the_incoming_order_and_traded_maker() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let maker = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(1),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_000),
        200,
    );
    let maker_key = maker.envelope.key().clone();
    let mut envelopes = vec![maker.envelope];
    for index in 0..64 {
        envelopes.push(
            add_resting_snapshot(
                &mut market,
                &code,
                AccountId(10 + index),
                OrderId(200 + index),
                Side::Buy,
                Money::from_cents(900),
                100,
            )
            .envelope,
        );
    }
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
        qty: 200,
    }]);
    let draft = place_draft(&operations[0]);
    envelopes.push(draft.materialize_envelope());
    let ledger = EnvelopeLedger::new(0, envelopes).unwrap();
    let first_trade = Trade {
        price: Money::from_cents(1_000),
        qty: 100,
        maker: AccountId(1),
        taker: draft.owner(),
        maker_order_id: OrderId(100),
        taker_order_id: draft.order_id(),
        maker_filled_value_before: Money::ZERO,
        taker_filled_value_before: Money::ZERO,
    };
    let second_trade = Trade {
        maker_filled_value_before: Money::from_cents(100_000),
        taker_filled_value_before: Money::from_cents(100_000),
        ..first_trade.clone()
    };
    let (receipts, states, ordinals) =
        fill_receipts(draft, &[first_trade, second_trade], &ledger, &config, None).unwrap();

    assert_eq!(receipts.len(), 4);
    assert_eq!(states.len(), 2);
    assert_eq!(ordinals.len(), 2);
    assert_eq!(ordinals[&maker_key], 2);
    assert!(states.contains_key(draft.key()));
    assert_eq!(states[&maker_key].audit().remaining_qty, 0);
    assert_eq!(
        states[&maker_key].audit().filled_value,
        Money::from_cents(200_000)
    );
    assert_eq!(receipts[1].local_key.transition_ordinal(), 0);
    assert_eq!(receipts[3].local_key.transition_ordinal(), 1);
    assert_eq!(receipts[3].charged_before, receipts[1].charged_after);
    assert_eq!(
        receipts[3].charged_after,
        FeeComponents {
            commission: config.commission(Money::from_cents(200_000)).unwrap(),
            stamp_tax: config.stamp_tax(Money::from_cents(200_000)).unwrap(),
            transfer_fee: config.transfer_fee(Money::from_cents(200_000)).unwrap(),
        }
    );
    assert_eq!(
        receipts[3].charged_after,
        states[&maker_key].audit().charged
    );
    assert_eq!(ledger.iter().count(), 66);
    let terminal_keys = states
        .iter()
        .filter(|(_, envelope)| envelope.live() == ResVec::ZERO)
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    let mut replay = ledger;
    let mut checked = receipts;
    replay
        .apply_private_for_stock_round(&mut checked, &terminal_keys)
        .unwrap();
    replay.validate_complete_evidence().unwrap();
}

#[test]
fn same_stock_competing_limits_fill_in_received_order_with_descending_identities() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let maker = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(1),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_000),
        100,
    );
    let (mut operations, config) = validated_operations(vec![
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
            qty: 100,
        },
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
            qty: 100,
        },
    ]);
    let first_received = place_draft(&operations[1]).order_id();
    let later = place_draft(&operations[0]).order_id();
    operations.reverse();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![maker.clone()],
        operations,
        config,
    })
    .unwrap();

    assert_eq!(output.trades.len(), 1);
    assert_eq!(output.trades[0].triggering_sealed_index, 1);
    assert_eq!(output.trades[0].trade.maker_order_id, OrderId(100));
    assert_eq!(output.trades[0].trade.taker_order_id, first_received);
    assert_eq!(output.trades[0].trade.qty, 100);
    assert_eq!(output.market.resting_orders().len(), 1);
    assert_eq!(output.market.resting_orders()[0].id, later);
    assert_eq!(output.receipts.len(), 2);
    assert!(output
        .receipts
        .iter()
        .all(|receipt| { receipt.local_key.source() == ReceiptSource::SealedIntent(1) }));
    validate_worker_receipts(&[maker], &output);
}

#[test]
fn trade_fact_identity_spans_multiple_sealed_operations_legs_and_makers() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let makers = [
        add_resting_snapshot(
            &mut market,
            &code,
            AccountId(1),
            OrderId(100),
            Side::Sell,
            Money::from_cents(1_000),
            100,
        ),
        add_resting_snapshot(
            &mut market,
            &code,
            AccountId(2),
            OrderId(101),
            Side::Sell,
            Money::from_cents(1_000),
            100,
        ),
        add_resting_snapshot(
            &mut market,
            &code,
            AccountId(3),
            OrderId(102),
            Side::Sell,
            Money::from_cents(1_000),
            100,
        ),
    ];
    let (operations, config) = validated_operations(vec![
        Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 200,
        },
        Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 100,
        },
    ]);

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: makers.to_vec(),
        operations,
        config,
    })
    .unwrap();

    assert_eq!(output.trades.len(), 3);
    assert_eq!(
        output
            .trades
            .iter()
            .map(|fact| (
                fact.triggering_sealed_index,
                fact.stock_local_trade_event_index,
                fact.trade.maker_order_id,
                fact.trade.qty,
            ))
            .collect::<Vec<_>>(),
        vec![
            (0, 0, OrderId(100), 100),
            (0, 1, OrderId(101), 100),
            (1, 2, OrderId(102), 100),
        ]
    );
    assert!(output.trades.iter().all(|fact| fact.stock == code));
    assert_eq!(output.place_facts.len(), 2);
    assert!(matches!(
        output.place_facts[0],
        ContinuousPlaceFact::Filled {
            sealed_index: 0,
            filled_qty: 200,
            ..
        }
    ));
    assert!(matches!(
        output.place_facts[1],
        ContinuousPlaceFact::Filled {
            sealed_index: 1,
            filled_qty: 100,
            ..
        }
    ));
    assert_eq!(output.receipts.len(), 6);
    for (trade_fact, receipt_pair) in output.trades.iter().zip(output.receipts.chunks_exact(2)) {
        assert!(receipt_pair.iter().all(|receipt| receipt.local_key.source()
            == ReceiptSource::SealedIntent(trade_fact.triggering_sealed_index)));
        assert!(receipt_pair
            .iter()
            .all(|receipt| receipt.qty_before - receipt.qty_after == trade_fact.trade.qty));
    }
    validate_worker_receipts(&makers, &output);
}

#[test]
fn account_facts_use_the_triggering_sealed_operation_as_identity() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let existing = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(0),
        OrderId(100),
        Side::Buy,
        Money::from_cents(980),
        100,
    );
    let (operations, config) = validated_operations(vec![
        Intent::Cancel {
            code,
            id: OrderId(100),
        },
        Intent::PlaceLimit {
            code,
            side: Side::Buy,
            price: crate::LimitPrice::Fixed(Money::from_cents(990)),
            qty: 100,
        },
    ]);
    let draft = place_draft(&operations[1]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![existing.clone()],
        operations,
        config,
    })
    .unwrap();

    assert_eq!(output.cancel_facts.len(), 1);
    assert_eq!(output.place_facts.len(), 1);
    assert_eq!(
        output.cancel_facts[0],
        ContinuousCancelFact::Canceled {
            sealed_index: 0,
            account: AccountId(0),
            code,
            order_id: OrderId(100),
            side: Side::Buy,
            remaining_qty: 100,
        }
    );
    assert_eq!(
        output.place_facts[0],
        ContinuousPlaceFact::Resting {
            sealed_index: 1,
            account: AccountId(0),
            code,
            order_id: draft.order_id(),
            side: Side::Buy,
            price: Money::from_cents(990),
            remaining_qty: 100,
        }
    );
    validate_worker_receipts(&[existing], &output);
}

#[test]
fn each_stock_worker_numbers_trade_facts_from_zero() {
    for code in [
        StockId(0),
        // 数值身份后无字符串可断言：双股循环按 rank 取 0/1。
        StockId(1),
    ] {
        let mut market = empty_market(&code);
        let maker = add_resting_snapshot(
            &mut market,
            &code,
            AccountId(1),
            OrderId(100),
            Side::Sell,
            Money::from_cents(1_000),
            100,
        );
        let (operations, config) = validated_operations_for_stock(
            &code,
            vec![Intent::PlaceMarket {
                code,
                side: Side::Buy,
                qty: 100,
            }],
        );
        let sealed_index = operations[0].sealed_index();

        let output = process_continuous_stock(ContinuousStockInput {
            policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
            market,
            envelopes: vec![maker.clone()],
            operations,
            config,
        })
        .unwrap();

        assert_eq!(output.trades.len(), 1);
        assert_eq!(output.trades[0].stock, code);
        assert_eq!(output.trades[0].triggering_sealed_index, sealed_index);
        assert_eq!(output.trades[0].stock_local_trade_event_index, 0);
        validate_worker_receipts(&[maker], &output);
    }
}

#[test]
fn trade_fact_index_overflow_is_atomic() {
    let code = StockId(0);
    let trade = Trade {
        price: Money::from_cents(1_000),
        qty: 100,
        maker: AccountId(1),
        taker: AccountId(2),
        maker_order_id: OrderId(10),
        taker_order_id: OrderId(11),
        maker_filled_value_before: Money::ZERO,
        taker_filled_value_before: Money::ZERO,
    };
    let sentinel = ContinuousTradeFact {
        stock: code,
        triggering_sealed_index: 6,
        stock_local_trade_event_index: 9,
        trade: trade.clone(),
    };
    let mut facts = vec![sentinel.clone()];
    let mut next = u64::MAX;

    let result = append_trade_facts(&code, 7, &[trade], &mut next, &mut facts);

    assert!(result.is_err());
    assert_eq!(next, u64::MAX);
    assert_eq!(facts, vec![sentinel]);
}

#[test]
fn partial_seller_fill_keeps_live_shares_and_nonzero_fee_audit() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let seller = add_resting_snapshot(
        &mut market,
        &code,
        AccountId(1),
        OrderId(100),
        Side::Sell,
        Money::from_cents(1_000),
        200,
    );
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: crate::LimitPrice::Fixed(Money::from_cents(1_000)),
        qty: 100,
    }]);
    let incoming = place_draft(&operations[0]).clone();

    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: vec![seller.clone()],
        operations,
        config,
    })
    .unwrap();

    assert_created_draft(&output, &incoming);
    let seller_receipt = output
        .receipts
        .iter()
        .find(|receipt| receipt.envelope == *seller.envelope.key())
        .unwrap();
    assert_eq!(seller_receipt.qty_before, 200);
    assert_eq!(seller_receipt.qty_after, 100);
    assert_eq!(seller_receipt.delta.spent, ResVec::new(Money::ZERO, 100));
    assert_eq!(
        seller_receipt.delta.live_after,
        ResVec::new(Money::ZERO, 100)
    );
    assert!(seller_receipt.nominal.total().unwrap() > Money::ZERO);
    assert!(seller_receipt.charged.total().unwrap() > Money::ZERO);
    assert!(!output.terminal_keys.contains(seller.envelope.key()));
    assert!(output.terminal_keys.contains(incoming.key()));
    assert_unchanged_resting_order(&output.market, OrderId(100), AccountId(1), 100);
    validate_worker_receipts(&[seller], &output);
}

struct CancelFixture {
    code: StockId,
    market: Market,
    snapshot: ContinuousEnvelopeSnapshot,
}

impl CancelFixture {
    fn tick_start(
        order_id: u64,
        remaining_qty: u64,
        filled_qty: u64,
        filled_value: Money,
        live_cash: Money,
    ) -> Self {
        Self::new(
            order_id,
            remaining_qty,
            filled_qty,
            filled_value,
            live_cash,
            false,
        )
    }

    fn created_at_validation(order_id: u64, remaining_qty: u64, live_cash: Money) -> Self {
        Self::new(order_id, remaining_qty, 0, Money::ZERO, live_cash, true)
    }

    fn new(
        order_id: u64,
        remaining_qty: u64,
        filled_qty: u64,
        filled_value: Money,
        live_cash: Money,
        created_at_validation: bool,
    ) -> Self {
        let code = StockId(0);
        let order = Order {
            id: OrderId(order_id),
            side: Side::Buy,
            price: Money::from_cents(1_000),
            qty: remaining_qty,
            original_qty: remaining_qty + filled_qty,
            filled_qty,
            filled_value,
            owner: AccountId(1),
            seq: 0,
        };
        let market = resting_market(&code, order);
        let envelope_audit = audit(remaining_qty, filled_qty, filled_value);
        let key = envelope_key(&code, OrderId(order_id));
        let envelope = if created_at_validation {
            Envelope::created_at_validation(key, live_cash, 0, envelope_audit)
        } else {
            Envelope::tick_start_existing(key, live_cash, 0, envelope_audit)
        };
        Self {
            code,
            market,
            snapshot: ContinuousEnvelopeSnapshot { envelope },
        }
    }

    fn input(
        &self,
        sealed_index: u64,
        account: AccountId,
        order_id: OrderId,
    ) -> ContinuousCancelInput {
        ContinuousCancelInput {
            market: self.market.clone(),
            envelopes: vec![self.snapshot.clone()],
            operation: ContinuousCancelOperation {
                sealed_index,
                account,
                code: self.code,
                order_id,
            },
        }
    }
}

fn resting_market(code: &StockId, order: Order) -> Market {
    let mut market =
        Market::new(*code, Money::from_cents(1_000), 0.10, Money::from_cents(1)).unwrap();
    let result = market.place(order).unwrap();
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    market
}

fn envelope_key(code: &StockId, order: OrderId) -> EnvelopeKey {
    EnvelopeKey {
        account: AccountId(1),
        stock: *code,
        order,
        side: Side::Buy,
    }
}

fn audit(remaining_qty: u64, filled_qty: u64, filled_value: Money) -> EnvelopeAudit {
    EnvelopeAudit {
        limit: Money::from_cents(1_000),
        remaining_qty,
        filled_qty,
        filled_value,
        nominal: FeeComponents::ZERO,
        charged: FeeComponents::ZERO,
    }
}

fn assert_unchanged_resting_order(market: &Market, id: OrderId, owner: AccountId, qty: u64) {
    let orders = market.resting_orders();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].id, id);
    assert_eq!(orders[0].owner, owner);
    assert_eq!(orders[0].qty, qty);
}

fn validated_operations(intents: Vec<Intent>) -> (Vec<ValidatedOperation>, GameConfig) {
    let code = StockId(0);
    validated_operations_for_stock(&code, intents)
}

fn validated_operations_for_stock(
    code: &StockId,
    intents: Vec<Intent>,
) -> (Vec<ValidatedOperation>, GameConfig) {
    let game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    validated_operations_in_session(&game, code, intents)
}

fn validated_operations_in_session(
    game: &GameSession,
    code: &StockId,
    intents: Vec<Intent>,
) -> (Vec<ValidatedOperation>, GameConfig) {
    let account = AccountId(0);
    let plan = plan_tick(PhaseInput { session: game }).unwrap();
    let candidates = intents
        .into_iter()
        .enumerate()
        .map(|(index, intent)| {
            IntentCandidate::new(
                IntentCandidateKey::player(u64::try_from(index).unwrap()),
                account,
                intent,
            )
        })
        .collect();
    let batch = IntentCandidateBatch::new(candidates).unwrap();
    let context = AccountValidationContext::new([(
        *code,
        StockValidation::new(
            SecurityCategory::MainBoard,
            Money::from_cents(1_100),
            Money::from_cents(900),
            true,
        ),
    )])
    .unwrap();
    let config = game.state.setup.config.clone();
    let output = CandidateValidationInput::new_with_context(
        batch,
        plan.decision_resources().unwrap().clone(),
        plan.envelope_ledger().unwrap(),
        game.state.next_order_id,
        config.clone(),
        context,
    )
    .unwrap()
    .validate()
    .unwrap();
    assert_eq!(output.rejected().count(), 0);
    (output.operations().to_vec(), config)
}

fn place_draft(operation: &ValidatedOperation) -> &EnvelopeDraft {
    match operation {
        ValidatedOperation::Place(draft) => draft,
        ValidatedOperation::Cancel { .. } => panic!("预期 AccountValidation Place operation"),
    }
}

fn empty_market(code: &StockId) -> Market {
    Market::new(*code, Money::from_cents(1_000), 0.10, Money::from_cents(1)).unwrap()
}

fn add_resting_snapshot(
    market: &mut Market,
    code: &StockId,
    owner: AccountId,
    order_id: OrderId,
    side: Side,
    price: Money,
    qty: u64,
) -> ContinuousEnvelopeSnapshot {
    let order = Order {
        id: order_id,
        side,
        price,
        qty,
        original_qty: qty,
        filled_qty: 0,
        filled_value: Money::ZERO,
        owner,
        seq: 0,
    };
    let result = market.place(order).unwrap();
    assert!(result.trades.is_empty());
    assert!(result.resting.is_some());
    let key = EnvelopeKey {
        account: owner,
        stock: *code,
        order: order_id,
        side,
    };
    let envelope_audit = EnvelopeAudit {
        limit: price,
        remaining_qty: qty,
        filled_qty: 0,
        filled_value: Money::ZERO,
        nominal: FeeComponents::ZERO,
        charged: FeeComponents::ZERO,
    };
    let (cash, shares) = match side {
        Side::Buy => (
            crate::session::buy_order_reservation(
                &GameConfig::proposed_defaults(),
                price,
                qty,
                Money::ZERO,
            )
            .unwrap(),
            0,
        ),
        Side::Sell => (Money::ZERO, qty),
    };
    ContinuousEnvelopeSnapshot {
        envelope: Envelope::tick_start_existing(key, cash, shares, envelope_audit),
    }
}

fn sealed_key(sealed_index: u64, envelope: EnvelopeKey, ordinal: u64) -> ReceiptLocalKey {
    ReceiptLocalKey::new(
        JournalRank::SealedBatch,
        ReceiptSource::SealedIntent(sealed_index),
        ReceiptTransition { envelope, ordinal },
    )
    .unwrap()
}

fn assert_created_draft(output: &ContinuousStockOutput, draft: &EnvelopeDraft) {
    assert_eq!(output.created_envelopes.len(), 1);
    assert_eq!(output.created_envelopes[0].key(), draft.key());
    assert_eq!(output.created_envelopes[0].live(), draft.required());
}

fn validate_worker_receipts(
    initial: &[ContinuousEnvelopeSnapshot],
    output: &ContinuousStockOutput,
) {
    let envelopes = initial
        .iter()
        .map(|snapshot| snapshot.envelope.clone())
        .chain(output.created_envelopes.iter().cloned());
    let mut ledger = EnvelopeLedger::new(100, envelopes).unwrap();
    let mut receipts = output.receipts.clone();
    ledger.apply(&mut receipts).unwrap();
    ledger.remove_terminal(&output.terminal_keys).unwrap();
    assert_eq!(ledger.next_receipt_index(), 100 + receipts.len() as u64);
}

#[test]
fn symbolic_resolution_and_two_makers_keep_source_local_fill_ordinals() {
    let code = StockId(0);
    let mut market = empty_market(&code);
    let initial = (0..2)
        .map(|index| {
            add_resting_snapshot(
                &mut market,
                &code,
                AccountId(1 + index),
                OrderId(100 + index),
                Side::Sell,
                Money::from_cents(1_000),
                100,
            )
        })
        .collect::<Vec<_>>();
    let (operations, config) = validated_operations(vec![Intent::PlaceLimit {
        code,
        side: Side::Buy,
        price: LimitPrice::Highest,
        qty: 200,
    }]);
    let draft = place_draft(&operations[0]).clone();
    let resolved = market.limit_order_price_bound(Side::Buy, true).unwrap();
    let output = process_continuous_stock(ContinuousStockInput {
        policy: super::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes: initial.clone(),
        operations,
        config,
    })
    .unwrap();
    let incoming = output
        .receipts
        .iter()
        .filter(|receipt| &receipt.envelope == draft.key())
        .collect::<Vec<_>>();
    assert_eq!(
        incoming
            .iter()
            .map(|receipt| receipt.local_key.transition_ordinal())
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(
        incoming[0].kind,
        ReceiptKind::PriceResolved {
            requested: LimitPrice::Highest,
            before: draft.limit(),
            after: resolved
        }
    );
    assert_eq!((incoming[1].qty_before, incoming[1].qty_after), (200, 100));
    assert_eq!((incoming[2].qty_before, incoming[2].qty_after), (100, 0));
    for maker in &initial {
        let receipt = output
            .receipts
            .iter()
            .find(|receipt| &receipt.envelope == maker.envelope.key())
            .unwrap();
        assert_eq!(receipt.local_key.transition_ordinal(), 0);
        assert_eq!((receipt.qty_before, receipt.qty_after), (100, 0));
    }
    validate_worker_receipts(&initial, &output);
}

#[test]
fn dense_private_market_errors_follow_book_order_across_parallel_threshold() {
    for count in [511, 512, 513] {
        let code = StockId(0);
        let mut market = empty_market(&code);
        let rows: Vec<_> = (0..count)
            .map(|index| {
                add_resting_snapshot(
                    &mut market,
                    &code,
                    AccountId(1),
                    OrderId(5000 - index),
                    Side::Buy,
                    Money::from_cents(900),
                    100,
                )
                .envelope
            })
            .collect();
        for first_missing in [false, true] {
            let missing = if first_missing { 0 } else { rows.len() - 1 };
            let underfunded = if first_missing { rows.len() - 1 } else { 0 };
            let invalid = rows.iter().enumerate().filter_map(|(index, envelope)| {
                if index == missing {
                    None
                } else if index == underfunded {
                    Some(Envelope::tick_start_existing(
                        envelope.key().clone(),
                        Money::from_cents(1),
                        0,
                        envelope.audit(),
                    ))
                } else {
                    Some(envelope.clone())
                }
            });
            let ledger = super::private_stock_ledger::PrivateStockLedger::new(invalid).unwrap();
            let before: Vec<_> = ledger
                .iter()
                .map(|(_, envelope)| envelope.clone())
                .collect();
            let before_market = market.resting_orders();
            for threads in [1, 4] {
                let error = crate::compute::ComputeContext::from_workers(threads)
                    .install(|| {
                        validate_private_market_ledger(
                            &market,
                            &ledger,
                            &GameConfig::proposed_defaults(),
                        )
                    })
                    .unwrap_err();
                assert_eq!(
                    error,
                    StepFatal::InvariantViolation {
                        description: if first_missing {
                            "stock round left a resting order without a live envelope"
                        } else {
                            "resting buy envelope disagrees with its exact reservation"
                        }
                        .to_owned(),
                        location: "pipeline::continuous_matching".to_owned(),
                    },
                    "{count}行/{threads}worker应按book序选择首错"
                );
                assert_eq!(
                    ledger
                        .iter()
                        .map(|(_, envelope)| envelope.clone())
                        .collect::<Vec<_>>(),
                    before
                );
                assert_eq!(market.resting_orders(), before_market);
            }
        }
    }
}
