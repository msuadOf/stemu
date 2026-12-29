//! 两种策略均从 GameSession 走正式 runtime，验证真实在簿资源、玩家成交和日终续跑。
mod common;

use std::collections::BTreeMap;

use engine::{
    AccountId, AccountKind, Event, FloatAllocation, GameSession, Intent, LimitPrice, Money,
    RejectionReason, SessionSetup, Side, StockId, StrategyMode, TradingPhase,
    WithinKindDistribution,
};

const PLAYER: AccountId = AccountId(0);
const STOCK: StockId = StockId(0);
const DAY: u64 = 48;

fn setup() -> SessionSetup {
    let mut s = common::flip_helpers::setup_1stock();
    s.config.strategy_mode = StrategyMode::Simple;
    s.config.price_cage_enabled = false;
    s.stocks[0].total_shares = 42_000_000;
    s.stocks[0].float_shares = 21_000_000;
    s.npcs.retail_count = 60;
    s.npcs.inst_count = 25;
    s.npcs.retail_cash_median = Money::from_cents(200_000_000);
    s.float_allocation = FloatAllocation::class_percentages(
        0.47,
        0.53,
        0.0,
        WithinKindDistribution::EqualPercentage,
    );
    s.ticks_per_day = DAY;
    s
}

fn cash_and_shares(game: &GameSession) -> (i128, u64) {
    let mut cash = 0;
    let mut shares = 0;
    for id in game.account_roster() {
        let account = game.account(id).unwrap();
        assert!(account.cash() >= Money::ZERO);
        cash += i128::from(account.cash().cents());
        if let Some(p) = account.position(&STOCK) {
            assert!(p.t1_locked() <= p.qty());
            shares += p.qty();
        }
    }
    (cash, shares)
}

fn player_limit(game: &mut GameSession, side: Side, cents: i64) {
    game.enqueue_player_intent(
        PLAYER,
        Intent::PlaceLimit {
            code: STOCK,
            side,
            price: LimitPrice::Fixed(Money::from_cents(cents)),
            qty: 100,
        },
    )
    .unwrap();
}

#[test]
fn simple_depth_is_backed_by_live_escrow_of_real_accounts() {
    let mut game = GameSession::new(setup(), 7).unwrap();
    // 前 10 拍开盘集合，随后 5 拍是 PreOpen。首个连续竞价截点才比较公开五档。
    for _ in 0..16 {
        game.step().unwrap();
    }
    assert_eq!(game.phase(), TradingPhase::Continuous);
    let mut bids = BTreeMap::new();
    let mut asks = BTreeMap::new();
    let mut reserved = BTreeMap::new();
    for envelope in game.runtime_derive_envelopes().unwrap() {
        let key = envelope.key();
        let audit = envelope.audit();
        let live = envelope.live();
        assert_eq!(key.stock, STOCK);
        assert!((900..=1100).contains(&audit.limit.cents()));
        let account = game.account(key.account).unwrap();
        assert!(matches!(
            account.kind(),
            AccountKind::Retail | AccountKind::Inst
        ));
        let entry = reserved.entry(key.account).or_insert((0i128, 0u64));
        match key.side {
            Side::Buy => {
                assert_eq!((audit.remaining_qty + audit.filled_qty) % 100, 0);
                assert!(live.cash >= audit.limit.mul_shares(audit.remaining_qty).unwrap());
                entry.0 += i128::from(live.cash.cents());
                *bids.entry(audit.limit).or_insert(0u64) += audit.remaining_qty;
            }
            Side::Sell => {
                assert_eq!(live.shares, audit.remaining_qty);
                entry.1 += live.shares;
                *asks.entry(audit.limit).or_insert(0u64) += audit.remaining_qty;
            }
        }
        assert!(entry.0 <= i128::from(account.cash().cents()));
        assert!(entry.1 <= account.sellable_qty(&STOCK));
    }
    assert!(bids.len() >= 5 && asks.len() >= 5);
    let snapshot = game.runtime_snapshot();
    let market = &snapshot.markets[&STOCK];
    assert_eq!(
        market.bids[..5],
        bids.into_iter().rev().take(5).collect::<Vec<_>>()
    );
    assert_eq!(
        market.asks[..5],
        asks.into_iter().take(5).collect::<Vec<_>>()
    );
}

#[test]
fn player_buys_from_simple_npc_and_cannot_resell_until_day_end() {
    let mut game = GameSession::new(setup(), 7).unwrap();
    let (cash, shares) = cash_and_shares(&game);
    assert_eq!(shares, 21_000_000);
    let mut traded = 0;
    for tick in 1..DAY {
        let phase = game.phase();
        match tick {
            18 => player_limit(&mut game, Side::Buy, 1100),
            19 => player_limit(&mut game, Side::Sell, 900),
            _ => {}
        }
        let events = game.step().unwrap();
        for event in &events {
            match event {
                Event::Trade {
                    maker,
                    taker,
                    qty,
                    price,
                    ..
                } => {
                    assert_ne!(maker, taker, "同户自成交");
                    assert!(phase == TradingPhase::Continuous || tick == 10);
                    assert!((900..=1100).contains(&price.cents()));
                    traded += qty;
                }
                Event::SettlementError { reason, .. } => panic!("结算失败 {reason}"),
                _ => {}
            }
        }
        if tick == 18 {
            let player = game.account(PLAYER).unwrap();
            assert_eq!(player.position(&STOCK).unwrap().t1_locked(), 100);
            assert_eq!(player.sellable_qty(&STOCK), 0);
        }
        if tick == 19 {
            assert!(events.iter().any(|event| matches!(
                event,
                Event::IntentRejected {
                    account: PLAYER,
                    reason: RejectionReason::InsufficientShares,
                    ..
                }
            )));
        }
    }
    // 在最终收盘撮合及日结归档前逐腿核对，避免将已清理的 NPC 交割单计作零费。
    let mut fees = 0;
    let mut confirmed = [0u64; 2];
    for id in game.account_roster() {
        if let Some(rows) = game.personal_trade_confirmations(id) {
            for row in rows {
                fees += i128::from(row.actual_fees.total().unwrap().cents());
                confirmed[usize::from(row.side == Side::Sell)] += row.quantity_shares;
            }
        }
    }
    assert!(traded >= 100 && fees > 0);
    assert_eq!(confirmed, [traded, traded]);
    assert_eq!(cash_and_shares(&game), (cash - fees, shares));
    game.step().unwrap();
    assert!(game.runtime_derive_envelopes().unwrap().is_empty());
    assert_eq!(game.account(PLAYER).unwrap().sellable_qty(&STOCK), 100);
}

#[test]
fn simple_closing_auction_and_restored_next_open_are_replayable() {
    let mut game = GameSession::new(setup(), 13).unwrap();
    for tick in 1..=DAY {
        let phase = game.phase();
        let events = game.step().unwrap();
        if phase == TradingPhase::PreOpen {
            assert!(!events.iter().any(|e| matches!(
                e,
                Event::OrderAccepted { .. } | Event::OrderCanceled { .. } | Event::Trade { .. }
            )));
        }
        if phase == TradingPhase::ClosingAuction && tick < DAY {
            assert!(!events
                .iter()
                .any(|e| matches!(e, Event::Trade { .. } | Event::OrderCanceled { .. })));
        }
        if tick == 10 || tick == DAY {
            assert!(events.iter().any(|event| matches!(event,
                Event::AuctionCompleted { phase: p, .. } if *p == phase
            )));
        }
    }
    game.end_civil_day().unwrap();
    let save = game.save().unwrap();
    assert_eq!(save.setup.config.strategy_mode, StrategyMode::Simple);
    assert!(save.runtime_state.live_envelopes.is_empty());
    let bytes = serde_json::to_vec(&save).unwrap();
    let mut restored = GameSession::restore(&serde_json::from_slice(&bytes).unwrap()).unwrap();
    for _ in 0..16 {
        assert_eq!(game.step().unwrap(), restored.step().unwrap());
    }
    assert_eq!(
        game.runtime_snapshot().markets,
        restored.runtime_snapshot().markets
    );
    assert_eq!(cash_and_shares(&game), cash_and_shares(&restored));
}

fn single_dealer() -> SessionSetup {
    let mut s = setup();
    s.npcs.inst_count = 1;
    s.npcs.retail_count = 0;
    s.float_allocation =
        FloatAllocation::class_percentages(0.0, 1.0, 0.0, WithinKindDistribution::EqualPercentage);
    s
}

#[test]
fn empty_cash_and_only_one_odd_lot_cannot_produce_synthetic_depth() {
    let mut s = single_dealer();
    s.npcs.retail_cash_median = Money::ZERO;
    s.stocks[0].float_shares = 73;
    s.config.price_cage_enabled = true;
    let mut game = GameSession::new(s, 19).unwrap();
    for _ in 0..17 {
        game.step().unwrap();
    }
    let book = &game.runtime_snapshot().markets[&STOCK];
    assert!(book.bids.is_empty());
    assert_eq!(book.asks, vec![(Money::from_cents(1001), 73)]);
    let live = game.runtime_derive_envelopes().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].live().shares, 73);
}

#[test]
fn player_fill_moves_the_ladder_without_churning_overlapping_orders() {
    let mut game = GameSession::new(single_dealer(), 31).unwrap();
    for _ in 0..16 {
        game.step().unwrap();
    }
    let prices = |game: &GameSession| {
        game.runtime_derive_envelopes()
            .unwrap()
            .into_iter()
            .map(|e| (e.audit().limit.cents(), e.key().clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let before = prices(&game);
    assert_eq!(before.len(), 22);
    player_limit(&mut game, Side::Buy, 1001);
    let fill = game.step().unwrap();
    assert!(fill
        .iter()
        .any(|e| matches!(e, Event::Trade { price, qty: 100, .. } if price.cents() == 1001)));
    let events = game.step().unwrap();
    assert!(events
        .iter()
        .any(|e| matches!(e, Event::OrderCanceled { .. })));
    let after = prices(&game);
    assert_eq!(after.len(), 22);
    assert_eq!(before[&999], after[&999]);
    assert_eq!(before[&1002], after[&1002]);
    assert!(!after.contains_key(&970) && !after.contains_key(&1001));
    assert!(after.contains_key(&1000) && after.contains_key(&1031));
}

#[test]
fn simple_restore_rejects_a_reactivated_real_attention_clock() {
    let game = GameSession::new(single_dealer(), 31).unwrap();
    let mut slot = game.save().unwrap();
    let state = slot.npc_attention.get_mut(&AccountId(1)).unwrap();
    assert_eq!(state.next_attention_candidate_tick, u64::MAX);
    state.next_attention_candidate_tick = 10;
    assert!(
        matches!(GameSession::restore(&slot), Err(engine::SessionError::InvalidSave(f)) if f.code == 2188)
    );
}
