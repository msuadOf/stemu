use super::*;
use crate::orderbook::Side;

fn b2_session() -> GameSession {
    let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
    setup.start_date = crate::CivilDate::from_iso("2030-01-02").unwrap();
    setup.ticks_per_day = 3;
    setup.npcs.inst_count = 0;
    setup.npcs.retail_count = 1;
    setup.stocks[0].float_shares = 1_000;
    GameSession::new(setup, 71).unwrap()
}

fn execute_buy(session: &mut GameSession) {
    let code = crate::StockId(0);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(1),
        crate::Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
            qty: 100,
        },
        &mut events,
    );
    // seed 单补信封账本（重建路径 adopt 依赖——旧 prepare_buy 同式）。
    session
        .hydrate_or_validate_envelope_ledger()
        .expect("seed 单账本 hydrate");
    session
        .enqueue_player_intent(
            AccountId(0),
            crate::Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1005)),
                qty: 100,
            },
        )
        .unwrap();
    assert!(session
        .step()
        .expect("成交")
        .iter()
        .any(|e| matches!(e, crate::Event::Trade { .. })));
}

fn execute_buy_serial(session: &mut GameSession) {
    let code = crate::StockId(0);
    let mut events = Vec::new();
    session.seed_order_for_test(
        AccountId(1),
        crate::Intent::PlaceLimit {
            code,
            side: Side::Sell,
            price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1000)),
            qty: 100,
        },
        &mut events,
    );
    session
        .hydrate_or_validate_envelope_ledger()
        .expect("seed 单账本 hydrate");
    session
        .enqueue_player_intent(
            AccountId(0),
            crate::Intent::PlaceLimit {
                code,
                side: Side::Buy,
                price: crate::LimitPrice::Fixed(crate::money::Money::from_cents(1005)),
                qty: 100,
            },
        )
        .unwrap();
    let frame = session
        .step_frame_and_commit(true, |mut projection, facts| {
            projection.project_frame(facts)
        })
        .expect("serial 首步成交")
        .0;
    assert!(frame
        .facts
        .iter()
        .any(|fact| matches!(fact.event, crate::Event::Trade { .. })));
}

#[test]
fn install_failure_rolls_back_bars_and_retry_does_not_ghost() {
    if !crate::runtime::step_runtime_enabled() {
        return;
    }
    let mut session = b2_session();
    execute_buy(&mut session);
    let code = crate::StockId(0);
    assert_eq!(session.runtime_minute_bars(&code).len(), 1, "首笔一桶");
    // 注入安装失败（Sol 三审 b 面：market_views 写入后失败）→ step
    // Err + 整面回滚（bars 含）。
    session.runtime_install_failure = true;
    assert!(session.step().is_err(), "注入的安装失败");
    // 安装失败=毒化终态（既有设计：与 v0 投影失败的可重试路径
    // 不同层——后者经 driver 丢弃+from_session 重建，重建 seed 携
    // 回滚后的 bars 镜像，ghost 播回由本回滚锚定+重建等价共同
    // 保证）。
    assert!(session.poison.is_some(), "安装失败必须毒化（终态）");
    assert_eq!(
        session.runtime_minute_bars(&code).len(),
        1,
        "失败拍桶零泄漏（回滚到步前——ghost 不留镜像）"
    );
}

/// 保留 serial candidate 拒绝后的 seed/save 零 ghost 断言，并单独钉住
/// runtime DP1：最后 callback 失败时 World 已提交、mirror 未 swap 且首错 terminal。
#[test]
fn candidate_projection_failure_rebuild_is_ghost_free() {
    let code = crate::StockId(0);
    let mut serial = b2_session();
    execute_buy_serial(&mut serial);
    assert_eq!(serial.runtime_minute_bars(&code).len(), 1);
    let serial_outcome = serial.step_frame_and_commit(true, |_, _| {
        Err::<crate::session::protocol::TickFrame, _>(StepFatal::InvariantViolation {
            description: "B2 ghost 注入：serial 投影失败".to_owned(),
            location: "b2_bars_rollback_tests".to_owned(),
        })
    });
    assert!(serial_outcome.is_err(), "serial 投影失败必须整拍失败");
    assert_eq!(
        serial.runtime_minute_bars(&code).len(),
        1,
        "serial 失败拍镜像零泄漏"
    );
    let seeds = serial.runtime_market_seeds();
    assert_eq!(
        seeds.get(&code).map(|seed| seed.minute_bars.len()),
        Some(1),
        "serial 回滚后重建 seed 不含 ghost"
    );
    let save = serial.save().expect("serial 投影失败仍可保存");
    assert_eq!(
        save.market_minute_bars[&code].len(),
        1,
        "serial save 面同样零 ghost"
    );

    #[cfg(all(test, libos_native))]
    if crate::runtime::step_runtime_enabled() {
        let mut session = b2_session();
        execute_buy(&mut session);
        let mirror_before = serde_json::to_value(session.snapshot_inner(true, true)).unwrap();
        let world_tick_before = session
            .runtime_driver_for_test()
            .unwrap()
            .lock()
            .unwrap()
            .world_committed_tick();
        let fatal = StepFatal::InvariantViolation {
            description: "B2 ghost 注入：runtime callback 投影失败".to_owned(),
            location: "b2_bars_rollback_tests".to_owned(),
        };
        let mut callback_called = false;
        let outcome = session.step_frame_and_commit_via_runtime(|_, _| {
            callback_called = true;
            Err::<crate::session::protocol::TickFrame, _>(fatal.clone())
        });
        assert!(callback_called, "终态错误来自最后 candidate callback");
        assert_eq!(outcome.unwrap_err(), fatal, "保留 callback 原始首错");
        let world_tick_after = session
            .runtime_driver_for_test()
            .unwrap()
            .lock()
            .unwrap()
            .world_committed_tick();
        assert_eq!(
            world_tick_after,
            world_tick_before + 1,
            "World 已提交 callback 对应的真实 tick"
        );
        assert_eq!(
            session.tick(),
            world_tick_before,
            "未安装 candidate 时 session 进度仍旧"
        );
        assert_eq!(
            serde_json::to_value(session.snapshot_inner(true, true)).unwrap(),
            mirror_before,
            "失败 candidate 未泄漏到公开 session mirror"
        );
        assert_eq!(
            session.poison_reason(),
            Some(&fatal),
            "DP1 首错封存且不可重试"
        );
        assert_eq!(session.step().unwrap_err(), fatal, "后续入口返回同一首错");
        assert_eq!(
            session
                .runtime_driver_for_test()
                .unwrap()
                .lock()
                .unwrap()
                .world_committed_tick(),
            world_tick_after,
            "terminal 后不重跑已发布 World tick"
        );
        assert!(matches!(session.save(), Err(SessionError::Step(actual)) if actual == fatal));
    }
}
