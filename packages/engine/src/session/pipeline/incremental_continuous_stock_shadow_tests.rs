use super::*;
use crate::session::pipeline::{
    plan_tick, AccountValidationContext, CandidateValidationInput, Envelope, EnvelopeAudit,
    EnvelopeKey, EnvelopeLedger, FeeComponents, IntentCandidate, IntentCandidateBatch,
    IntentCandidateKey, PhaseInput, ReceiptKind, ResVec, StockValidation,
};
use crate::session::pipeline::{
    with_executor_perturbation, ExecutorBoundary, ExecutorPermutation, ExecutorPerturbation,
};
use crate::{
    AccountId, Event, GameConfig, GameSession, Intent, Money, Order, OrderId, SecurityCategory,
    Side,
};

fn apply_projection(market: &mut Market, round: &ContinuousExecutionRound, code: &StockId) {
    market
        .apply_changed_orders(
            round.projections[code]
                .market_delta
                .as_ref()
                .unwrap()
                .clone(),
        )
        .unwrap();
}

#[test]
fn same_stock_cancellations_follow_supplied_order_even_when_identity_numbers_descend() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let input = stock_input(market.clone(), vec![maker], GameConfig::proposed_defaults());
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![input]).unwrap();
    let cancel = |key, sealed_index| ValidatedOperation::Cancel {
        candidate_key: IntentCandidateKey::player(key),
        sealed_index,
        account: AccountId(11),
        code,
        order_id: OrderId(100),
    };

    let round = coordinator
        .apply_round(vec![cancel(9, 9), cancel(2, 2)])
        .unwrap();
    let first = round
        .facts
        .iter()
        .find(|fact| fact.candidate_key == IntentCandidateKey::player(9))
        .unwrap();
    let second = round
        .facts
        .iter()
        .find(|fact| fact.candidate_key == IntentCandidateKey::player(2))
        .unwrap();
    assert!(matches!(
        first.outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Canceled { .. })
    ));
    assert!(matches!(
        second.outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Rejected {
            reason: ContinuousCancelRejection::OrderNotFound,
            ..
        })
    ));
    apply_projection(&mut market, &round, &code);
    assert_eq!(market.resting_order_count(), 0);
}

#[test]
fn post_quote_expiry_stock_shadow_survives_routes_and_same_tick_cancel_sees_the_created_order() {
    let code = stock("600888");
    let (operations, config, first_order_id) = validated_operations(&code, |next_order_id| {
        vec![
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
            Intent::Cancel {
                code,
                id: OrderId(next_order_id),
            },
        ]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            empty_market(&code),
            vec![],
            config,
        )])
        .unwrap();
    let mut projected = empty_market(&code);

    let first = coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    assert_eq!(first.facts.len(), 1);
    assert_eq!(first.facts[0].allocated_order_id(), Some(first_order_id));
    assert!(matches!(
        first.facts[0].outcome(),
        ContinuousExecutionOutcome::Place {
            fact: ContinuousPlaceFact::Resting {
                order_id,
                remaining_qty: 100,
                ..
            },
            original_qty: 100,
        } if *order_id == first_order_id
    ));
    apply_projection(&mut projected, &first, &code);
    assert_eq!(projected.resting_order_count(), 1);

    let second = coordinator
        .apply_round(vec![operations[1].clone()])
        .unwrap();
    assert_eq!(second.facts.len(), 1);
    assert!(matches!(
        second.facts[0].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Canceled {
            order_id,
            ..
        }) if *order_id == first_order_id
    ));
    apply_projection(&mut projected, &second, &code);
    assert_eq!(projected.resting_order_count(), 0);

    let finish = coordinator.finish().unwrap();
    assert!(finish.detached_facts.is_empty());
    assert_eq!(finish.workers.len(), 1);
    assert_eq!(
        projected.resting_orders(),
        finish.workers[0].market.resting_orders()
    );
    assert_eq!(
        projected.filled_orders(),
        finish.workers[0].market.filled_orders()
    );
    assert_eq!(
        projected.book_next_sequence(),
        finish.workers[0].market.book_next_sequence()
    );
    assert_eq!(finish.workers[0].created_envelopes.len(), 1);
    assert_eq!(finish.workers[0].place_facts.len(), 1);
    assert_eq!(finish.workers[0].cancel_facts.len(), 1);
}

#[test]
fn private_stock_round_places_then_cancels_in_one_batch_with_complete_evidence() {
    let code = stock("600888");
    let (operations, config, order_id) = validated_operations(&code, |next_order_id| {
        vec![
            Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(Money::from_cents(990)),
                qty: 100,
            },
            Intent::Cancel {
                code,
                id: OrderId(next_order_id),
            },
        ]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            empty_market(&code),
            vec![],
            config,
        )])
        .unwrap();

    let round = coordinator.apply_round(operations).unwrap();
    assert_eq!(round.facts.len(), 2);
    assert!(matches!(
        round.facts[1].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Canceled {
            order_id: canceled,
            remaining_qty: 100,
            ..
        }) if *canceled == order_id
    ));
    assert_eq!(round.receipts.len(), 1);
    assert_eq!(round.receipts[0].kind, ReceiptKind::Release);
    assert_eq!(round.receipts[0].envelope.order, order_id);
    assert!(round.receipts[0].delta.released.cash > Money::ZERO);
    assert_eq!(round.receipts[0].delta.live_after, ResVec::ZERO);
    let stock = &coordinator.stocks[&code];
    assert_eq!(stock.market.resting_order_count(), 0);
    assert_eq!(stock.ledger.terminal_count(), 1);
    stock.ledger.validate_complete_evidence().unwrap();

    let finished = coordinator.finish().unwrap();
    assert_eq!(finished.workers[0].created_envelopes.len(), 1);
    assert_eq!(finished.workers[0].terminal_keys.len(), 1);
}

#[test]
fn immediate_full_fill_has_a_typed_outcome_without_an_order_accepted_fact() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let (operations, config, incoming_id) = validated_operations(&code, |_| {
        vec![Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 100,
        }]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market,
            vec![maker],
            config,
        )])
        .unwrap();

    let round = coordinator.apply_round(operations).unwrap();

    assert_eq!(round.facts.len(), 1);
    assert_eq!(round.facts[0].allocated_order_id(), Some(incoming_id));
    assert!(matches!(
        round.facts[0].outcome(),
        ContinuousExecutionOutcome::Place {
            fact: ContinuousPlaceFact::Filled {
                order_id,
                filled_qty: 100,
                ..
            },
            original_qty: 100,
        } if *order_id == incoming_id
    ));
    assert_eq!(round.trades.len(), 1);
    assert_eq!(round.receipts.len(), 2);
    assert!(
        crate::session::pipeline::execution_fact_producers::adapt_continuous_execution_facts(
            &round.facts
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn one_incoming_order_fills_each_resting_maker_once() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let first = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let second = add_resting(
        &mut market,
        &code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let (operations, config, _) = validated_operations(&code, |_| {
        vec![Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 200,
        }]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market.clone(),
            vec![first, second],
            config,
        )])
        .unwrap();

    let round = coordinator.apply_round(operations).unwrap();

    assert_eq!(round.trades.len(), 2);
    assert_eq!(round.receipts.len(), 4);
    apply_projection(&mut market, &round, &code);
    assert_eq!(market.resting_order_count(), 0);
    assert_eq!(
        round
            .receipts
            .iter()
            .filter(|receipt| receipt.envelope.side == Side::Sell)
            .map(|receipt| (
                receipt.envelope.account,
                receipt.envelope.order,
                receipt.kind,
                receipt.qty_after,
            ))
            .collect::<Vec<_>>(),
        vec![
            (AccountId(11), OrderId(100), ReceiptKind::Fill, 0),
            (AccountId(12), OrderId(101), ReceiptKind::Fill, 0),
        ]
    );
}

#[test]
fn stock_local_trade_identity_continues_across_adaptive_routes() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let first = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let second = add_resting(
        &mut market,
        &code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let (operations, config, _) = validated_operations(&code, |_| {
        vec![
            Intent::PlaceMarket {
                code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code,
                side: Side::Buy,
                qty: 100,
            },
        ]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market,
            vec![first, second],
            config,
        )])
        .unwrap();

    let first_round = coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    let second_round = coordinator
        .apply_round(vec![operations[1].clone()])
        .unwrap();

    assert_eq!(first_round.trades[0].stock_local_trade_event_index, 0);
    assert_eq!(second_round.trades[0].stock_local_trade_event_index, 1);
    let finish = coordinator.finish().unwrap();
    assert_eq!(
        finish.workers[0]
            .trades
            .iter()
            .map(|fact| fact.stock_local_trade_event_index)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
}

#[test]
fn sell_maker_conservation_survives_partial_fills_across_routes() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        200,
    );
    let (operations, config, _) = validated_operations(&code, |_| {
        vec![
            Intent::PlaceMarket {
                code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code,
                side: Side::Buy,
                qty: 100,
            },
        ]
    });
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market.clone(),
            vec![maker],
            config,
        )])
        .unwrap();

    let first = coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    let second = coordinator
        .apply_round(vec![operations[1].clone()])
        .unwrap();

    assert_eq!(first.trades.len(), 1);
    assert_eq!(second.trades.len(), 1);
    assert_eq!(first.receipts.len(), 2);
    assert_eq!(second.receipts.len(), 2);
    let mut projected = market;
    apply_projection(&mut projected, &first, &code);
    assert_eq!(projected.resting_order_count(), 1);
    apply_projection(&mut projected, &second, &code);
    assert_eq!(projected.resting_order_count(), 0);

    let finish = coordinator.finish().unwrap();
    assert_eq!(
        projected.resting_orders(),
        finish.workers[0].market.resting_orders()
    );
    assert_eq!(
        projected.filled_orders(),
        finish.workers[0].market.filled_orders()
    );
    assert_eq!(
        projected.last_price(),
        finish.workers[0].market.last_price()
    );
    assert_eq!(finish.workers[0].receipts.len(), 4);
    assert_eq!(finish.workers[0].terminal_keys.len(), 3);
}

#[test]
fn buy_maker_conservation_survives_partial_fills_across_routes() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Buy,
        200,
    );
    let (operations, config) = validated_sell_operations(&code);
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market.clone(),
            vec![maker],
            config,
        )])
        .unwrap();

    let first = coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    let second = coordinator
        .apply_round(vec![operations[1].clone()])
        .unwrap();

    assert_eq!(first.trades.len(), 1);
    assert_eq!(second.trades.len(), 1);
    let mut projected = market;
    apply_projection(&mut projected, &first, &code);
    assert_eq!(projected.resting_order_count(), 1);
    apply_projection(&mut projected, &second, &code);
    assert_eq!(projected.resting_order_count(), 0);
    let finish = coordinator.finish().unwrap();
    assert_eq!(finish.workers[0].receipts.len(), 4);
}

#[test]
fn tick_start_maker_can_be_canceled_after_a_partial_fill_in_an_earlier_route() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        200,
    );
    let (operations, config, _) = validated_operations(&code, |_| {
        vec![Intent::PlaceMarket {
            code,
            side: Side::Buy,
            qty: 100,
        }]
    });
    let cancel = ValidatedOperation::Cancel {
        candidate_key: IntentCandidateKey::player(1),
        sealed_index: 1,
        account: AccountId(11),
        code,
        order_id: OrderId(100),
    };
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market,
            vec![maker],
            config,
        )])
        .unwrap();

    coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    let canceled = coordinator.apply_round(vec![cancel]).unwrap();

    assert!(matches!(
        canceled.facts[0].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Canceled {
            order_id: OrderId(100),
            remaining_qty: 100,
            ..
        })
    ));
    assert_eq!(canceled.receipts.len(), 1);
    let finish = coordinator.finish().unwrap();
    assert_eq!(finish.workers[0].receipts.len(), 3);
}

#[test]
fn equal_stock_local_indices_are_isolated_by_full_candidate_and_stock_identity() {
    let first_code = StockId(1);
    let second_code = StockId(0);
    let mut first_market = empty_market(&first_code);
    let mut second_market = empty_market(&second_code);
    let first_maker = add_resting(
        &mut first_market,
        &first_code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let second_maker = add_resting(
        &mut second_market,
        &second_code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let (operations, config) = validated_operations_for_stocks(
        &[first_code, second_code],
        vec![
            Intent::PlaceMarket {
                code: first_code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code: second_code,
                side: Side::Buy,
                qty: 100,
            },
        ],
    );
    let mut coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(vec![
        stock_input(first_market, vec![first_maker], config.clone()),
        stock_input(second_market, vec![second_maker], config),
    ])
    .unwrap();
    let first_key = operations[0].candidate_key().clone();
    let second_key = operations[1].candidate_key().clone();

    let round = coordinator.apply_round(operations).unwrap();

    assert_eq!(round.facts.len(), 2);
    assert_eq!(
        round
            .facts
            .iter()
            .map(|fact| fact.candidate_key().clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([first_key, second_key])
    );
    assert_eq!(round.trades.len(), 2);
    assert_eq!(round.trades[0].stock_local_trade_event_index, 0);
    assert_eq!(round.trades[1].stock_local_trade_event_index, 0);
    assert_ne!(round.trades[0].stock, round.trades[1].stock);
    assert_eq!(round.projections.len(), 2);
}

#[test]
fn unknown_stock_cancel_is_a_detached_typed_rejection_not_a_fatal_error() {
    let known = stock("600888");
    let unknown = stock("999999");
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            empty_market(&known),
            vec![],
            GameConfig::proposed_defaults(),
        )])
        .unwrap();
    let operation = cancel_operation(IntentCandidateKey::player(0), 0, AccountId(9), &unknown);

    let round = coordinator.apply_round(vec![operation]).unwrap();

    assert_eq!(round.facts.len(), 1);
    assert!(round.projections.is_empty());
    assert!(round.receipts.is_empty());
    assert!(matches!(
        round.facts[0].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Rejected {
            code,
            reason: ContinuousCancelRejection::UnknownStock,
            ..
        }) if code == &unknown
    ));
    let finish = coordinator.finish().unwrap();
    assert_eq!(finish.detached_facts.len(), 1);
    assert_eq!(finish.workers.len(), 1);
    assert!(finish.workers[0].cancel_facts.is_empty());
}

#[test]
fn reverse_candidate_keys_are_accepted_but_replay_keeps_private_boundary() {
    let code = stock("600888");
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            empty_market(&code),
            vec![],
            GameConfig::proposed_defaults(),
        )])
        .unwrap();
    let first = cancel_operation(IntentCandidateKey::plan_chain(1), 0, AccountId(1), &code);
    coordinator.apply_round(vec![first.clone()]).unwrap();

    let second = cancel_operation(IntentCandidateKey::player(0), 1, AccountId(1), &code);
    let round = coordinator.apply_round(vec![second]).unwrap();

    assert_eq!(round.facts.len(), 1);
    assert_eq!(round.facts[0].sealed_index(), 1);
    assert_eq!(coordinator.stocks[&code].cancel_facts.len(), 2);
    assert!(coordinator.apply_round(vec![first]).is_err());
    assert!(coordinator.finish().is_err());
}

#[test]
fn successful_cancel_cannot_hide_a_remaining_book_ledger_mismatch_at_finish() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let remaining = add_resting(
        &mut market,
        &code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let mut coordinator =
        IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
            market.clone(),
            vec![maker, remaining],
            GameConfig::proposed_defaults(),
        )])
        .unwrap();
    let mut projected = market;
    let round = coordinator
        .apply_round(vec![ValidatedOperation::Cancel {
            candidate_key: IntentCandidateKey::player(0),
            sealed_index: 0,
            account: AccountId(11),
            code,
            order_id: OrderId(100),
        }])
        .unwrap();
    assert!(matches!(
        round.facts[0].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Canceled {
            order_id: OrderId(100),
            ..
        })
    ));
    apply_projection(&mut projected, &round, &code);
    assert_eq!(projected.resting_order_count(), 1);
    coordinator
        .stocks
        .get_mut(&code)
        .unwrap()
        .market
        .cancel(OrderId(101))
        .unwrap();

    assert!(coordinator.finish().is_err());
}

#[test]
fn independent_stocks_accept_operations_without_a_global_sealed_order() {
    let first_code = StockId(1);
    let second_code = StockId(0);
    let config = GameConfig::proposed_defaults();
    let mut coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(vec![
        stock_input(empty_market(&first_code), vec![], config.clone()),
        stock_input(empty_market(&second_code), vec![], config),
    ])
    .unwrap();

    let later_identity =
        cancel_operation(IntentCandidateKey::player(1), 9, AccountId(1), &first_code);
    let earlier_identity =
        cancel_operation(IntentCandidateKey::player(0), 2, AccountId(2), &second_code);
    let first_round = coordinator
        .apply_round(vec![later_identity, earlier_identity])
        .unwrap();
    assert_eq!(first_round.facts.len(), 2);
    assert!(first_round.facts.iter().all(|fact| matches!(
        fact.outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Rejected {
            reason: ContinuousCancelRejection::OrderNotFound,
            ..
        })
    )));

    let next_round = coordinator
        .apply_round(vec![cancel_operation(
            IntentCandidateKey::player(2),
            3,
            AccountId(2),
            &second_code,
        )])
        .unwrap();
    assert_eq!(next_round.facts.len(), 1);
    assert_eq!(next_round.facts[0].sealed_index(), 3);

    let descending = coordinator
        .apply_round(vec![cancel_operation(
            IntentCandidateKey::player(3),
            1,
            AccountId(2),
            &second_code,
        )])
        .unwrap();
    assert_eq!(descending.facts[0].sealed_index(), 1);
    assert!(matches!(
        descending.facts[0].outcome(),
        ContinuousExecutionOutcome::Cancel(ContinuousCancelFact::Rejected {
            reason: ContinuousCancelRejection::OrderNotFound,
            ..
        })
    ));
    let following = coordinator
        .apply_round(vec![cancel_operation(
            IntentCandidateKey::player(4),
            4,
            AccountId(2),
            &second_code,
        )])
        .unwrap();
    assert_eq!(following.facts[0].sealed_index(), 4);
    assert!(coordinator
        .apply_round(vec![cancel_operation(
            IntentCandidateKey::player(5),
            1,
            AccountId(2),
            &second_code,
        )])
        .is_err());
}

#[test]
fn one_stock_worker_failure_invalidates_the_discardable_tick_coordinator() {
    let first_code = StockId(1);
    let second_code = StockId(0);
    let mut first_market = empty_market(&first_code);
    let mut second_market = empty_market(&second_code);
    let first_maker = add_resting(
        &mut first_market,
        &first_code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        200,
    );
    let second_maker = add_resting(
        &mut second_market,
        &second_code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let (operations, config) = validated_operations_for_stocks(
        &[first_code, second_code],
        vec![
            Intent::PlaceMarket {
                code: first_code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code: first_code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code: second_code,
                side: Side::Buy,
                qty: 100,
            },
        ],
    );
    let mut coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(vec![
        stock_input(first_market, vec![first_maker], config.clone()),
        stock_input(second_market, vec![second_maker], config),
    ])
    .unwrap();

    coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    coordinator
        .stocks
        .get_mut(&second_code)
        .unwrap()
        .next_trade_event_index = u64::MAX;

    assert!(coordinator
        .apply_round(vec![operations[1].clone(), operations[2].clone()])
        .is_err());

    assert!(coordinator.failed);
    assert!(coordinator
        .apply_round(vec![operations[1].clone(), operations[2].clone()])
        .is_err());
    assert!(coordinator.finish().is_err());
}

#[test]
fn two_stock_worker_errors_select_first_stock_under_reversed_delivery() {
    let first_code = StockId(0);
    let second_code = StockId(1);
    let mut first_market = empty_market(&first_code);
    let mut second_market = empty_market(&second_code);
    let first_maker = add_resting(
        &mut first_market,
        &first_code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let second_maker = add_resting(
        &mut second_market,
        &second_code,
        AccountId(12),
        OrderId(101),
        Side::Sell,
        100,
    );
    let (operations, config) = validated_operations_for_stocks(
        &[first_code, second_code],
        vec![
            Intent::PlaceMarket {
                code: first_code,
                side: Side::Buy,
                qty: 100,
            },
            Intent::PlaceMarket {
                code: second_code,
                side: Side::Buy,
                qty: 100,
            },
        ],
    );
    let mut coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(vec![
        stock_input(first_market, vec![first_maker], config.clone()),
        stock_input(second_market, vec![second_maker], config),
    ])
    .unwrap();
    coordinator
        .stocks
        .get_mut(&first_code)
        .unwrap()
        .next_trade_event_index = u64::MAX;
    coordinator.stocks.get_mut(&second_code).unwrap().ledger =
        crate::session::pipeline::private_stock_ledger::PrivateStockLedger::new(
            Vec::<Envelope>::new(),
        )
        .unwrap();

    let first_error = coordinator.stocks[&first_code]
        .clone()
        .apply_round(first_code, vec![operations[0].clone()])
        .err()
        .expect("first stock must fail after trade index overflow");
    let second_error = coordinator.stocks[&second_code]
        .clone()
        .apply_round(second_code, vec![operations[1].clone()])
        .err()
        .expect("second stock must fail with a missing envelope");
    assert_ne!(first_error, second_error);

    let perturbation = ExecutorPerturbation {
        account_shards: ExecutorPermutation::Canonical,
        stock_shards: ExecutorPermutation::Reverse,
        worker_results: ExecutorPermutation::Reverse,
        disable_merge: None,
    };
    let (result, records) =
        with_executor_perturbation(perturbation, || coordinator.apply_round(operations)).unwrap();
    assert_eq!(result.unwrap_err(), first_error);
    assert!(records.iter().any(|record| {
        record.boundary == ExecutorBoundary::ContinuousWorkerResults
            && record.identities == [second_code.0.to_string(), first_code.0.to_string()]
    }));
    assert!(records.iter().any(|record| {
        record.boundary == ExecutorBoundary::ContinuousStockShards
            && record.identities == [second_code.0.to_string(), first_code.0.to_string()]
    }));
    assert!(coordinator.failed);
    assert_eq!(coordinator.applied_operation_count, 0);
    assert!(coordinator.finish().is_err());
}

#[test]
fn consuming_finish_settles_all_route_receipts_and_detached_facts_exactly_once() {
    let mut setup = crate::session::npc_working_quote_tests::two_stock_quote_setup();
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    let mut game = GameSession::new(setup, 42).unwrap();
    let codes = game.state.markets.keys().cloned().collect::<Vec<_>>();
    let account = AccountId(1);
    let mut makers = Vec::new();
    let moment = crate::experience::ExperienceMoment {
        civil_date: game.civil_date(),
        market_minute: game.current_market_minute(),
        trading_day: u64::from(game.day()),
    };
    for (index, code) in codes.iter().enumerate() {
        game.fixture_account_mut(&account)
            .unwrap()
            .grant_position(*code, 100, Money::from_cents(1_000))
            .unwrap();
        game.state
            .retail_experience
            .get_mut(&account)
            .unwrap()
            .initialize_holding_dated(
                code,
                Some(Money::from_cents(1_000)),
                Money::from_cents(1_000),
                moment,
            )
            .unwrap();
        let order_id = OrderId(10_000 + u64::try_from(index).unwrap());
        makers.push(add_resting(
            game.fixture_market_mut(code).unwrap(),
            code,
            account,
            order_id,
            Side::Sell,
            100,
        ));
    }
    game.state.envelope_ledger =
        EnvelopeLedger::new(0, makers.iter().map(|maker| maker.envelope.clone())).unwrap();
    game.state.next_receipt_base = 0;
    let operations = validated_operations_in_session(
        &game,
        account,
        codes
            .iter()
            .map(|code| Intent::PlaceMarket {
                code: *code,
                side: Side::Buy,
                qty: 100,
            })
            .collect(),
    );
    let incoming_ids = operations
        .iter()
        .map(|operation| match operation {
            ValidatedOperation::Place(draft) => draft.order_id(),
            ValidatedOperation::Cancel { .. } => panic!("expected a place operation"),
        })
        .collect::<Vec<_>>();
    let inputs =
        crate::session::pipeline::continuous_matching_adapter::prepare_incremental_continuous_inputs(
            &game,
        )
        .unwrap();
    let mut coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(inputs).unwrap();

    let first_round = coordinator
        .apply_round(vec![operations[0].clone()])
        .unwrap();
    let second_round = coordinator
        .apply_round(vec![operations[1].clone()])
        .unwrap();
    assert_eq!(first_round.trades[0].stock_local_trade_event_index, 0);
    assert_eq!(second_round.trades[0].stock_local_trade_event_index, 0);
    assert_ne!(first_round.trades[0].stock, second_round.trades[0].stock);
    let unknown = stock("999999");
    coordinator
        .apply_round(vec![ValidatedOperation::Cancel {
            candidate_key: IntentCandidateKey::player(2),
            sealed_index: 2,
            account,
            code: unknown,
            order_id: OrderId(77),
        }])
        .unwrap();
    let finish = coordinator.finish().unwrap();
    let cash_before = game.state.accounts[&account].cash();
    let experience_before = game.state.retail_experience[&account].clone();
    let seq_before = game.state.seq;

    let output = crate::session::pipeline::session_execution_transaction::apply_incremental_session_execution_transaction(
        &mut game,
        finish,
        vec![],
    )
    .unwrap();

    assert_eq!(
        output
            .receipts
            .iter()
            .map(|receipt| receipt.index)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert!(output
        .receipts
        .iter()
        .all(|receipt| receipt.kind == ReceiptKind::Fill));
    assert_eq!(output.settlement.settlement.applied_receipts, 4);
    assert_eq!(output.settlement.settlement.applied_groups, 4);
    assert_eq!(game.state.envelope_ledger.iter().count(), 0);
    assert_eq!(game.state.envelope_ledger.terminal_count(), 4);
    assert_eq!(game.state.next_receipt_base, 4);
    assert!(codes
        .iter()
        .all(|code| game.state.markets[code].resting_order_count() == 0));

    let total_fees = output
        .receipts
        .iter()
        .map(|receipt| receipt.charged.total().unwrap())
        .fold(Money::ZERO, |sum, fee| sum.add(fee).unwrap());
    assert_eq!(
        game.state.accounts[&account].cash(),
        cash_before.sub(total_fees).unwrap()
    );
    for code in &codes {
        let position = &game.state.accounts[&account].positions()[code];
        assert_eq!(position.qty(), 100);
        assert_eq!(position.t1_locked(), 100);
    }
    let experience = &game.state.retail_experience[&account];
    assert_ne!(experience, &experience_before);
    for (index, code) in codes.iter().enumerate() {
        assert_eq!(
            experience.stocks[code].last_buy_order_id,
            Some(incoming_ids[index].0)
        );
        assert_eq!(
            experience.stocks[code].last_sell_order_id,
            Some(makers[index].envelope.key().order.0)
        );
    }

    assert_eq!(
        output
            .event_values()
            .iter()
            .filter(|event| matches!(
                event,
                Event::IntentRejected {
                    code: rejected,
                    reason: crate::RejectionReason::UnknownStock,
                    ..
                } if rejected == &unknown
            ))
            .count(),
        1
    );
    assert_eq!(
        output
            .event_values()
            .iter()
            .filter(|event| matches!(event, Event::Trade { .. }))
            .count(),
        2
    );
    assert_eq!(game.state.seq, seq_before + 3);
}

fn validated_operations(
    code: &StockId,
    build: impl FnOnce(u64) -> Vec<Intent>,
) -> (Vec<ValidatedOperation>, GameConfig, OrderId) {
    let account = AccountId(0);
    let game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    let plan = plan_tick(PhaseInput { session: &game }).unwrap();
    let first_order_id = OrderId(game.state.next_order_id);
    let candidates = build(game.state.next_order_id)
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
    (output.operations().to_vec(), config, first_order_id)
}

fn validated_operations_for_stocks(
    codes: &[StockId],
    intents: Vec<Intent>,
) -> (Vec<ValidatedOperation>, GameConfig) {
    let account = AccountId(0);
    let game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    let plan = plan_tick(PhaseInput { session: &game }).unwrap();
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
    let context = AccountValidationContext::new(codes.iter().cloned().map(|code| {
        (
            code,
            StockValidation::new(
                SecurityCategory::MainBoard,
                Money::from_cents(1_100),
                Money::from_cents(900),
                true,
            ),
        )
    }))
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

fn validated_sell_operations(code: &StockId) -> (Vec<ValidatedOperation>, GameConfig) {
    let account = AccountId(0);
    let mut game =
        GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
    game.fixture_account_mut(&account)
        .unwrap()
        .grant_position(*code, 200, Money::from_cents(1_000))
        .unwrap();
    let config = game.state.setup.config.clone();
    let operations = validated_operations_in_session(
        &game,
        account,
        vec![
            Intent::PlaceMarket {
                code: *code,
                side: Side::Sell,
                qty: 100,
            },
            Intent::PlaceMarket {
                code: *code,
                side: Side::Sell,
                qty: 100,
            },
        ],
    );
    (operations, config)
}

pub(in crate::session::pipeline) fn validated_operations_in_session(
    game: &GameSession,
    account: AccountId,
    intents: Vec<Intent>,
) -> Vec<ValidatedOperation> {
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
    let output = CandidateValidationInput::new_with_context(
        batch,
        plan.decision_resources().unwrap().clone(),
        plan.envelope_ledger().unwrap(),
        game.state.next_order_id,
        game.state.setup.config.clone(),
        crate::session::pipeline::account_validation_context::build_account_validation_context(
            game,
        )
        .unwrap(),
    )
    .unwrap()
    .validate()
    .unwrap();
    assert_eq!(output.rejected().count(), 0);
    output.operations().to_vec()
}

pub(in crate::session::pipeline) fn stock_input(
    market: Market,
    envelopes: Vec<ContinuousEnvelopeSnapshot>,
    config: GameConfig,
) -> ContinuousStockInput {
    ContinuousStockInput {
        policy: crate::session::pipeline::phase::PhasePolicy::new(TradingPhase::Continuous, 0, 0),
        market,
        envelopes,
        operations: vec![],
        config,
    }
}

fn cancel_operation(
    candidate_key: IntentCandidateKey,
    sealed_index: u64,
    account: AccountId,
    code: &StockId,
) -> ValidatedOperation {
    ValidatedOperation::Cancel {
        candidate_key,
        sealed_index,
        account,
        code: *code,
        order_id: OrderId(77),
    }
}

pub(in crate::session::pipeline) fn add_resting(
    market: &mut Market,
    code: &StockId,
    owner: AccountId,
    order_id: OrderId,
    side: Side,
    qty: u64,
) -> ContinuousEnvelopeSnapshot {
    let price = Money::from_cents(1_000);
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
    let audit = EnvelopeAudit {
        limit: price,
        remaining_qty: qty,
        filled_qty: 0,
        filled_value: Money::ZERO,
        nominal: FeeComponents::ZERO,
        charged: FeeComponents::ZERO,
    };
    let live = match side {
        Side::Buy => ResVec::new(
            crate::session::buy_order_reservation(
                &GameConfig::proposed_defaults(),
                price,
                qty,
                Money::ZERO,
            )
            .unwrap(),
            0,
        ),
        Side::Sell => ResVec::new(Money::ZERO, qty),
    };
    ContinuousEnvelopeSnapshot {
        envelope: Envelope::tick_start_existing(key, live.cash, live.shares, audit),
    }
}

pub(in crate::session::pipeline) fn empty_market(code: &StockId) -> Market {
    Market::new(*code, Money::from_cents(1_000), 0.10, Money::from_cents(1)).unwrap()
}

pub(in crate::session::pipeline) fn stock(value: &str) -> StockId {
    // session fixture 的目录 rank：quote_setup 单股 "600888"=0；
    // two_stock_quote_setup 追加 "600889"=1；"999999" 为目录外未知哨兵。
    // 不经 session 的 standalone 双代码测试请直接用 StockId(0/1) 保持相对次序。
    match value {
        "600888" => StockId(0),
        "600889" => StockId(1),
        "999999" => StockId(9),
        other => panic!("未登记的 fixture 代码 rank 映射: {other}"),
    }
}

#[test]
fn consuming_stock_finish_freezes_depth_before_day_end_and_emits_one_release() {
    let code = stock("600888");
    let mut market = empty_market(&code);
    let maker = add_resting(
        &mut market,
        &code,
        AccountId(11),
        OrderId(100),
        Side::Sell,
        100,
    );
    let coordinator = IncrementalContinuousStockCoordinator::from_post_expiry(vec![stock_input(
        market,
        vec![maker],
        GameConfig::proposed_defaults(),
    )])
    .unwrap();
    let finish = coordinator.finish_for_tick(true).unwrap();
    assert_eq!(finish.prices[&code].last, Money::from_cents(1_000));
    assert_eq!(
        finish.prices[&code].asks,
        vec![(Money::from_cents(1_000), 100)]
    );
    let worker = &finish.workers[0];
    assert_eq!(worker.market.resting_order_count(), 0);
    assert_eq!(worker.receipts.len(), 1);
    assert_eq!(worker.terminal_keys.len(), 1);
    assert_eq!(worker.receipts[0].envelope, worker.terminal_keys[0]);
    assert_eq!(worker.receipts[0].kind, ReceiptKind::Release);
    assert_eq!(worker.receipts[0].delta.live_after, ResVec::ZERO);
    assert!(matches!(
        worker.receipts[0].local_key.source(),
        crate::session::pipeline::ReceiptSource::DayEnd(0)
    ));
    assert!(finish.execution_facts.is_empty());
}
