//! 在同一个已提交版本上对照进程内观察与远端投影，不依赖多次推进的调度顺序。
use super::*;
use crate::session::protocol::ProtocolSession;

#[test]
fn local_observation_borrows_the_frozen_account_and_market() {
    let setup = crate::session::npc_working_quote_tests::quote_setup(0);
    let mut session = ProtocolSession::new(setup, 73).unwrap();
    let frame = session.step_frame().unwrap();
    let committed = session.game().public_runtime_state().unwrap();
    let batch = committed
        .native_batch(vec![Arc::clone(&frame)], None)
        .unwrap();
    assert!(Arc::ptr_eq(&frame, &batch.frames[0]));
    let observed = batch.runtime.account();
    assert!(
        std::ptr::eq(observed, &committed.accounts[&AccountId(0)]),
        "进程内观察不应再为交付克隆玩家账户"
    );
}

#[test]
fn a_failed_projection_does_not_consume_the_shared_publication_cursor() {
    let setup = crate::session::npc_working_quote_tests::quote_setup(0);
    let mut session = ProtocolSession::new(setup, 76).unwrap();
    assert!(session.published_player_runtime().is_none());
    let first = session.step_frame().unwrap();
    let published = session.tick_batch(vec![Arc::clone(&first)]).unwrap();
    assert_eq!(
        session.published_player_runtime().unwrap().tick(),
        first.tick
    );
    let second = session.step_frame().unwrap();
    let third = session.step_frame().unwrap();
    for invalid in [
        vec![],
        vec![first],
        vec![Arc::clone(&second)],
        vec![Arc::clone(&third)],
    ] {
        assert!(session.freeze_native_frames(invalid.clone()).is_err());
        assert!(session.tick_batch(invalid).is_err());
    }
    assert_eq!(
        session.published_player_runtime().unwrap().tick(),
        published.frames[0].tick
    );
    let local = session.freeze_native_frames(vec![second, third]).unwrap();
    assert_eq!(
        local.frames[0].seq_from,
        published.runtime_delta.unwrap().seq_to
    );
    assert_eq!(local.runtime.tick(), local.frames[1].tick);
    assert_eq!(local.runtime.seq(), local.frames[1].seq_to);
    let fourth = session.step_frame().unwrap();
    let wire = session.tick_batch(vec![fourth]).unwrap();
    assert_eq!(wire.runtime_delta.unwrap().seq_from, local.runtime.seq());
}

fn order(side: Side, price: i64, qty: u64) -> crate::Intent {
    crate::Intent::PlaceLimit {
        code: crate::StockId(0),
        side,
        price: crate::strategy::LimitPrice::Fixed(crate::Money::from_cents(price)),
        qty,
    }
}

#[test]
fn native_and_delta_consume_the_same_fills_fees_rejections_and_working_orders() {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    let mut session = ProtocolSession::new(setup, 62).unwrap();
    let (player, seller, stock) = (AccountId(0), AccountId(1), crate::StockId(0));
    let cash = session.snapshot().accounts[&player].cash;
    let holding = crate::account::Position::from_restored_parts(1_000, 0, 1_000_000, 0);
    let game = session.game_mut();
    game.fixture_account_mut(&seller)
        .unwrap()
        .fixture_set_positions(BTreeMap::from([(stock, holding)]));
    game.runtime_hold_experience_init(&seller, &stock, 1_000, 1_000)
        .unwrap();
    game.seed_order_for_test(seller, order(Side::Sell, 1_000, 100), &mut Vec::new());

    // 买单部分成交后保留在途余量；同日卖出刚买到的股票应收到拒绝。
    session
        .enqueue_player_intent(player, order(Side::Buy, 1_000, 200))
        .unwrap();
    let fill = session.step_frame().unwrap();
    session
        .enqueue_player_intent(player, order(Side::Sell, 1_010, 100))
        .unwrap();
    let rejected = session.step_frame().unwrap();
    let committed = session.game().public_runtime_state().unwrap();
    let frames = vec![fill, rejected];
    let local = committed.native_batch(frames.clone(), None).unwrap();
    let wire = committed.tick_batch_delta(frames, None).unwrap();
    assert_eq!(local.frames, wire.frames);
    assert!(local.frames[0].events().any(|event|
        matches!(event, crate::Event::Trade { qty: 100, maker, taker, .. } if (*maker,*taker) == (seller, player))));
    assert!(local.frames[1]
        .events()
        .any(|event| matches!(event, crate::Event::IntentRejected { .. })));
    let delta = wire.runtime_delta.unwrap();
    assert_eq!(local.runtime.account(), &delta.accounts[&player]);
    assert_eq!(local.runtime.phase(), delta.phase);
    assert_eq!(local.runtime.mirror_origin(), delta.mirror_origin);
    assert_eq!(local.runtime.working_orders().len(), 1);
    let resting = local.runtime.working_orders().first_key_value().unwrap().1;
    assert_eq!(resting.remaining_qty, 100);
    assert_eq!(delta.working_orders.upserts, [resting.clone()]);
    assert!(std::ptr::eq(
        resting,
        &committed.working_orders[&resting.id]
    ));
    let trades = session.personal_trade_confirmations_page(player, None);
    assert_eq!(trades.len(), 1);
    let fees = trades[0].actual_fees.total().unwrap().cents();
    assert!(fees > 0);
    assert_eq!(
        local.runtime.account().cash.cents(),
        cash.cents() - trades[0].gross_cents - fees
    );
    assert_eq!(local.runtime.account().positions[&stock].t1_locked, 100);

    // 同一份新增、撤销按增量重放后，结果与下一份共享读视图一致，旧版仍不可变。
    session
        .enqueue_player_intent(
            player,
            crate::Intent::Cancel {
                code: stock,
                id: crate::OrderId(resting.id),
            },
        )
        .unwrap();
    let cancelled = vec![session.step_frame().unwrap()];
    let next = session.game().public_runtime_state().unwrap();
    let delta = next
        .tick_batch_delta(cancelled.clone(), Some(&committed))
        .unwrap()
        .runtime_delta
        .unwrap();
    let shared = next.native_batch(cancelled, Some(&committed)).unwrap();
    assert_eq!(delta.working_orders.removed, [resting.id]);
    assert!(shared.runtime.working_orders().is_empty());
    assert_eq!(local.runtime.working_orders().len(), 1);
    assert_eq!(shared.runtime.account(), &delta.accounts[&player]);
}
