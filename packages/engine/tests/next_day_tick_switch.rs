use engine::session::protocol::{CivilUpdateKind, ProtocolSession};
use engine::{
    BetweenKindDistribution, CivilDate, DayTickTiming, FloatAllocation, GameConfig, HotParams,
    InstParams, Money, NpcSetup, RetailParams, SecurityCategory, SessionSetup, StockCode,
    StockExchange, StockSpec, StrategyParams, WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn small_setup() -> SessionSetup {
    let mut config = GameConfig::proposed_defaults();
    config.price_cage_enabled = false;
    SessionSetup {
        stocks: vec![StockSpec {
            code: StockCode("600101".into()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1000),
            tick: Money::from_cents(1),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            total_shares: 10_000_000,
            float_shares: 5_000_000,
        }],
        npcs: NpcSetup {
            retail_count: 6,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(20_000_000),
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
                order_size: 1000,
            },
            hot: HotParams {
                lookback: 5,
                trend_threshold: 0.02,
                order_size: 1000,
            },
        },
        ticks_per_day: 20,
        auction_ticks: 3,
        closing_auction_ticks: 2,
        history_len: 16,
        t1_enabled: true,
        float_allocation: FloatAllocation {
            between_kinds: BetweenKindDistribution::Percentage {
                retail: 0.5,
                inst: 0.4,
                hot: 0.1,
            },
            within_kind: WithinKindDistribution::Random,
        },
        start_date: CivilDate::from_ymd(2030, 1, 2).expect("合法交易日"),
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

fn restore_at_second_open() -> ProtocolSession {
    let setup = small_setup();
    let mut session = ProtocolSession::new(setup, 42).expect("创建测试会话失败");

    // 1. 第 1 日运行若干拍，预约次日切换为 60 ticks/日（放大 3 倍，模拟 1m -> 10s / 1s 切换）
    for _ in 0..5 {
        session.step_frame().expect("第 1 日前期推进失败");
    }
    let next_timing = DayTickTiming {
        ticks_per_day: 60,
        auction_ticks: 9,
        closing_auction_ticks: 6,
    };
    session
        .schedule_next_day_timing(next_timing)
        .expect("预约次日 tick 粒度失败");
    let mid_timing = session.snapshot_day_timing();
    assert_eq!(mid_timing.ticks_per_day, 20);
    assert_eq!(mid_timing.day_start_tick, 0);
    assert_eq!(mid_timing.pending_next_day, Some(next_timing));

    // 2. 第 1 日仍按原 20 ticks 收盘
    for _ in 5..20 {
        session.step_frame().expect("第 1 日收尾推进失败");
    }
    assert_eq!(session.tick(), 20);

    // 3. 第 1 日自然日日结：CivilRefresh.ticks_per_day 为已结算日（20），snapshot.day_timing 已切为次日（60）
    let update1 = session.end_civil_day_update().expect("第 1 日日结失败");
    assert!(update1.kinds.contains(&CivilUpdateKind::AfterClose));
    assert_eq!(update1.tick, 20);
    assert_eq!(update1.refresh.ticks_per_day, 20);
    assert_eq!(update1.refresh.intraday.len(), 20);
    let timing_after_d1 = update1
        .refresh
        .snapshot
        .day_timing
        .expect("快照必须携带 day_timing");
    assert_eq!(timing_after_d1.ticks_per_day, 60);
    assert_eq!(timing_after_d1.auction_ticks, 9);
    assert_eq!(timing_after_d1.closing_auction_ticks, 6);
    assert_eq!(timing_after_d1.day_start_tick, 20);
    assert_eq!(timing_after_d1.pending_next_day, None);

    // 4. 在 tick=20、ticks_per_day=60（20 % 60 != 0）的日终存档点保存并恢复，必须成功
    let saved = session.save().expect("保存日终存档失败");
    assert_eq!(saved.snapshot.tick, 20);
    assert_eq!(saved.setup.ticks_per_day, 60);
    assert_eq!(saved.day_start_tick, Some(20));
    assert_eq!(saved.day_index, Some(1));
    let restored = ProtocolSession::restore(&saved).expect("跨粒度日终存档恢复失败");
    assert_eq!(restored.tick(), 20);
    assert_eq!(restored.snapshot_day_timing().day_start_tick, 20);
    assert_eq!(restored.snapshot_day_timing().ticks_per_day, 60);

    restored
}

const THIRTY_TICKS: DayTickTiming = DayTickTiming {
    ticks_per_day: 30,
    auction_ticks: 6,
    closing_auction_ticks: 3,
};

#[test]
fn aligned_switch_after_restore_applies_before_first_frame() {
    // 复现开盘前立即预约的旧场景。日内已过零秒，同时对齐 60 拍和 30 拍两种粒度。
    let mut restored = restore_at_second_open();
    restored.schedule_next_day_timing(THIRTY_TICKS).unwrap();
    restored.step_frame().unwrap();
    let timing = restored.snapshot_day_timing();
    assert_eq!(timing.ticks_per_day, 30);
    assert_eq!(timing.day_start_tick, 20);
    assert_eq!(timing.pending_next_day, None);
    for _ in 1..30 {
        assert!(!restored.civil_day_ready().unwrap());
        restored.step_frame().unwrap();
    }
    assert!(restored.civil_day_ready().unwrap());
    assert_eq!(restored.tick(), 50);
    let update = restored.end_civil_day_update().unwrap();
    assert_eq!(update.refresh.ticks_per_day, 30);
    assert_eq!(update.refresh.intraday.len(), 30);
    assert_eq!(
        update.refresh.snapshot.day_timing.unwrap().day_start_tick,
        50
    );
}

#[test]
fn in_game_next_day_tick_granularity_switch_and_save_restore() {
    let mut restored = restore_at_second_open();
    // 第 59 拍后离收盘还差一拍，已过的 59 × 255 秒不对齐新步长 510 秒。
    // 此时预约才能覆盖必须到次日生效的路径，第二日仍按 60 拍完整推进。
    for _ in 0..59 {
        restored.step_frame().expect("第 2 日按 60 ticks 推进失败");
    }
    restored
        .schedule_next_day_timing(THIRTY_TICKS)
        .expect("预约第 3 日粒度失败");
    assert_eq!(
        restored.snapshot_day_timing().pending_next_day,
        Some(THIRTY_TICKS)
    );
    restored.step_frame().expect("第 2 日第 60 拍推进失败");
    assert!(restored.civil_day_ready().unwrap());
    assert_eq!(restored.tick(), 80);
    let update2 = restored.end_civil_day_update().expect("第 2 日日结失败");
    assert_eq!(update2.tick, 80);
    assert_eq!(update2.refresh.ticks_per_day, 60);
    assert_eq!(update2.refresh.intraday.len(), 60);
    let timing_after_d2 = update2
        .refresh
        .snapshot
        .day_timing
        .expect("第 2 日日结快照必须携带 day_timing");
    assert_eq!(timing_after_d2.ticks_per_day, 30);
    assert_eq!(timing_after_d2.day_start_tick, 80);
    assert_eq!(timing_after_d2.pending_next_day, None);
}
