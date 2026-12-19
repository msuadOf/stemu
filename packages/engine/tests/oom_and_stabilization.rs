//! 回归验证两项生产缺陷：
//! 1. MAX 加速下异步归档回执持续 Stale 时，`archive_terminal_plans` 模式下日结后立即释放
//!    已结算非玩家交割单，防止 `SaveSlot` 在长局（135+ 交易日）膨胀至 GB 级触发 WASM 2GiB OOM；
//! 2. 生产 runtime 路径（`runtime_mirror::installed_market_close`）日结时必须调用
//!    `on_etf_and_stabilization_day_end()` 重置平准基金当日预算并更新 20 日 EMA 锚定均价，
//!    防止平准基金仅在第 1 日工作、第 2 日起永久静默。

use engine::session::protocol::ProtocolSession;
use engine::setup_schema::{
    default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
};
use engine::{
    AccountId, BetweenKindDistribution, CivilDate, FloatAllocation, GameConfig, HotParams,
    InstParams, Money, NpcSetup, RetailParams, SecurityCategory, SessionSetup, StockCode,
    StockExchange, StockSpec, StrategyParams, WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn default_market_setup() -> SessionSetup {
    let config = GameConfig::proposed_defaults();
    SessionSetup {
        stocks: vec![
            StockSpec {
                code: StockCode("600101".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1000),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 1_000_000_000,
                float_shares: 500_000_000,
            },
            StockSpec {
                code: StockCode("002156".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(2000),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 1_000_000_000,
                float_shares: 500_000_000,
            },
            StockSpec {
                code: StockCode("300260".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(1500),
                tick: Money::from_cents(1),
                category: SecurityCategory::ChiNext,
                limit_pct: 0.20,
                total_shares: 1_000_000_000,
                float_shares: 500_000_000,
            },
            StockSpec {
                code: StockCode("600610".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(800),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 1_000_000_000,
                float_shares: 500_000_000,
            },
            StockSpec {
                code: StockCode("000812".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(400),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 1_000_000_000,
                float_shares: 500_000_000,
            },
        ],
        npcs: NpcSetup {
            retail_count: 8,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(50_000_000),
        },
        config,
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.4,
                order_size_mean: 200,
                chase_prob: 0.3,
            },
            inst: InstParams {
                margin: 0.03,
                order_size: 10_000,
            },
            hot: HotParams {
                lookback: 5,
                trend_threshold: 0.02,
                order_size: 5_000,
            },
        },
        ticks_per_day: 255,
        auction_ticks: 15,
        closing_auction_ticks: 3,
        history_len: 20,
        t1_enabled: true,
        float_allocation: FloatAllocation {
            between_kinds: BetweenKindDistribution::Percentage {
                retail: 0.45,
                inst: 0.53,
                hot: 0.02,
            },
            within_kind: WithinKindDistribution::Random,
        },
        start_date: CivilDate::from_ymd(2030, 1, 2).expect("valid date"),
        simulation_policy_id: SIMULATION_POLICY_ID.to_owned(),
        runtime_sync_policy: engine::RuntimeSyncPolicy::EveryTick,
        company_operations: None,
        report_frequency: None,
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        auto_corporate_foundation: false,
        par_value_per_share: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        groups: Vec::new(),
        etf_market: None,
        stabilization_fund: None,
    }
}

#[test]
fn archive_mode_evicts_npc_receipts_even_when_async_receipts_are_stale() {
    let schema = new_game_setup_schema();
    let mut values = default_setup_values(&schema);
    values.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    values.insert("company.enabled".to_owned(), SetupFieldValue::Bool(false));
    values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
    values.insert(
        "etf.stabilization_enabled".to_owned(),
        SetupFieldValue::Bool(true),
    );
    let mut resolved = resolve_new_game_setup(default_market_setup(), &values).expect("解析 setup 失败");
    resolved.ticks_per_day = 30;
    resolved.auction_ticks = 3;
    resolved.closing_auction_ticks = 2;
    let mut session = ProtocolSession::new(resolved, 42).expect("创建会话失败");
    session.set_plan_archive(true);

    // 连续推进 4 个交易日，故意不调用 release_archived_save（模拟 MAX 加速下异步回执全部 Stale）
    let mut trading_days = 0;
    let mut max_npc_receipt_days: usize = 0;
    while trading_days < 4 {
        if session.civil_day_ready().expect("检查日结就绪失败") {
            let _ = session.end_civil_day_update().expect("休市日日结失败");
            continue;
        }
        trading_days += 1;
        while !session.civil_day_ready().expect("检查日结就绪失败") {
            session.step_frame().expect("推进 tick 失败");
        }
        let _ = session.end_civil_day_update().expect("交易日日结失败");
        let saved = session.save().expect("导出存档失败");
        // 统计存档中所有非玩家交割单覆盖的自然日数：每份日终存档最多只应含当日（<= 1 日），不得跨日累积
        let mut npc_dates = std::collections::BTreeSet::new();
        for (account, rows) in &saved.personal_trade_confirmations {
            if *account != AccountId(0) {
                for row in rows {
                    npc_dates.insert(row.civil_date);
                }
            }
        }
        max_npc_receipt_days = max_npc_receipt_days.max(npc_dates.len());
        assert!(
            npc_dates.len() <= 1,
            "第 {trading_days} 个交易日归档仍残余跨日非玩家交割单：{npc_dates:?}"
        );
        // 验证第 4 个交易日淘汰非玩家旧交割单后的日终存档依然可合法恢复
        if trading_days == 4 {
            ProtocolSession::restore(&saved).expect("淘汰非玩家旧交割单后的存档必须可正常恢复");
        }
    }
    assert_eq!(trading_days, 4);
    assert!(max_npc_receipt_days <= 1);
}

#[test]
fn stabilization_fund_resets_daily_counters_at_runtime_market_close() {
    let schema = new_game_setup_schema();
    let mut values = default_setup_values(&schema);
    values.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    values.insert("company.enabled".to_owned(), SetupFieldValue::Bool(false));
    values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
    values.insert(
        "etf.stabilization_enabled".to_owned(),
        SetupFieldValue::Bool(true),
    );
    values.insert(
        "etf.stabilization_preset".to_owned(),
        SetupFieldValue::String("Strong".to_owned()),
    );
    let mut resolved = resolve_new_game_setup(default_market_setup(), &values).expect("解析 setup 失败");
    resolved.ticks_per_day = 30;
    resolved.auction_ticks = 3;
    resolved.closing_auction_ticks = 2;
    let mut session = ProtocolSession::new(resolved, 7).expect("创建会话失败");

    // 跳过起始休市日（2030-01-01），进入第 1 个交易日
    while session.civil_day_ready().expect("检查日结就绪失败") {
        let _ = session.end_civil_day_update().expect("休市日日结失败");
    }

    // 完整跑完第 1 个交易日
    while !session.civil_day_ready().expect("检查日结就绪失败") {
        session.step_frame().expect("第 1 日推进失败");
    }
    // 生产 runtime 路径收盘安装后，on_etf_and_stabilization_day_end 必须已执行：
    // daily_buy_amount / daily_sell_amount 归零，mode 回归 Idle
    let snap_after_close = session.snapshot();
    let stab = snap_after_close
        .stabilization_fund
        .expect("必须启用平准基金视图");
    assert_eq!(
        stab.daily_buy_amount,
        Money::ZERO,
        "runtime 收盘安装后平准基金当日买入计数必须重置为 0，否则次日起永久失效"
    );
    assert_eq!(
        stab.daily_sell_amount,
        Money::ZERO,
        "runtime 收盘安装后平准基金当日卖出计数必须重置为 0"
    );
    assert_eq!(stab.mode, engine::etf::StabilizationMode::Idle);
}

#[test]
fn archive_mode_compacts_acquired_announcements_to_prevent_long_run_oom() {
    let schema = new_game_setup_schema();
    let mut values = default_setup_values(&schema);
    values.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    values.insert("company.enabled".to_owned(), SetupFieldValue::Bool(false));
    values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(true));
    values.insert(
        "etf.stabilization_enabled".to_owned(),
        SetupFieldValue::Bool(true),
    );
    let mut resolved = resolve_new_game_setup(default_market_setup(), &values).expect("解析 setup 失败");
    resolved.ticks_per_day = 30;
    resolved.auction_ticks = 3;
    resolved.closing_auction_ticks = 2;
    let mut session = ProtocolSession::new(resolved, 42).expect("创建会话失败");
    session.set_plan_archive(true);

    let mut trading_days = 0;
    let mut day2_info_bytes = 0usize;
    let mut day12_info_bytes = 0usize;
    let mut compacted_accounts = 0usize;
    while trading_days < 12 {
        if session.civil_day_ready().expect("检查日结就绪失败") {
            let _ = session.end_civil_day_update().expect("休市日日结失败");
            continue;
        }
        trading_days += 1;
        while !session.civil_day_ready().expect("检查日结就绪失败") {
            session.step_frame().expect("推进 tick 失败");
        }
        let _ = session.end_civil_day_update().expect("交易日日结失败");
        let saved = session.save().expect("导出存档失败");
        let info_bytes = serde_json::to_string(&saved.information_states)
            .expect("序列化 information_states 失败")
            .len();
        if trading_days == 2 {
            day2_info_bytes = info_bytes;
        }
        if trading_days == 12 {
            day12_info_bytes = info_bytes;
            compacted_accounts = saved
                .information_states
                .values()
                .filter(|state| !state.compacted_announcements().is_empty())
                .count();
            // 验证含 compacted_announcements 的日终存档可以完整恢复并继续推进下一交易日
            let mut restored =
                ProtocolSession::restore(&saved).expect("压缩公告水位后的存档必须可正常恢复");
            restored.set_plan_archive(true);
            while restored.civil_day_ready().expect("检查恢复日结就绪失败") {
                let _ = restored.end_civil_day_update().expect("恢复休市日日结失败");
            }
            restored.step_frame().expect("恢复后首拍推进必须成功");
        }
    }

    assert!(
        compacted_accounts > 0,
        "12 个交易日后必须已有 NPC 的历史公告被压缩为水位，实际 compacted_accounts=0"
    );
    // 压缩前 12 天 information_states 会随公告数线性膨胀 ~5-6 倍；压缩后必须保持 O(1) 有界
    assert!(
        day12_info_bytes <= day2_info_bytes.saturating_mul(2),
        "information_states 仍呈线性膨胀：day2={day2_info_bytes}B, day12={day12_info_bytes}B"
    );
}
