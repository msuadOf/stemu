//! Trade 名册投影保留真实 AccountId，并对整批失败保持游标原子性。

use super::project_trade_events_for_roster;
use crate::runtime::{protocol::DeskTradeFact, Owner};
use crate::{AccountId, Event, Money, Side, StockId};

fn trade(maker: Owner, taker: Owner) -> DeskTradeFact {
    DeskTradeFact {
        stock: 1,
        price: 995,
        qty: 100,
        maker,
        taker,
        taker_side: Side::Sell,
        maker_fees_cents: 0,
        taker_fees_cents: 0,
        maker_fee_split: crate::fees::FeeComponents::ZERO,
        taker_fee_split: crate::fees::FeeComponents::ZERO,
        maker_order_serial: 1,
        taker_order_serial: 2,
    }
}

#[test]
fn sparse_account_ids_and_three_group_tail_preserve_exact_trade_fields() {
    let ids = [0, 99, 201, 400, 502, 699, 900].map(AccountId);
    let trades = [trade((0, 1), (1, 2)), trade((2, 0), (0, 0))];
    let mut seq = 41;
    let events = project_trade_events_for_roster(&trades, &ids, 3, &mut seq).unwrap();
    let fields = events
        .into_iter()
        .map(|event| match event {
            Event::Trade {
                seq,
                code,
                price,
                qty,
                maker,
                taker,
            } => (seq, code, price, qty, maker, taker),
            other => panic!("Trade 投影产生其他事件：{other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        fields,
        vec![
            (
                42,
                StockId(1),
                Money::from_cents(995),
                100,
                AccountId(99),
                AccountId(699)
            ),
            (
                43,
                StockId(1),
                Money::from_cents(995),
                100,
                AccountId(900),
                AccountId(0)
            ),
        ]
    );
    assert_eq!(seq, 43);
}

#[test]
fn invalid_owner_after_valid_trade_rejects_batch_without_advancing_seq() {
    let ids = [0, 99, 201, 400, 502, 699, 900].map(AccountId);
    // 非法 local 不能别名到下一组；未知 group 与尾组空位不能造账户。
    for invalid in [(0, 3), (3, 0), (2, 1)] {
        for bad_maker in [false, true] {
            let invalid_trade = if bad_maker {
                trade(invalid, (0, 0))
            } else {
                trade((0, 0), invalid)
            };
            let mut seq = 41;
            let result = project_trade_events_for_roster(
                &[trade((0, 1), (1, 2)), invalid_trade],
                &ids,
                3,
                &mut seq,
            );
            assert!(result.is_err(), "必须拒绝原始 Owner：{invalid:?}");
            assert_eq!(seq, 41, "后条失败不得消费前条事件序号");
        }
    }
}

#[test]
fn zero_group_width_and_sequence_overflow_are_explicit_and_atomic() {
    let ids = [AccountId(0), AccountId(99)];
    let mut seq = 41;
    assert!(project_trade_events_for_roster(&[trade((0, 1), (0, 0))], &ids, 0, &mut seq).is_err());
    assert_eq!(seq, 41);
    seq = u64::MAX - 1;
    assert!(project_trade_events_for_roster(
        &[trade((0, 1), (0, 0)), trade((0, 1), (0, 0))],
        &ids,
        2,
        &mut seq,
    )
    .is_err());
    assert_eq!(seq, u64::MAX - 1);
}

#[test]
fn empty_success_does_not_consume_sequence() {
    let mut seq = 41;
    assert!(
        project_trade_events_for_roster(&[], &[AccountId(0)], 1, &mut seq)
            .unwrap()
            .is_empty()
    );
    assert_eq!(seq, 41);
}

#[cfg(libos_native)]
#[test]
fn reversed_drain_reports_keep_events_and_personal_receipt_ids() {
    use crate::runtime::protocol::DeskAuctionFact;
    let project = |order: [u16; 2]| {
        let setup = crate::runtime::bridge_tests::setup_fixture();
        let mut session = crate::GameSession::new(setup, 42).unwrap();
        let mut driver = super::RuntimeDriver::from_session_grouped(&mut session, 2).unwrap();
        let reports = order.map(|stock| {
            let mut auctions = Vec::new();
            let mut trades = Vec::new();
            for (offset, completed) in [(9, false), (3, true)] {
                let price = 1000 + 100 * i64::from(stock) + offset;
                auctions.push(DeskAuctionFact {
                    opening_book: None,
                    stock,
                    tick: 60,
                    phase: crate::TradingPhase::ClosingAuction,
                    indicative_price: Some(price),
                    matched_volume: 100,
                    completed,
                    imbalance: 0,
                });
                trades.push(DeskTradeFact {
                    stock,
                    price,
                    ..trade((0, 0), (1, 0))
                });
            }
            (
                stock,
                crate::runtime::world::DrainedMarketFacts {
                    auction: auctions,
                    trades,
                },
            )
        });
        driver
            .world
            .install_drained_market_facts(Vec::from(reports));
        let receipts = driver.collect_drained_events(session.civil_date()).unwrap();
        let events = driver.take_drained_auction_events();
        assert_eq!(events.len(), 8);
        assert_eq!(receipts.len(), 8);
        for (i, price) in [1009, 1003, 1109, 1103].into_iter().enumerate() {
            let stock = StockId((i / 2) as u32);
            let Event::Trade {
                seq,
                code,
                price: actual,
                ..
            } = &events[i]
            else {
                panic!("expected trade")
            };
            assert_eq!((*code, actual.cents()), (stock, price));
            for leg in 0..2 {
                let confirmation = &receipts[2 * i + leg].confirmation;
                assert_eq!(
                    (
                        confirmation.stock,
                        confirmation.price_cents,
                        confirmation.receipt_id
                    ),
                    (stock, price, seq * 2 + leg as u64)
                );
            }
            let (code, value) = match &events[i + 4] {
                Event::AuctionTick {
                    code,
                    indicative_price,
                    ..
                } if i % 2 == 0 => (code, indicative_price),
                Event::AuctionCompleted {
                    code,
                    clearing_price,
                    ..
                } if i % 2 == 1 => (code, clearing_price),
                event => panic!("unexpected auction event {event:?}"),
            };
            assert_eq!((*code, value.unwrap().cents()), (stock, price));
        }
        (
            events,
            receipts
                .into_iter()
                .map(|r| (r.account, r.confirmation))
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(project([0, 1]), project([1, 0]));
}

#[cfg(all(libos_native, feature = "simulation-diagnostics"))]
#[test]
fn reversed_round_reports_keep_causal_facts_in_stock_then_desk_order() {
    use crate::runtime::coordinator::{converge_round, RoundOutcome};
    use crate::runtime::diagnostics::{DeskCausalFact, DeskCausalKind, DeskQuote};
    use crate::runtime::protocol::{DeskReport, UpMsg};
    use crate::runtime::retail_lifecycle::BatchContext;
    use std::sync::{mpsc, Arc};

    let fact = |stock, depth| DeskCausalFact {
        context: BatchContext::Tick {
            tick: 0,
            round: 0,
            stock,
        },
        kind: DeskCausalKind::Quote(DeskQuote {
            bid_cents: Some(1000),
            bid_depth: depth,
            ask_cents: None,
            ask_depth: 0,
        }),
    };
    let expected = vec![fact(0, 9), fact(0, 3), fact(1, 9), fact(1, 3)];
    for order in [[0, 1], [1, 0]] {
        let mut session =
            crate::GameSession::new(crate::runtime::bridge_tests::setup_fixture(), 42).unwrap();
        let driver = super::RuntimeDriver::from_session_grouped(&mut session, 2).unwrap();

        let (tx, rx) = mpsc::channel();
        for stock in order {
            let report = DeskReport {
                stock,
                tick: 0,
                round: 0,
                resting_count: 0,
                entities_out: 0,
                receipts_out: 0,
                committed_hash: 0,
                fills_out: 0,
                last_price: 1000,
                day_high: 1000,
                day_low: 1000,
                volume_today: 0,
                trade_count: 0,
                fee_sink: 0,
                view: Arc::new(driver.world.public_views()[usize::from(stock)].clone()),
                trades: vec![],
                retail: vec![],
                lifecycle: vec![],
                receipts_out_list: vec![],
                auction: vec![],
                resting_orders: Arc::default(),
                next_serial: 0,
                causal: vec![fact(stock, 9), fact(stock, 3)],
            };
            tx.send(UpMsg::DeskReport(report)).unwrap();
        }
        let RoundOutcome::Converged(evidence) =
            converge_round(&rx, 0, 2, 0, 0, &Default::default())
        else {
            panic!("expected both desk reports to converge");
        };
        assert_eq!(evidence.desk_causal, expected);
        let delta = session
            .prepare_runtime_causal_facts(&driver, evidence.desk_causal)
            .unwrap();
        session.publish_runtime_causal(delta);
        let published = session
            .causal_facts()
            .iter()
            .map(|f| {
                let crate::diagnostics::causal::CausalFactKind::Quote(q) = &f.kind else {
                    panic!("expected quote")
                };
                (f.sequence, q.code.0, q.bid_depth)
            })
            .collect::<Vec<_>>();
        assert_eq!(published, [(0, 0, 9), (1, 0, 3), (2, 1, 9), (3, 1, 3)]);
    }
}
