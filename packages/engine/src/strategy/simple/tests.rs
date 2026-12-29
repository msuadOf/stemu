use super::*;

fn market() -> Market {
    Market {
        price: 1000,
        lower: 900,
        upper: 1100,
        max_buy: 1100,
        min_sell: 900,
        bid: Some(999),
        ask: Some(1001),
        phase: TradingPhase::Continuous,
    }
}

#[test]
fn dense_near_sparse_far_and_clipped_at_both_limits() {
    let m = market();
    let p = ladder(m);
    for side in [Side::Buy, Side::Sell] {
        let distances: Vec<_> = p
            .iter()
            .filter(|q| q.side == side)
            .map(|q| q.price.abs_diff(m.price))
            .collect();
        assert_eq!(&distances[..5], &[1, 2, 3, 4, 5]);
        assert!(distances[5..].windows(2).all(|d| d[1] - d[0] > 1));
    }
    for price in [900, 1100] {
        let p = ladder(Market { price, ..m });
        assert!(!p.is_empty());
        assert!(p
            .iter()
            .all(|q| (900..=1100).contains(&q.price) && q.price != price));
    }
    let p = ladder(Market {
        max_buy: 997,
        min_sell: 1003,
        ..m
    });
    assert!(p.iter().all(|q| q.price.abs_diff(1000) >= 3));
}

#[test]
fn projection_excludes_player_and_keeps_live_quotes_by_identity() {
    let roster = Roster::new([AccountKind::Player, AccountKind::Inst, AccountKind::Retail]);
    let orders = roster.targets(market(), 7, 1, 0, |_| Some(100));
    assert!(orders.iter().all(|(id, _)| *id != 0));
    let bids: Vec<_> = orders
        .iter()
        .filter(|(id, _)| *id == 1)
        .map(|(_, q)| *q)
        .collect();
    let mut live: Vec<_> = bids
        .iter()
        .enumerate()
        .map(|(i, q)| (i as u64, q.side, q.price))
        .collect();
    let (cancel, new) = diff(&bids, &live, TradingPhase::Continuous);
    assert!(cancel.is_empty() && new.is_empty());
    let removed = live.remove(0);
    let (_, new) = diff(&bids, &live, TradingPhase::Continuous);
    assert_eq!(new, vec![bids[0]]);
    live.push((removed.0, Side::Sell, 998));
    let (cancel, new) = diff(&bids, &live, TradingPhase::Continuous);
    assert_eq!(cancel, vec![removed.0]);
    assert!(new.is_empty(), "撤单确认前不能跨过本人反向单");
}

#[test]
fn retain_overlap_across_moves_and_obey_phase_windows() {
    let m = market();
    let live: Vec<_> = ladder(m)
        .iter()
        .enumerate()
        .map(|(i, q)| (i as u64, q.side, q.price))
        .collect();
    let wanted = ladder(Market { price: 1001, ..m });
    let (cancel, add) = diff(&wanted, &live, m.phase);
    assert!(!cancel.is_empty() && cancel.len() < live.len());
    assert!(add.iter().any(|q| q.price == 1000 && q.side == Side::Buy));
    for phase in [
        TradingPhase::ClosingAuction,
        TradingPhase::CallAuction,
        TradingPhase::PreOpen,
    ] {
        assert!(diff(&[], &live, phase).0.is_empty());
    }
    assert!(Roster::new([AccountKind::Inst])
        .targets(
            Market {
                phase: TradingPhase::PreOpen,
                ..m
            },
            7,
            1,
            0,
            |_| Some(100)
        )
        .is_empty());
}

#[test]
fn first_entry_waits_for_a_discount_while_inventory_can_trade_both_ways() {
    let m = market();
    let buy = Quote {
        side: Side::Buy,
        price: 1001,
        qty: 200,
    };
    let sell = Quote {
        side: Side::Sell,
        price: 999,
        qty: 200,
    };
    assert_eq!(retail_order(m, buy.side, buy.qty, 0).unwrap().price, 999);
    assert_eq!(retail_order(m, buy.side, buy.qty, 100), Some(buy));
    assert_eq!(retail_order(m, sell.side, sell.qty, 100), Some(sell));
    assert!(retail_order(m, sell.side, sell.qty, 0).is_none());
    assert!(retail_order(Market { bid: None, ..m }, buy.side, buy.qty, 0).is_none());
    let auction = Market {
        phase: TradingPhase::CallAuction,
        bid: None,
        ..m
    };
    assert_eq!(
        retail_order(auction, buy.side, buy.qty, 0).unwrap().price,
        999
    );
    assert!(retail_order(
        Market {
            price: m.lower,
            ..auction
        },
        buy.side,
        buy.qty,
        0
    )
    .is_none());
}

#[test]
fn queued_entry_needs_only_a_legal_bid_even_when_offer_is_missing_or_outside_cage() {
    let roster = Roster::new([AccountKind::Retail]);
    for m in [
        Market {
            ask: None,
            ..market()
        },
        Market {
            max_buy: 999,
            ..market()
        },
    ] {
        let orders: Vec<_> = (1..=64)
            .flat_map(|tick| roster.targets(m, 7, tick, 0, |_| Some(0)))
            .map(|(_, q)| q)
            .collect();
        assert!(!orders.is_empty());
        assert!(orders.iter().all(|q| q.side == Side::Buy && q.price == 999));
    }
}
