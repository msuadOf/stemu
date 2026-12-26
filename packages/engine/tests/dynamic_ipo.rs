//! 盘中动态 IPO 新股挂牌集成测试：校验边界门禁、股本守恒、既有 StockId 不漂移、
//! 真实撮合建 K（无虚假 360 日前史）以及存档/恢复闭环。

use engine::{
    AccountId, AccountKind, BetweenKindDistribution, CivilDate, GameConfig, GameSession,
    HotParams, InstParams, Intent, LimitPrice, Money, NpcSetup, RetailParams, SecurityCategory,
    SessionSetup, Side, StockCode, StockExchange, StockSpec, StrategyParams,
    WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn base_setup() -> SessionSetup {
    SessionSetup {
        stocks: vec![
            StockSpec {
                code: StockCode("600101".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1000),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 100_000_000,
                float_shares: 50_000_000,
            },
            StockSpec {
                code: StockCode("002156".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(2000),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 100_000_000,
                float_shares: 25_000_000,
            },
        ],
        npcs: NpcSetup {
            retail_count: 10,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(50_000_000),
        },
        config: GameConfig::proposed_defaults(),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.6,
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
        ticks_per_day: 255,
        auction_ticks: 15,
        closing_auction_ticks: 3,
        history_len: 30,
        t1_enabled: true,
        float_allocation: FloatAllocation {
            between_kinds: BetweenKindDistribution::Percentage {
                retail: 0.5,
                inst: 0.4,
                hot: 0.1,
            },
            within_kind: WithinKindDistribution::Random,
        },
        start_date: CivilDate::from_ymd(2030, 1, 2).unwrap(),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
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

use engine::FloatAllocation;

fn ipo_spec(code: &str) -> StockSpec {
    StockSpec {
        code: StockCode(code.into()),
        exchange: StockExchange::Shanghai,
        initial_price: Money::from_cents(1500),
        tick: Money::from_cents(1),
        category: SecurityCategory::MainBoard,
        limit_pct: 0.10,
        total_shares: 100_000_000,
        float_shares: 30_000_000,
    }
}

#[test]
fn list_stock_after_day1_trades_conserves_shares_and_roundtrips_save() {
    let setup = base_setup();
    let mut session = GameSession::new(setup, 42).expect("初始化会话必须成功");
    let old_002156 = session.stock_id("002156").unwrap();
    let old_600101 = session.stock_id("600101").unwrap();

    // 跑完第 1 天并日结进入第 2 天开盘前
    for _ in 0..255 {
        session.step().unwrap();
    }
    session.end_civil_day().expect("第 1 日日结必须成功");
    assert_eq!(session.day(), 1);
    assert_eq!(session.day_tick(), 0);
    assert!(session.is_at_pre_open_boundary());

    // 非法门禁：代码 <= 最大既有代码（600101）、股本超额、ETF 代码均须显式拒绝
    assert!(session.list_stock(ipo_spec("600001"), &[]).is_err());
    assert!(session
        .list_stock(ipo_spec("605901"), &[(AccountId(0), 80_000_000)])
        .is_err());
    let etf = StockSpec {
        code: StockCode("605902".into()),
        category: SecurityCategory::BroadMarketEtf,
        ..ipo_spec("605902")
    };
    assert!(session.list_stock(etf, &[]).is_err());

    // 合法动态挂牌 605901：创始人 7000 万 + 公众流通 3000 万 = 1 亿总股本
    let ipo_id = session
        .list_stock(ipo_spec("605901"), &[(AccountId(0), 70_000_000)])
        .expect("动态挂牌 605901 必须成功");

    // 既有 StockId 严格不漂移
    assert_eq!(session.stock_id("002156").unwrap(), old_002156);
    assert_eq!(session.stock_id("600101").unwrap(), old_600101);
    assert_eq!(session.stock_id("605901").unwrap(), ipo_id);

    // 筹码守恒：玩家 7000 万 + NPC 3000 万 == 1 亿
    let player_shares = session
        .account(AccountId(0))
        .and_then(|a| a.position(&ipo_id))
        .map_or(0, |p| p.qty());
    assert_eq!(player_shares, 70_000_000);
    let mut npc_total: u64 = 0;
    for raw_id in 1..=13u64 {
        if let Some(acc) = session.account(AccountId(raw_id)) {
            if let Some(pos) = acc.position(&ipo_id) {
                npc_total = npc_total.saturating_add(pos.qty());
            }
        }
    }
    assert_eq!(npc_total, 30_000_000);
    let snap0 = session.snapshot();
    // 无 360 日虚假前史
    assert_eq!(snap0.daily_candles[&ipo_id].len(), 0);
    assert_eq!(snap0.daily_candles[&old_600101].len(), 361);

    // 上市当日开盘前立即存档并恢复通过严格校验
    let saved_pre_open = session.save().expect("上市开盘前存档成功");
    let restored_pre_open = GameSession::restore(&saved_pre_open).expect("上市开盘前恢复成功");
    assert_eq!(restored_pre_open.stock_id("605901"), Some(ipo_id));
    assert_eq!(
        restored_pre_open.snapshot().daily_candles[&ipo_id].len(),
        0
    );

    // 推进进入连续竞价，盘中禁止再挂牌，并验证玩家可在订单簿真实挂单成交
    for _ in 0..16 {
        session.step().unwrap();
    }
    assert!(session.list_stock(ipo_spec("605902"), &[]).is_err());

    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: ipo_id,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(1650)),
                qty: 100,
            },
        )
        .expect("在 IPO 新股订单簿下单必须受理");

    // 跑完上市首日并完成日结
    while session.day() == 1 {
        session.step().unwrap();
    }
    session.end_civil_day().expect("上市首日日结必须成功");
    assert_eq!(session.day(), 2);

    let snap_after = session.snapshot();
    // 首日仅生成 1 根真实日 K
    assert_eq!(snap_after.daily_candles[&ipo_id].len(), 1);
    assert_eq!(snap_after.daily_candles[&old_600101].len(), 362);

    // 上市首日收盘后存档并恢复闭环
    let saved_after = session.save().expect("上市首日收盘存档成功");
    let restored_after = GameSession::restore(&saved_after).expect("上市首日收盘恢复成功");
    assert_eq!(restored_after.snapshot().daily_candles[&ipo_id].len(), 1);
    let restored_player_acc = restored_after.account(AccountId(0)).unwrap();
    assert!(
        restored_player_acc.kind() == AccountKind::Player
            && restored_player_acc.position(&ipo_id).map_or(0, |p| p.qty()) >= 70_000_000
    );
}

/// 回归：动态 IPO 新股（如 605901）跨过 2030-08-15~08-31 半年报披露窗口（含 2030-08-21）时，
/// 机构 NPC 重估必须具备本公司前史年报锚点，不得触发 CIVIL_DAY_SETTLEMENT_FAILED / fault[1203]。
#[test]
fn dynamic_ipo_survives_half_year_report_disclosure_without_fault_1203() {
    let mut setup = base_setup();
    setup.start_date = CivilDate::from_ymd(2030, 8, 14).unwrap();
    setup.ticks_per_day = 24;
    setup.auction_ticks = 6;
    setup.closing_auction_ticks = 2;

    let mut session = GameSession::new(setup, 42).expect("初始化会话必须成功");
    let ipo_id = session
        .list_stock(ipo_spec("605901"), &[(AccountId(0), 70_000_000)])
        .expect("动态挂牌 605901 必须成功");

    // 确认挂牌后公开库已合并本公司前史年报（避免季报/半年报重估报 NoOwnAnnualMaterial / fault[1203]）。
    let pre_save = session.save().expect("挂牌后立即存档成功");
    let pre_lib = pre_save.public_library.save();
    let has_ipo_annual = pre_lib.reports.iter().any(|r| {
        r.reports.kind == engine::accounting::reports::ReportKind::Annual
            && r.company.0 == 2
    });
    assert!(has_ipo_annual, "动态 IPO 挂牌后公开库必须包含本公司前史年报");

    // 连续推进覆盖整个 2030-08-15 ~ 2030-08-31 半年报窗口（含 2030-08-21）
    while session.civil_date() <= CivilDate::from_ymd(2030, 9, 1).unwrap() {
        let start_day = session.day();
        if session.is_at_pre_open_boundary() {
            while session.day() == start_day {
                session.step().expect("推进交易日不得失败");
            }
        }
        session
            .end_civil_day()
            .unwrap_or_else(|err| panic!("日期 {:?} 日结失败：{err}", session.civil_date()));
    }

    let saved = session.save().expect("跨过半年报窗口后存档必须成功");
    let restored = GameSession::restore(&saved).expect("跨过半年报窗口后读档必须成功");
    assert_eq!(restored.stock_id("605901"), Some(ipo_id));
}
