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
    let p = ladder(m, 7);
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
        let p = ladder(Market { price, ..m }, 7);
        assert!(!p.is_empty());
        assert!(p
            .iter()
            .all(|q| (900..=1100).contains(&q.price) && q.price != price));
    }
    let p = ladder(
        Market {
            max_buy: 997,
            min_sell: 1003,
            ..m
        },
        7,
    );
    assert!(p.iter().all(|q| q.price.abs_diff(1000) >= 3));
}

#[test]
fn projection_excludes_player_and_keeps_live_quotes_by_identity() {
    let roster = Roster::new([AccountKind::Player, AccountKind::Inst, AccountKind::Retail]);
    let orders = roster.targets(market(), 7, 1, 0, |_| Some(100), |_, _| true);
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
    let live: Vec<_> = ladder(m, 7)
        .iter()
        .enumerate()
        .map(|(i, q)| (i as u64, q.side, q.price))
        .collect();
    let wanted = ladder(Market { price: 1001, ..m }, 7);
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
            |_| Some(100),
            |_, _| true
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
            .flat_map(|tick| roster.targets(m, 7, tick, 0, |_| Some(0), |_, _| true))
            .map(|(_, q)| q)
            .collect();
        assert!(!orders.is_empty());
        assert!(orders.iter().all(|q| q.side == Side::Buy && q.price == 999));
    }
}

#[test]
fn owners_are_dedicated_to_stock_even_when_each_desk_sees_only_its_owner() {
    use AccountKind::*;
    let roster = Roster::new([Player, Retail, Retail, Inst, Inst]);
    for stock in 0..2 {
        let mut both = std::collections::BTreeSet::new();
        for tick in 1..=160 {
            let all = roster.targets(market(), 73, tick, stock, |_| Some(300000), |_, _| true);
            let mut reconstructed = Vec::new();
            for index in [3 + stock as usize, 1 + stock as usize] {
                reconstructed.extend(roster.targets(
                    market(),
                    73,
                    tick,
                    stock,
                    |i| (i == index).then_some(300000),
                    |_, _| true,
                ));
            }
            assert_eq!(all, reconstructed);
            both.extend(all.iter().map(|(i, _)| *i));
        }
        assert_eq!(
            both.into_iter().collect::<Vec<_>>(),
            [1 + stock as usize, 3 + stock as usize]
        );
    }
}

#[test]
fn seed_varies_the_mean_centered_ladder_without_repricing_live_queue() {
    let r = Roster::new([AccountKind::Inst, AccountKind::Retail]);
    let opening = Market {
        phase: TradingPhase::CallAuction,
        ..market()
    };
    let bids = |seed| {
        r.targets(opening, seed, 1, 0, |_| Some(200000), |_, _| true)
            .into_iter()
            .filter(|(i, q)| *i == 0 && q.side == Side::Buy && q.price == 999)
            .map(|(_, q)| q.qty)
            .next()
            .unwrap()
    };
    let samples: Vec<_> = (1..=512).map(bids).collect();
    assert_eq!(bids(1), bids(1));
    assert!(samples
        .iter()
        .all(|n| n % 100 == 0 && (11000..=15000).contains(n)));
    assert!(samples.iter().min() < samples.iter().max());
    assert!((12800..=13200).contains(&(samples.iter().sum::<u64>() / 512)));
}

#[test]
fn two_sided_book_never_crosses_self_and_can_trade_both_ways_at_two_speeds() {
    let r = Roster::new([AccountKind::Inst, AccountKind::Retail]);
    let mut active = [[0; 2]; 3];
    let mut passive = [0; 2];
    for tick in 1..=8192 {
        let out = r.targets(market(), 9, tick, 0, |_| Some(200000), |_, _| true);
        for (id, q) in &out {
            let s = usize::from(q.side == Side::Sell);
            assert!(market().legal(q.side, q.price) && q.qty > 0 && q.qty % 100 == 0);
            if *id == 1 {
                assert!(q.qty <= 800);
            }
            if (s == 0 && q.price >= 1001) || (s == 1 && q.price <= 999) {
                active[if *id == 1 {
                    2
                } else {
                    usize::from(q.qty >= 5000)
                }][s] += 1;
            } else if *id == 1 {
                passive[s] += 1;
            }
            if s == 0 {
                assert!(!out.iter().any(|(other, sell)| other == id
                    && sell.side == Side::Sell
                    && q.price >= sell.price));
            }
        }
    }
    assert!(active.iter().flatten().all(|n| *n > 0), "{active:?}");
    assert!(active[1].iter().sum::<i32>() < active[0].iter().sum::<i32>());
    assert!(passive.iter().all(|n| *n > 0));
}

#[test]
fn unconfirmed_cancels_and_same_batch_orders_cannot_trade_with_self() {
    let buy = Quote {
        side: Side::Buy,
        price: 1004,
        qty: 8000,
    };
    let sell = Quote {
        side: Side::Sell,
        price: 1004,
        qty: 500,
    };
    let (cancel, add) = diff(
        &[buy, sell],
        &[(9, Side::Sell, 1001)],
        TradingPhase::Continuous,
    );
    assert_eq!(cancel, [9]);
    assert_eq!(add, [sell]);
    assert_eq!(diff(&[buy, sell], &[], TradingPhase::Continuous).1, [buy]);
}

#[test]
fn passive_only_keeps_the_full_ladder_and_the_same_retail_noise() {
    let full = Roster::new([AccountKind::Inst, AccountKind::Retail]);
    let passive = Roster::new([AccountKind::Inst, AccountKind::Retail]).passive_only(true);
    for tick in 1..256 {
        let a = full.targets(market(), 9, tick, 0, |_| Some(200000), |_, _| true);
        let b = passive.targets(market(), 9, tick, 0, |_| Some(200000), |_, _| true);
        assert_eq!(b.iter().filter(|(i, _)| *i == 0).count(), 22);
        assert!(a
            .iter()
            .filter(|(i, _)| *i == 1)
            .eq(b.iter().filter(|(i, _)| *i == 1)));
    }
}

#[test]
fn unfunded_plans_do_not_cancel_the_opposite_ladder() {
    let r = Roster::new([AccountKind::Inst]);
    for tick in 1..500 {
        let quotes = r.targets(market(), 19, tick, 0, |_| Some(0), |_, _| false);
        assert_eq!(quotes.len(), 22);
    }
}
#[test]
fn noise_splits_a_short_demand_across_taker_and_passive_prices() {
    let m = market();
    let mut directions = [0; 2];
    for tick in (2..500).step_by(2) {
        let first = noise(m, 71, tick, 500000);
        let second = noise(m, 71, tick + 1, 500000);
        let side = first[0].side;
        directions[usize::from(side == Side::Sell)] += 1;
        assert!(first.iter().chain(&second).all(|q| q.side == side));
        assert!(first.iter().any(|q| q.price.abs_diff(m.price) > 1));
    }
    assert!(directions.iter().all(|&n| n > 0));
}

#[test]
fn pulse_and_its_pre_cancel_share_a_price_relative_budget() {
    for (price, reach) in [(285, 1), (1000, 3), (2735, 6)] {
        let m = Market {
            price,
            lower: price - 40,
            upper: price + 40,
            min_sell: price - 40,
            max_buy: price + 40,
            bid: Some(price - 1),
            ask: Some(price + 1),
            ..market()
        };
        for side in [Side::Buy, Side::Sell] {
            let t = (2..10000)
                .find(|&t| {
                    matches!(execution(19, t), Some((s, _, 6)) if s == side)
                        && execution(19, t - 1).is_none()
                })
                .unwrap();
            let sign = if side == Side::Buy { 1 } else { -1 };
            let before = institution(m, 19, t - 1, false, |_, _| true);
            assert!(before
                .iter()
                .all(|q| q.side == side || (q.price - price) * sign > reach));
            assert!(before.iter().any(|q| q.side != side
                && (q.price - price) * sign == if reach == 6 { 8 } else { reach + 1 }));
            let now = institution(m, 19, t, false, |_, _| true);
            assert_eq!(now[0].price, price + sign * reach);
            assert_eq!(now[0].side, side);
            assert!(now[0].qty >= 5000);
        }
    }
}
