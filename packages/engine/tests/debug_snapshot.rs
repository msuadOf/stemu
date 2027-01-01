//! 只读全市场账户调试快照（`Simulation::market_debug_snapshot`）黑盒回归测试。

use engine::calendar::CivilDate;
use engine::{
    AccountDebugView, AccountId, AccountKind, BeliefDebugView, FloatAllocation, GameConfig,
    HotParams, InstParams, MarketCommit, MarketDebugSnapshot, Money, NpcSetup, PositionDebugView,
    RetailParams, RuntimeSyncPolicy, SecurityCategory, SessionSetup, Simulation, StockCode,
    StockExchange, StockId, StockSpec, StrategyDebugState, StrategyParams, SIMULATION_POLICY_ID,
};
use std::collections::BTreeMap;

fn debug_test_setup(retail: u32, inst: u32, hot: u32) -> SessionSetup {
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
        stocks: vec![
            StockSpec {
                code: StockCode("600101".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1_000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 100_000,
                float_shares: 100_000,
            },
            StockSpec {
                code: StockCode("002156".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(2_000),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                tick: Money::from_cents(1),
                total_shares: 80_000,
                float_shares: 80_000,
            },
        ],
        npcs: NpcSetup {
            retail_count: retail,
            inst_count: inst,
            hot_count: hot,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: GameConfig::proposed_defaults(),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.85,
                order_size_mean: 200,
                chase_prob: 0.4,
            },
            inst: InstParams {
                margin: 0.02,
                order_size: 500,
            },
            hot: HotParams {
                lookback: 3,
                trend_threshold: 0.01,
                order_size: 300,
            },
        },
        ticks_per_day: 20,
        auction_ticks: 2,
        closing_auction_ticks: 2,
        history_len: 5,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: CivilDate::from_iso("2030-01-02").expect("合法日期"),
        simulation_policy_id: SIMULATION_POLICY_ID.into(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: RuntimeSyncPolicy::EveryTick,
    }
}

fn sum_holdings(snapshot: &MarketDebugSnapshot) -> BTreeMap<StockId, u64> {
    let mut totals = BTreeMap::new();
    for account in &snapshot.accounts {
        for pos in &account.positions {
            *totals.entry(pos.code).or_insert(0) += pos.qty;
        }
    }
    totals
}

#[test]
fn debug_snapshot_matches_player_view_and_conserves_holdings() {
    let mut market = Simulation::new(debug_test_setup(12, 3, 2), 42).expect("创建模拟失败");
    let before_snap = market.market_debug_snapshot().expect("读取初始快照失败");
    assert_eq!(before_snap.schema, MarketDebugSnapshot::SCHEMA);
    assert_eq!(before_snap.accounts.len(), 1 + 12 + 3 + 2);
    let initial_totals = sum_holdings(&before_snap);

    let mut latest_player_cash = None;
    let mut latest_player_positions: Option<BTreeMap<StockId, u64>> = None;
    for _ in 0..10 {
        market
            .step(&mut |commit| {
                if let MarketCommit::Ticks(batch) = commit {
                    let acct = batch.runtime.account();
                    latest_player_cash = Some(acct.cash);
                    latest_player_positions = Some(
                        acct.positions
                            .iter()
                            .filter(|(_, p)| p.qty > 0)
                            .map(|(id, p)| (*id, p.qty))
                            .collect(),
                    );
                }
            })
            .expect("推进模拟失败");
    }

    let snap = market.market_debug_snapshot().expect("读取调试快照失败");
    let status = market.status();
    assert_eq!(snap.tick, status.tick);
    assert_eq!(snap.day, status.day);

    // 1. 玩家账户必须与权威玩家视图完全一致
    let player: &AccountDebugView = snap
        .accounts
        .iter()
        .find(|a| a.id == AccountId(0))
        .expect("快照缺少玩家账户");
    assert_eq!(player.kind, AccountKind::Player);
    assert!(player.profile.is_none());
    assert_eq!(Some(player.cash), latest_player_cash);
    let snap_player_positions: BTreeMap<StockId, u64> = player
        .positions
        .iter()
        .filter(|p: &&PositionDebugView| p.qty > 0)
        .map(|p| (p.code, p.qty))
        .collect();
    assert_eq!(Some(snap_player_positions), latest_player_positions);

    // 2. 持仓守恒：按股票代码解析 StockId，确认每只股票全账户持仓之和保持不变且等于流通股
    let after_totals = sum_holdings(&snap);
    assert_eq!(after_totals, initial_totals);
    let baseline = market.baseline().expect("读取 baseline 目录失败");
    let stock_id_by_code = |code: &str| -> StockId {
        baseline
            .stock_catalog
            .iter()
            .find(|entry| entry.code == code)
            .map(|entry| entry.id)
            .expect("股票代码必须存在于 baseline.stock_catalog")
    };
    for (code, expected_float) in [("600101", 100_000_u64), ("002156", 80_000_u64)] {
        let stock_id = stock_id_by_code(code);
        assert_eq!(
            after_totals.get(&stock_id).copied().unwrap_or(0),
            expected_float,
            "stock {code} ({stock_id:?}) 持仓总和违背守恒"
        );
    }

    // 检查 Position 字段派生一致性与 StrategyDebugState 序列化
    for acct in &snap.accounts {
        for pos in &acct.positions {
            assert_eq!(pos.sellable, pos.qty - pos.t1_locked);
        }
        if let StrategyDebugState::Beliefs(ref beliefs) = acct.strategy {
            for b in beliefs {
                let _: &BeliefDebugView = b;
                assert!(b.pessimistic_per_share <= b.optimistic_per_share);
            }
        }
    }

    // 3. 验证 Serialize 正常产出 JSON 且大整数/金额沿用引擎字符串约定
    let json = serde_json::to_value(&snap).expect("序列化调试快照失败");
    assert_eq!(json["schema"], 1);
    let sample_pos = json["accounts"]
        .as_array()
        .expect("accounts 应为数组")
        .iter()
        .filter_map(|a| a["positions"].as_array())
        .flatten()
        .next()
        .expect("快照应至少包含一条持仓记录以验证 serde 编码");
    assert!(
        sample_pos["invested_cents"].is_string(),
        "invested_cents 必须按 cents_decimal 序列化为字符串：{sample_pos}"
    );
    assert!(
        sample_pos["recovered_cents"].is_string(),
        "recovered_cents 必须按 cents_decimal 序列化为字符串：{sample_pos}"
    );
}

#[test]
fn debug_snapshot_is_read_only_and_preserves_seq_and_state() {
    let mut market = Simulation::new(debug_test_setup(6, 2, 1), 7).expect("创建模拟失败");
    for _ in 0..4 {
        market.step(&mut |_| {}).expect("推进模拟失败");
    }

    let status_before = market.status();
    let baseline_before = market.baseline().expect("读取 baseline 失败");
    let snap_1 = market.market_debug_snapshot().expect("第一次快照失败");
    let snap_2 = market.market_debug_snapshot().expect("第二次快照失败");
    let status_after = market.status();
    let baseline_after = market.baseline().expect("读取 baseline 失败");

    assert_eq!(status_before.seq, status_after.seq);
    assert_eq!(status_before.tick, status_after.tick);
    assert_eq!(status_before.day, status_after.day);
    assert_eq!(snap_1, snap_2);
    assert_eq!(baseline_before.snapshot.seq, baseline_after.snapshot.seq);
}

#[test]
fn debug_snapshot_rejects_unsynced_day_end_and_on_demand_policies() {
    for (policy, expected_code) in [
        (RuntimeSyncPolicy::DayEnd, 1_u64),
        (RuntimeSyncPolicy::OnDemand, 2_u64),
    ] {
        let mut setup = debug_test_setup(4, 1, 1);
        setup.runtime_sync_policy = policy;
        let mut market = Simulation::new(setup, 11).expect("创建模拟失败");

        // 开盘前静点仍可读取
        assert!(market.market_debug_snapshot().is_ok());

        // 推进至盘中后，`state.accounts` 未逐拍同步，必须显式返回 SyncPolicyViolation 且 policy 码正确
        market.step(&mut |_| {}).expect("推进模拟失败");
        match market.market_debug_snapshot() {
            Err(engine::SessionError::SyncPolicyViolation(fault)) => {
                assert_eq!(fault.context.first().copied(), Some(expected_code));
            }
            other => panic!("expected SyncPolicyViolation under {policy:?}, got {other:?}"),
        }
    }
}
