use super::*;

fn b2_session(start: &str) -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso(start).unwrap();
    setup.ticks_per_day = 3;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    setup.stocks[0].float_shares = 1_000;
    GameSession::new(setup, 71).unwrap()
}

/// 一笔成交（NPC 卖 1000×100、玩家买 1005）→ 两条 receipt。
fn execute_buy(session: &mut GameSession) -> crate::Event {
    let code = crate::StockId(0);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(1),
        crate::Intent::PlaceLimit {
            code,
            side: crate::orderbook::Side::Sell,
            price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
            qty: 100,
        },
        &mut events,
    );
    session
        .enqueue_player_intent(
            AccountId(0),
            crate::Intent::PlaceLimit {
                code,
                side: crate::orderbook::Side::Buy,
                price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1005)),
                qty: 100,
            },
        )
        .unwrap();
    let step_events = session.step().expect("首步成交");
    step_events
        .into_iter()
        .find(|e| matches!(e, crate::Event::Trade { .. }))
        .expect("首步必须成交")
}

#[test]
fn archive_growth_evicts_only_settled_npc_receipts() {
    let mut game = b2_session("2030-01-02");
    execute_buy(&mut game);
    let watermark = game.receipt_watermark();
    let player = game.personal_trade_confirmations(AccountId(0));
    let npc = game.personal_trade_confirmations(AccountId(1)).unwrap();
    let mut next = npc[0].clone();
    next.civil_date = crate::CivilDate::from_iso("2030-01-03").unwrap();
    next.receipt_id += 2;
    game.state
        .personal_trade_confirmations
        .get_mut(&AccountId(1))
        .unwrap()
        .push(next.clone());
    game.release_archived_npc_receipts(npc[0].civil_date);
    assert_eq!(game.personal_trade_confirmations(AccountId(0)), player);
    assert_eq!(
        game.personal_trade_confirmations(AccountId(1)).unwrap(),
        vec![next.clone()]
    );
    assert_eq!(game.receipt_watermark(), watermark);
    game.release_archived_npc_receipts(next.civil_date);
    assert!(game.personal_trade_confirmations(AccountId(1)).is_none());
}

#[test]
fn trade_produces_two_leg_receipts_with_derived_ids_and_fee_splits() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let trade = match execute_buy(&mut session) {
        crate::Event::Trade { seq, .. } => seq,
        _ => unreachable!(),
    };
    let seller = session
        .personal_trade_confirmations(AccountId(1))
        .expect("卖腿 receipt 归卖方");
    let buyer = session
        .personal_trade_confirmations(AccountId(0))
        .expect("买腿 receipt 归买方");
    assert_eq!(seller.len(), 1, "卖腿恰一条");
    assert_eq!(buyer.len(), 1, "买腿恰一条");
    // receipt_id = trade_seq*2 + leg（0=卖/maker、1=买/taker）。
    assert_eq!(seller[0].receipt_id, trade * 2);
    assert_eq!(buyer[0].receipt_id, trade * 2 + 1);
    assert_eq!(seller[0].side, crate::orderbook::Side::Sell);
    assert_eq!(buyer[0].side, crate::orderbook::Side::Buy);
    assert_eq!(seller[0].stock, crate::StockId(0));
    assert_eq!(seller[0].quantity_shares, 100);
    assert_eq!(seller[0].gross_cents, 100_000);
    assert_eq!(buyer[0].gross_cents, 100_000);
    // 费用三分项=DeskTradeFact split（件 3 手算 oracle：卖{500,50,1}、
    // 买{500,0,1}——maker 价 1000×100）。
    assert_eq!(seller[0].actual_fees.commission.cents(), 500);
    assert_eq!(seller[0].actual_fees.stamp_tax.cents(), 50);
    assert_eq!(seller[0].actual_fees.transfer_fee.cents(), 1);
    assert_eq!(buyer[0].actual_fees.commission.cents(), 500);
    assert_eq!(buyer[0].actual_fees.stamp_tax.cents(), 0);
    assert_eq!(buyer[0].actual_fees.transfer_fee.cents(), 1);
    assert_eq!(
        seller[0].civil_date,
        crate::CivilDate::from_iso("2030-01-02").unwrap()
    );
    // watermark 推进（as_of 默认上界>一切已发 receipt_id）。
    assert!(
        session.receipt_watermark() > trade * 2 + 1,
        "watermark 必须超过最大已发 receipt_id"
    );
}

/// B2 补面基线：交割单游标分页（对照 18725d07 personal_trade_confirmations_page
/// ——降序、排他游标、100 条页上限）。多笔成交用多账户下单造出同账户多条 receipt。
#[test]
fn confirmations_page_orders_descending_and_honors_exclusive_cursor() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    execute_buy(&mut session);
    // 买方账户第一条 receipt（trade_seq*2+1）。
    let first = session.personal_trade_confirmations_page(AccountId(0), None);
    assert_eq!(first.len(), 1, "无游标=最新页");
    let first_id = first[0].receipt_id;
    // 第二笔成交（NPC 再卖、玩家再买）→ 买方第二条 receipt。
    execute_buy(&mut session);
    let page = session.personal_trade_confirmations_page(AccountId(0), None);
    assert_eq!(page.len(), 2, "两笔成交两条买腿 receipt");
    assert!(
        page[0].receipt_id > page[1].receipt_id,
        "页内按 receipt 降序（最新在前）"
    );
    // 排他游标：before=页首 id → 恰好排除该条及之后。
    let older =
        session.personal_trade_confirmations_page(AccountId(0), Some(page[0].receipt_id));
    assert!(
        older.iter().all(|row| row.receipt_id < page[0].receipt_id),
        "游标排他"
    );
    assert_eq!(older.len(), 1);
    assert_eq!(
        older[0].receipt_id, first_id,
        "翻页命中上一页之前的 receipt"
    );
    // 无事实账户返回空页（不报错——空账户与空页同义）。
    assert!(session
        .personal_trade_confirmations_page(AccountId(99), None)
        .is_empty());
}

#[test]
fn repeated_steps_never_duplicate_and_aborted_ticks_never_leak() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    execute_buy(&mut session);
    let after_first = session
        .personal_trade_confirmations(AccountId(0))
        .map(|rows| rows.len())
        .unwrap_or(0);
    assert_eq!(after_first, 1);
    // 后续空拍不重复（Continue 累积器恰一次的 session 面合同）。
    session.step().unwrap();
    assert_eq!(
        session
            .personal_trade_confirmations(AccountId(0))
            .map(|rows| rows.len())
            .unwrap_or(0),
        1
    );
    // 失败拍零泄漏：注入 post-shadow 失败 → step Err → receipt 不增。
    session.post_shadow_failure = Some(StepFatal::InvariantViolation {
        location: "receipt 泄漏注入".to_owned(),
        description: "受控失败".to_owned(),
    });
    assert!(session.step().is_err());
    assert_eq!(
        session
            .personal_trade_confirmations(AccountId(0))
            .map(|rows| rows.len())
            .unwrap_or(0),
        1
    );
}

#[test]
fn receipts_survive_save_restore_and_ids_continue_monotonically() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session("2030-01-02");
    let trade = match execute_buy(&mut session) {
        crate::Event::Trade { seq, .. } => seq,
        _ => unreachable!(),
    };
    let save = session.save().unwrap();
    let restored = GameSession::restore(&save).unwrap();
    assert_eq!(
        serde_json::to_value(restored.personal_trade_confirmations(AccountId(0))).unwrap(),
        serde_json::to_value(session.personal_trade_confirmations(AccountId(0))).unwrap(),
        "receipt 日志 roundtrip 逐位"
    );
    let watermark_before = restored.receipt_watermark();
    // 恢复后新成交的 receipt_id 单调续号（seq 恢复自驱动器游标——
    // 禁直接改 seq，派生域天然单调）。
    let mut second = restored;
    execute_buy(&mut second);
    let buyer = second
        .personal_trade_confirmations(AccountId(0))
        .expect("恢复后日志在册");
    assert_eq!(buyer.len(), 2, "第二笔入账");
    assert!(
        buyer[1].receipt_id > trade * 2 + 1,
        "续号单调（新 receipt_id 超越存档前最大值）"
    );
    assert!(second.receipt_watermark() > watermark_before);
}
