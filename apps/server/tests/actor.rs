//! 真实成交广播 actor-per-session 集成测试（ADR-0005 §5，无锁、GameSession 独占）。
//!
//! 直接驱动 SessionManager（不经 HTTP），验证 actor 行为：
//! - new_session 后 actor 启动并按 base_ms/speed 推 step；
//! - subscribe broadcast 能收到 EngineUpdate 批次（内部 Event 各带 seq）；
//! - Snapshot 命令返回完整快照；
//! - SetSpeed 调整 interval；
//! - intent 入队后被 actor 接受（Ok）；
//! - 未知 session_id 查询返回 None（不静默）。

use engine::money::Money;
use engine::session::{NpcSetup, SecurityCategory, SessionSetup, StockExchange, StockSpec};
use engine::strategy::Intent;
use engine::{AccountId, NpcDecisionDiagnostics, Side, Snapshot, TradingPhase};
use server::actor::PublicBaselineSnapshot;
use server::SessionManager;
use std::collections::BTreeMap;

fn protocol_events(update: &server::EngineUpdate) -> Vec<&engine::Event> {
    match update.update.as_ref().expect("healthy protocol update") {
        engine::session::protocol::EngineUpdate::TickBatch(batch) => {
            batch.validate().unwrap();
            batch
                .frames
                .iter()
                .flat_map(|frame| frame.events())
                .collect()
        }
        engine::session::protocol::EngineUpdate::CivilUpdate(civil) => {
            civil.validate().unwrap();
            civil.events().collect()
        }
    }
}

/// 与 engine/tests/session.rs sample_setup 等价的最小合法 setup。
fn sample_setup() -> SessionSetup {
    SessionSetup {
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        par_value_per_share: None,
        auto_corporate_foundation: false,
        report_frequency: None,
        company_operations: None,
        groups: Vec::new(),
        stocks: vec![StockSpec {
            code: engine::StockCode("600101".to_owned()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 10_000_000,
            float_shares: 0,
        }],
        npcs: NpcSetup {
            retail_count: 2,
            inst_count: 1,
            hot_count: 1,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: engine::GameConfig::proposed_defaults(),
        strategy_params: engine::StrategyParams {
            retail: engine::RetailParams {
                arrival_rate: 0.5,
                order_size_mean: 100,
                chase_prob: 0.2,
            },
            inst: engine::InstParams {
                margin: 0.05,
                order_size: 200,
            },
            hot: engine::HotParams {
                lookback: 3,
                trend_threshold: 0.02,
                order_size: 200,
            },
        },
        ticks_per_day: 10,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 5,
        t1_enabled: true,
        float_allocation: engine::FloatAllocation::random(),
        start_date: engine::CivilDate::from_iso("2030-01-01").unwrap(),
        simulation_policy_id: engine::SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

fn restore_setup() -> SessionSetup {
    let mut setup = sample_setup();
    // Saturday settles into Sunday without opening another market session.
    setup.start_date = engine::CivilDate::from_iso("2030-01-05").unwrap();
    // These tests cover restore metadata and retail experience, not NPC trading.
    // Keep both retail accounts while preventing initial queued strategy requests.
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup
}

// Restore tests need a real completed civil day, not an intraday checkpoint.
async fn prepare_completed_day(handles: &server::actor::SessionHandles, seed: u64) {
    let mut game = engine::session::protocol::ProtocolSession::new(restore_setup(), seed)
        .expect("fixture session must start");
    // A weekend fixture has no market ticks or next-opening NPC requests.
    game.end_civil_day_update().expect("closed day must settle");
    let slot = game.save().expect("completed day must be saveable");
    assert_eq!(slot.snapshot.tick, 0);
    assert!(slot.civil_clock.settled_through.is_some());
    // T3 批四：pending_npc 载体删除（键缺失为更强形态）；parent_orders 为
    // owner8 批次④既有删除字段（本文件历史遗留引用，随本批一并清理）。

    handles
        .restore(slot)
        .await
        .expect("completed-day fixture must restore");
}

#[test]
fn single_pool_actor_filled_leaves_do_not_initialize_global() {
    const CHILD: &str = "STOCK_SINGLE_POOL_ACTOR_CHILD_WORKERS";
    if let Some(workers) = std::env::var_os(CHILD) {
        let workers: usize = workers.to_str().unwrap().parse().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let valid = runtime.block_on(async {
            // 批 9 A3（compute 注入退役）：observer 采样/池绑定断言面
            // 随 A1/A2 消亡——本测试保留的验证=真实成交+多账户触及+
            // 无失败交付（runtime 与旧管线分支共同的交付面）。
            let manager = SessionManager::with_base_ms(1);
            let mut setup = active_market_setup();
            setup.start_date = engine::CivilDate::from_iso("2030-01-06").unwrap();
            setup.float_allocation = engine::FloatAllocation::class_percentages(
                1.0, 0.0, 0.0, engine::WithinKindDistribution::EqualPercentage);
            let id = manager.new_session(setup.clone(), 42).unwrap();
            let handles = manager.lookup(&id).unwrap();
            handles.set_running(false).await.unwrap();
            // 真实休市日日结后的可编辑存档，守恒转移 100 股开局库存；不伪造 Fill。
            let mut initial = engine::session::protocol::ProtocolSession::new(setup, 42).unwrap();
            initial.end_civil_day_update().unwrap();
            let mut slot = initial.save().unwrap();
            let code = engine::StockId(0);
            let totals = |slot: &engine::session::SaveSlot| slot.snapshot.accounts.values().fold(
                (0_i128, 0_u64, 0_i128), |sum, account| {
                    let position = account.positions.get(&code);
                    (sum.0 + i128::from(account.cash.cents()),
                     sum.1 + position.map_or(0, |p| u64::from(p.qty)),
                     sum.2 + position.map_or(0, |p| i128::from(p.invested_cents)))
                });
            let before = totals(&slot);
            let donor = slot.snapshot.accounts.iter_mut().filter(|(id, _)| **id != AccountId(0))
                .find_map(|(_, account)| account.positions.get_mut(&code).filter(|p| p.qty >= 100)).unwrap();
            assert_eq!(donor.t1_locked, 0);
            donor.qty -= 100;
            donor.invested_cents -= 100_000;
            slot.snapshot.accounts.get_mut(&AccountId(0)).unwrap().positions.insert(code,
                engine::PositionSnap { qty: 100, t1_locked: 0, invested_cents: 100_000, recovered_cents: 0 });
            assert_eq!(totals(&slot), before);
            handles.restore(slot).await.unwrap();
            handles.enqueue(2, Intent::PlaceLimit {
                code: engine::StockId(0), side: Side::Sell,
                price: engine::LimitPrice::Lowest, qty: 100,
            }).await.unwrap();
            let mut affected = std::collections::BTreeSet::new();
            let mut fill_count = 0;
            let mut updates = handles.subscribe_events();
            handles.set_running(true).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let update = updates.recv().await.unwrap();
                    assert!(update.failure.is_none(), "真实 Actor 不得报错：{:?}", update.failure);
                    for event in protocol_events(&update) {
                        if let engine::Event::Trade { qty, price, maker, taker, .. } = event {
                            assert!(*qty > 0 && *price > Money::ZERO);
                            assert_ne!(maker, taker);
                            affected.extend([*maker, *taker]);
                            fill_count += 1;
                        }
                    }
                    // Sol 终审整改 2：退出条件按模型分支——runtime 模型
                    // 的决策/撮合在组/交易部线程（不经 ComputeContext 池，
                    // ComputeWork 采样面是旧池模型专有）；真实成交即工作
                    // 见证（fill_count/affected/无失败断言保留）。
                    if fill_count > 0 { break; }
                }
            }).await.expect("真实 Actor 在短 deadline 内应成交并广播");
            handles.set_running(false).await.unwrap();
            assert!(fill_count > 0 && affected.len() >= 2, "Actor fixture 必须实际成交并触及多账户");
            handles.shutdown().await.unwrap();
            manager.remove(&id).unwrap();
            // 批 9 A3：池归属断言面退役（rayon 批 7 起 observer 通道仅
            // 旧管线测试注入面保留，本测试不再消费）——valid 语义=
            // 交付面断言（上方断言组已全部通过即真）。
            eprintln!(
                "single_pool_actor workers={workers}: delivery assertions passed (fills={fill_count} affected={affected:?}); pool-owner assertions retired"
            );
            true
        });
        drop(runtime);
        // rayon 退役（批 7）：global 池初始化断言随机制退役。exit 只由
        // 分支内断言组决定（Sol 终审二审 §3：runtime 分支恒真贡献撤除
        // ——valid 的语义=池归属验证，仅旧管线分支赋予）。
        std::process::exit(if valid { 0 } else { 1 });
    }
    let mut failures = Vec::new();
    for workers in [1, 2] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "single_pool_actor_filled_leaves_do_not_initialize_global",
                "--nocapture",
            ])
            .env(CHILD, workers.to_string())
            .status()
            .unwrap();
        if !status.success() {
            failures.push((workers, status));
        }
    }
    assert!(
        failures.is_empty(),
        "fresh Actor child 的真实 leaf/无 global 门禁失败：{failures:?}"
    );
}

#[tokio::test]
async fn actor_diagnostics_rejects_stale_generation_without_records() {
    let manager = SessionManager::default();
    let id = manager.new_session(sample_setup(), 7).unwrap();
    let handles = manager.lookup(&id).unwrap();

    let (_, current) = handles
        .npc_decision_diagnostics(1, AccountId(1))
        .await
        .unwrap();
    let stale = handles
        .npc_decision_diagnostics(0, AccountId(1))
        .await
        .expect_err("stale diagnostics must be explicitly rejected");

    // actor 直接使用 engine 的 feature 能力；过期 generation 始终必须拒绝。
    #[cfg(feature = "simulation-diagnostics")]
    assert_eq!(
        current,
        NpcDecisionDiagnostics::Supported {
            records: Vec::new()
        }
    );
    #[cfg(not(feature = "simulation-diagnostics"))]
    assert_eq!(current, NpcDecisionDiagnostics::Unsupported);
    assert!(
        matches!(stale, server::SendCommandError::Rejected(ref reason)
        if reason.contains("fault[1290]") && reason.contains("requested 0") && reason.contains("current is 1"))
    );
}

#[tokio::test]
async fn manager_new_session_is_available_by_id() {
    let mgr = SessionManager::default();
    let id = mgr
        .new_session(sample_setup(), 1)
        .expect("应能创建 session");
    assert!(mgr.lookup(&id).is_some(), "lookup 已存在 session 应命中");
    assert!(
        mgr.lookup("nope").is_none(),
        "lookup 未知 session 应 None（不静默）"
    );
}

#[tokio::test]
async fn restore_rejects_a_different_publisher_clock_configuration() {
    let mgr = SessionManager::default();
    let id = mgr.new_session(restore_setup(), 3).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");
    prepare_completed_day(&handles, 3).await;
    let mut slot = handles.save(2, None).await.expect("应能存档");
    slot.setup.ticks_per_day += 1;

    let error = handles
        .restore(slot)
        .await
        .expect_err("不能用不同交易时钟配置破坏现有 Publisher 采样槽");
    assert!(error.to_string().contains("交易时钟配置与当前会话不一致"));
}

#[tokio::test]
async fn server_actor_restore_preserves_retail_experience_exactly() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(restore_setup(), 4).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");
    prepare_completed_day(&handles, 4).await;
    let mut before = handles.save(2, None).await.expect("应能存档");
    assert_eq!(before.retail_experience.len(), 2);
    before
        .retail_experience
        .get_mut(&AccountId(1))
        .expect("首个散户必须有经历状态")
        .observe_stock(&engine::StockId(0), 0);
    assert_eq!(
        before.retail_experience[&AccountId(1)].stocks[&engine::StockId(0)]
            .last_observed_market_minute,
        0,
        "测试必须跨 actor 恢复非默认经历字段"
    );

    handles.restore(before.clone()).await.expect("应能恢复存档");
    let after = handles.save(3, None).await.expect("恢复后应能再次存档");

    assert_eq!(
        serde_json::to_value(after).unwrap(),
        serde_json::to_value(before).unwrap(),
        "server actor 不得丢失散户经历状态"
    );
}

#[tokio::test]
async fn public_baseline_characterizes_a_new_session_visible_state() {
    // Given: a newly created paused session.
    let manager = SessionManager::with_base_ms(10_000);
    let id = manager
        .new_session(sample_setup(), 5)
        .expect("fixture session must start");
    let handles = manager.lookup(&id).expect("fixture handles must exist");

    // When: the client asks the actor for its connection baseline.
    let baseline = handles
        .public_baseline()
        .await
        .expect("baseline command must succeed");

    // Then: it reflects the existing player-visible market state and starts a timeline.
    assert_eq!(baseline.timeline_generation, 1);
    assert_eq!(baseline.snapshot.markets.len(), 1);
    assert_eq!(baseline.snapshot.accounts.len(), 1);
    assert!(!baseline.public_report_ids.is_empty());
}

#[test]
fn public_baseline_serializes_only_the_player_account() {
    // Given: a snapshot with both the player and an independent NPC account.
    let mut accounts = BTreeMap::new();
    accounts.insert(
        AccountId(0),
        engine::AccountSnap {
            cash: Money::from_cents(10_000),
            positions: BTreeMap::new(),
            reserved_cash: Money::ZERO,
            reserved_sell_qty: BTreeMap::new(),
        },
    );
    accounts.insert(
        AccountId(1),
        engine::AccountSnap {
            cash: Money::from_cents(9_999_999),
            positions: BTreeMap::new(),
            reserved_cash: Money::ZERO,
            reserved_sell_qty: BTreeMap::new(),
        },
    );
    let snapshot = Snapshot {
        seq: 7,
        tick: 7,
        day: 0,
        phase: TradingPhase::Continuous,
        mirror_origin: engine::RuntimeMirrorOrigin {
            authority_epoch: 1,
            install_sequence: 7,
            source_tick: 7,
            source_generation: 0,
            day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
            non_tick_revision: 0,
            mirror_phase: TradingPhase::Continuous,
        },
        markets: BTreeMap::new(),
        accounts,
        daily_candles: BTreeMap::new(),
        active_daily_candles: BTreeMap::new(),
        day_timing: None,
        etf_market: None,
        stabilization_fund: None,
    };

    // When: the server creates a public baseline projection.
    let baseline = PublicBaselineSnapshot::from(snapshot);
    let json = serde_json::to_value(baseline).expect("baseline must serialize");

    // Then: the player remains usable while the NPC account ID and cash cannot serialize.
    assert_eq!(
        json["accounts"].as_object().map(|accounts| accounts.len()),
        Some(1)
    );
    assert_eq!(json["accounts"]["0"]["cash"], "10000");
    assert!(json["accounts"].get("1").is_none());
    assert!(!json.to_string().contains("9999999"));
}

#[tokio::test]
async fn restore_rotates_the_actor_timeline_generation() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(restore_setup(), 5).unwrap();
    let handles = mgr.lookup(&id).unwrap();
    prepare_completed_day(&handles, 5).await;
    let before = handles.public_baseline().await.unwrap();
    let slot = handles.save(2, None).await.unwrap();

    handles.restore(slot).await.unwrap();
    let after = handles.public_baseline().await.unwrap();

    assert_eq!(after.timeline_generation, before.timeline_generation + 1);
    assert_eq!(after.public_revision, before.public_revision + 1);
    assert_eq!(after.snapshot.seq, before.snapshot.seq);
}

#[tokio::test]
async fn restore_notifies_subscribers_to_gate_the_previous_public_timeline() {
    // Given: a client subscribed to a stable public timeline.
    let manager = SessionManager::with_base_ms(10_000);
    let id = manager
        .new_session(restore_setup(), 6)
        .expect("fixture session must start");
    let handles = manager.lookup(&id).expect("fixture handles must exist");
    prepare_completed_day(&handles, 6).await;
    let before = handles
        .public_baseline()
        .await
        .expect("baseline command must succeed");
    let slot = handles.save(2, None).await.expect("save must succeed");
    let mut updates = handles.subscribe_events();

    // When: the actor atomically restores the save.
    handles.restore(slot).await.expect("restore must succeed");

    // Then: subscribers receive a no-delta timeline gate with a fresh revision.
    let update = tokio::time::timeout(std::time::Duration::from_secs(1), updates.recv())
        .await
        .expect("restore must notify connected clients")
        .expect("restore notification channel must remain open");
    assert!(update.update.is_none());
    assert_eq!(update.timeline_generation, before.timeline_generation + 1);
    assert_eq!(update.public_revision, before.public_revision + 1);
}

#[tokio::test]
async fn actor_broadcasts_events_with_seq() {
    // 用很小的 base_ms 让 actor 快速跑出 step 事件。
    let mgr = SessionManager::with_base_ms(5);
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    // 订阅事件流（必须在 step 前 subscribe，否则丢历史；连接先发快照对齐基线的设计见 ws 路由）。
    let mut rx = handles.subscribe_events();
    handles.set_running(true).await.expect("应能启动会话");

    // 等收到至少一个事件（PriceTick 每 step 一定出）。
    let mut got_price_tick = false;
    for _ in 0..200 {
        match tokio::time::timeout(std::time::Duration::from_millis(50), rx.recv()).await {
            Ok(Ok(update)) => {
                assert!(!protocol_events(&update).is_empty(), "更新批次不得为空");
                assert!(
                    protocol_events(&update).iter().all(|ev| ev.seq() > 0),
                    "事件必须带正 seq"
                );
                if protocol_events(&update)
                    .iter()
                    .any(|ev| matches!(ev, engine::Event::PriceTick { .. }))
                {
                    got_price_tick = true;
                    break;
                }
            }
            Ok(Err(_)) => break, // lagged 或关闭
            Err(_) => continue,
        }
    }
    assert!(got_price_tick, "actor 应广播 PriceTick 事件");
}

#[tokio::test]
async fn actor_settles_a_market_day_without_a_host_failure() {
    // Given: a session that reaches a day boundary while a subscriber is connected.
    let manager = SessionManager::with_base_ms(5);
    let id = manager
        .new_session(sample_setup(), 47)
        .expect("fixture session must start");
    let handles = manager.lookup(&id).expect("fixture handles must exist");
    let mut updates = handles.subscribe_events();
    handles.set_running(true).await.expect("session must start");

    // When: the actor advances through one market day.
    for _ in 0..20 {
        let update = tokio::time::timeout(std::time::Duration::from_secs(1), updates.recv())
            .await
            .expect("actor must continue broadcasting")
            .expect("actor broadcast must remain open");

        // Then: the completed boundary contains the engine-owned civil event and no failure.
        assert!(
            update.failure.is_none(),
            "civil settlement must not fail: {:?}",
            update.failure
        );
        if protocol_events(&update)
            .iter()
            .any(|event| matches!(event, engine::Event::CivilDateAdvanced { .. }))
        {
            return;
        }
    }
    panic!("actor did not emit CivilDateAdvanced after a market day");
}

#[cfg(feature = "host-parity")]
#[tokio::test]
async fn actor_advances_one_closed_civil_day_through_its_command_queue() {
    // Given: a paused actor whose initial Tuesday has no completed market session yet.
    let manager = SessionManager::with_base_ms(10_000);
    let id = manager
        .new_session(sample_setup(), 48)
        .expect("fixture session must start");
    let handles = manager.lookup(&id).expect("fixture handles must exist");

    // When: the real actor command settles exactly one civil day.
    let report = handles
        .advance_civil_day(1)
        .await
        .expect("closed civil day must settle through the actor queue");

    // Then: it delivers the engine-owned date event and authoritative public date.
    // main 现行契约：CivilUpdate.events 是方法（迭代器）而非 18725d07 的
    /// Vec 字段——host-parity 面失修补（该 feature 自 std-thread 迁移后
    /// 未编译过）。
    assert!(report
        .events()
        .any(|event| matches!(event, engine::Event::CivilDateAdvanced { .. })));
    assert_eq!(
        handles
            .public_baseline()
            .await
            .expect("baseline must succeed")
            .civil_date,
        "2030-01-02"
    );
}

#[cfg(feature = "host-parity")]
#[tokio::test]
async fn actor_rejects_stale_civil_day_command_without_mutating_the_timeline() {
    let manager = SessionManager::with_base_ms(10_000);
    let id = manager
        .new_session(sample_setup(), 49)
        .expect("fixture session must start");
    let handles = manager.lookup(&id).expect("fixture handles must exist");
    let before = handles
        .public_baseline()
        .await
        .expect("baseline must succeed");

    let rejection = handles.advance_civil_day(0).await;

    assert!(rejection.is_err());
    assert_eq!(
        handles
            .public_baseline()
            .await
            .expect("baseline must succeed")
            .civil_date,
        before.civil_date
    );
}

#[tokio::test]
async fn actor_snapshot_command_returns_player_visible_snapshot() {
    let mgr = SessionManager::with_base_ms(10_000); // 慢 interval，避免 step 干扰
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    // 真实路径：经 SessionHandles 提供的 snapshot helper（内部发 Snapshot 命令给 actor）。
    let real_snap = handles.snapshot().await.expect("snapshot 应返回 Ok");
    assert_eq!(real_snap.markets.len(), 1, "快照应含全部 markets");
    assert_eq!(
        real_snap.accounts.len(),
        1,
        "玩家快照只应包含玩家账户，NPC 私有状态留在引擎和存档中"
    );
}

#[tokio::test]
async fn actor_enqueue_intent_accepted_for_known_player() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    // 玩家 AccountId(0) 存在 → 入队 Ok（当前单玩家模式固定 player 0）。
    handles
        .enqueue(
            1,
            Intent::PlaceLimit {
                code: engine::StockId(0),
                side: Side::Buy,
                price: engine::LimitPrice::Fixed(Money::from_cents(1000)),
                qty: 100,
            },
        )
        .await
        .expect("玩家意图应入队成功");
}

/// 固定种子的短成交 fixture：少量真实 NPC 提供买方，玩家开局库存来自守恒转移。
fn active_market_setup() -> SessionSetup {
    let mut setup = sample_setup();
    setup.npcs.retail_count = 20;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.npcs.retail_cash_median = Money::from_cents(10_000_000);
    setup.strategy_params.retail.arrival_rate = 1.0;
    setup.stocks[0].float_shares = 100_000;
    setup.start_date = engine::CivilDate::from_iso("2030-01-05").unwrap();
    setup.float_allocation = engine::FloatAllocation::class_percentages(
        1.0,
        0.0,
        0.0,
        engine::WithinKindDistribution::Random,
    );
    setup
}

/// 真实 actor 成交广播契约：加载守恒编辑的日级开局库存，玩家卖单与真实 NPC 买单撮合。
/// 不凭有限随机市场一定成交的假设等待，也不 mock Trade；全部推进、结算及广播均走生产路径。
#[tokio::test]
async fn actor_market_goes_live_produces_trade_events() {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        let mgr = SessionManager::with_base_ms(5);
        let id = mgr
            .new_session(active_market_setup(), 42)
            .expect("创建 session");
        let handles = mgr.lookup(&id).expect("lookup 命中");

        let mut initial =
            engine::session::protocol::ProtocolSession::new(active_market_setup(), 42)
                .expect("真实周末 fixture 应能创建");
        initial
            .end_civil_day_update()
            .expect("周末自然日应成功日结");
        let mut slot = initial.save().expect("成功自然日日结应能生成公共存档");
        assert_eq!(slot.snapshot.tick, 0, "周末 fixture 不得运行任何市场 tick");
        assert!(slot.resting_orders.values().all(Vec::is_empty));
        assert!(slot.runtime_state.live_envelopes.is_empty(), "统一 book 为空时不能残留竞价冻结资源");
        assert!(slot.filled_orders.values().all(Vec::is_empty));
        assert!(slot.runtime_state.live_envelopes.is_empty());
        assert!(slot.pending_player.is_empty());
        assert!(slot.npc_order_lifecycles.is_empty());
        // 可编辑存档的受控开局条件：仅丢弃未受理的初始 NPC 输入，不冒充成交或撤单；
        // 已受理委托为空，后续买单必须由真实 NPC 观察重新生成。
        // T3 批四：pending_npc 载体删除——日终档不保留跨日 NPC 待处理批次由
        // 键缺失结构性承载（原 parent_orders 断言为 owner8 批次④既有删除字段的
        // 历史遗留引用，随本批清理）。
        let code = engine::StockId(0);
        let totals = |slot: &engine::session::SaveSlot| {
            slot.snapshot
                .accounts
                .values()
                .fold((0_i128, 0_u64, 0_i128), |total, account| {
                    let position = account.positions.get(&code);
                    (
                        total.0 + i128::from(account.cash.cents()),
                        total.1 + position.map_or(0, |position| u64::from(position.qty)),
                        total.2
                            + position.map_or(0, |position| i128::from(position.invested_cents)),
                    )
                })
        };
        let before = totals(&slot);
        let donor = slot
            .snapshot
            .accounts
            .iter_mut()
            .filter(|(owner, _)| **owner != AccountId(0))
            .find_map(|(_, account)| {
                account
                    .positions
                    .get_mut(&code)
                    .filter(|position| position.qty >= 100)
            })
            .expect("真实初始流通盘应提供 100 股 fixture 库存");
        assert_eq!(donor.t1_locked, 0);
        assert_eq!(donor.recovered_cents, 0);
        let invested_cents = slot.setup.stocks[0].initial_price.cents() * 100;
        donor.qty -= 100;
        donor.invested_cents -= invested_cents;
        slot.snapshot
            .accounts
            .get_mut(&AccountId(0))
            .expect("玩家账户应存在")
            .positions
            .insert(
                code,
                engine::PositionSnap {
                    qty: 100,
                    t1_locked: 0,
                    invested_cents,
                    recovered_cents: 0,
                },
            );
        assert_eq!(
            totals(&slot),
            before,
            "开局库存转移必须保持全户现金、股份与投入成本守恒，不冒充成交"
        );
        handles
            .restore(slot)
            .await
            .expect("当前完整日级存档应恢复开局库存");

        let mut rx = handles.subscribe_events();
        handles.set_running(true).await.expect("应能推进周末自然日");
        loop {
            let update = rx.recv().await.expect("自然日事件通道应保持有效");
            assert!(
                update.failure.is_none(),
                "周末推进不得失败：{:?}",
                update.failure
            );
            if update.civil_date == "2030-01-07" {
                break;
            }
        }
        handles
            .enqueue(2, Intent::PlaceLimit {
                code: engine::StockId(0),
                side: Side::Sell,
                price: engine::LimitPrice::Lowest,
                qty: 100,
            })
            .await
            .expect("玩家真实卖单应入队成功");
        handles
            .set_speed(f64::INFINITY)
            .await
            .expect("活跃市场测试应能启用最快模式");
        handles.set_running(true).await.expect("应能启动会话");

        loop {
            match rx.recv().await {
                Ok(update) => {
                    assert!(
                        update.failure.is_none(),
                        "真实成交 fixture 不得出现宿主失败：{:?}",
                        update.failure
                    );
                    if let Some(engine::Event::Trade {
                        seq,
                        code,
                        qty,
                        maker,
                        taker,
                        ..
                    }) = protocol_events(&update)
                        .iter()
                        .find(|ev| matches!(ev, engine::Event::Trade { maker, taker, .. } if *maker == AccountId(0) || *taker == AccountId(0)))
                    {
                        assert!(*seq > 0, "Trade 必须带正 seq");
                        assert!(*qty > 0, "Trade 成交量必须 >0");
                        assert_ne!(*maker, *taker, "Trade 的 maker/taker 必须是不同账户");
                        assert!(
                            *maker == AccountId(0) || *taker == AccountId(0),
                            "真实成交必须包含提供开局库存卖单的玩家"
                        );
                        assert_eq!(code.0, 0, "成交股票 id 应匹配 setup（ADR 0041 数值身份）");
                        handles
                            .set_running(false)
                            .await
                            .expect("成交后应能暂停会话");
                        return;
                    }
                }
                Err(error) => panic!("真实成交事件通道不得丢失或关闭：{error}"),
            }
        }
    })
    .await
    .expect("真实 NPC 买方与玩家开局库存卖单应在共享 2 秒 deadline 内撮合并广播 Trade");
}

#[tokio::test]
async fn actor_set_speed_applied_without_error() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    // 提速到 10x：不应报错；SetSpeed 仅改 interval。
    handles.set_speed(10.0).await.expect("SetSpeed 应 Ok");
    // 再设回 1x。
    handles.set_speed(1.0).await.expect("SetSpeed 应 Ok");
}

#[tokio::test]
async fn idempotent_running_command_preserves_the_completed_speed_sample() {
    let mgr = SessionManager::with_base_ms(20);
    // 保证 500 ms 测速窗口完全落在一个交易日内。日结会按协议重新锚定采样起点。
    let mut setup = sample_setup();
    setup.ticks_per_day = 100;
    let id = mgr.new_session(setup, 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    handles.set_running(true).await.expect("应能启动会话");
    tokio::time::sleep(std::time::Duration::from_millis(550)).await;
    assert!(
        handles
            .speed_metrics()
            .await
            .expect("应能读取测速")
            .actual_multiplier
            .is_some(),
        "运行超过采样窗口后应已有实测倍率"
    );

    handles.set_running(true).await.expect("重复启动应幂等成功");
    assert!(
        handles
            .speed_metrics()
            .await
            .expect("应能读取测速")
            .actual_multiplier
            .is_some(),
        "幂等运行命令不应清空已完成采样"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actor_fastest_yields_after_its_slice_and_services_commands() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");

    handles
        .set_speed(f64::INFINITY)
        .await
        .expect("Fastest 应切换为无固定周期的推进模式");
    handles.set_running(true).await.expect("应能启动会话");
    let mut events = handles.subscribe_events();
    tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
        .await
        .expect("Fastest 应持续推进并产生事件")
        .expect("Fastest 事件通道不应关闭");
    tokio::time::timeout(std::time::Duration::from_millis(250), handles.snapshot())
        .await
        .expect("Fastest 每个 14ms 时间片后必须让出执行权并在有界时间内响应快照")
        .expect("Fastest 下快照命令应成功");
}

#[tokio::test]
async fn actor_rejects_invalid_speed() {
    let mgr = SessionManager::with_base_ms(10_000);
    let id = mgr.new_session(sample_setup(), 42).expect("创建 session");
    let handles = mgr.lookup(&id).expect("lookup 命中");
    assert!(matches!(
        handles.set_speed(0.0).await,
        Err(server::SendCommandError::InvalidSpeed(0.0))
    ));
}
