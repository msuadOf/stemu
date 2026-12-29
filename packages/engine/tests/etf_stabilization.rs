//! 宽基 ETF、做市商、平准基金（国家队）与分钟级 Tick 端到端集成测试。
//!
//! 覆盖：
//! 1. 配置防御式校验（权重和、代码前缀双向约束、平准基金必须绑定 ETF）。
//! 2. 开局专户开立与 ETF 流通盘守恒。
//! 3. 真实 Runtime 撮合中 ETF 卖出免征印花税、做市商双边挂单与 IOPV 快照投影。
//! 4. 平准基金运行态、日终 EMA 锚更新、存档恢复与损坏档拒绝。
//! 5. 分钟级 Tick（255 ticks/day：15 开盘 + 237 连续 + 3 收盘）完整交易日验证。

use engine::{
    AccountId, BetweenKindDistribution, CivilDate, EtfConstituentWeight, EtfMarketConfig,
    FloatAllocation, GameConfig, GameSession, HotParams, InstParams, Intent, LimitPrice, Money,
    NpcSetup, RetailParams, SecurityCategory, SessionError, SessionSetup, Side,
    StabilizationFundConfig, StabilizationMode, StabilizationPreset, StockCode, StockExchange,
    StockSpec, StrategyParams, TradingPhase, WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn build_etf_setup(
    ticks_per_day: u64,
    auction_ticks: u64,
    closing_auction_ticks: u64,
) -> SessionSetup {
    let stocks = vec![
        StockSpec {
            code: StockCode("600101".to_string()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 100_000_000,
            float_shares: 10_000_000,
        },
        StockSpec {
            code: StockCode("002156".to_string()),
            exchange: StockExchange::Shenzhen,
            initial_price: Money::from_cents(2000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 50_000_000,
            float_shares: 5_000_000,
        },
        StockSpec {
            code: StockCode("510300".to_string()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(400),
            category: SecurityCategory::BroadMarketEtf,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 50_000_000,
            float_shares: 20_000_000,
        },
    ];
    let etf_market = EtfMarketConfig {
        etf_code: StockCode("510300".to_string()),
        constituents: vec![
            EtfConstituentWeight {
                code: StockCode("600101".to_string()),
                weight_bp: 5000,
            },
            EtfConstituentWeight {
                code: StockCode("002156".to_string()),
                weight_bp: 5000,
            },
        ],
        hedging_enabled: true,
    };
    let stabilization_fund = StabilizationFundConfig::from_preset(
        StockCode("510300".to_string()),
        StabilizationPreset::Standard,
        Money::from_cents(1_000_000_000),
        1_000_000,
    );

    SessionSetup {
        runtime_sync_policy: engine::RuntimeSyncPolicy::EveryTick,
        stocks,
        company_operations: None,
        groups: Vec::new(),
        company_system: None,
        dividend_tax_mode: None,
        flat_withholding_bp: None,
        rights_offering_enabled: false,
        issuer_repurchase_enabled: false,
        par_value_per_share: None,
        auto_corporate_foundation: false,
        report_frequency: None,
        npcs: NpcSetup {
            retail_count: 12,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(50_000_000),
        },
        config: GameConfig::new(
            0.00025,
            Money::from_cents(500),
            0.0005,
            0.10,
            0.10,
            false,
            100,
            Money::from_cents(100_000_000),
        )
        .expect("合法默认费用配置"),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.5,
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
        ticks_per_day,
        auction_ticks,
        closing_auction_ticks,
        history_len: 20,
        t1_enabled: true,
        float_allocation: FloatAllocation {
            between_kinds: BetweenKindDistribution::Percentage {
                retail: 0.5,
                inst: 0.4,
                hot: 0.1,
            },
            within_kind: WithinKindDistribution::Random,
        },
        start_date: CivilDate::from_ymd(2030, 1, 2).expect("2030-01-02 为有效开市交易日"),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
        etf_market: Some(etf_market),
        stabilization_fund: Some(stabilization_fund),
    }
}

#[test]
fn setup_validation_rejects_invalid_etf_and_stabilization_configs() {
    // 1. 权重之和 != 10000 bp 必须拒绝
    let mut bad_weight = build_etf_setup(255, 15, 3);
    bad_weight.etf_market.as_mut().unwrap().constituents[0].weight_bp = 4000;
    assert!(matches!(
        GameSession::new(bad_weight, 42),
        Err(SessionError::InvalidSetup(_))
    ));

    // 2. 未启用宽基 ETF 却启用平准基金必须拒绝
    let mut stab_without_etf = build_etf_setup(255, 15, 3);
    stab_without_etf.etf_market = None;
    assert!(matches!(
        GameSession::new(stab_without_etf, 42),
        Err(SessionError::InvalidSetup(_))
    ));

    // 3. 普通股代码标注 BroadMarketEtf 必须拒绝
    let mut bad_code_category = build_etf_setup(255, 15, 3);
    bad_code_category.stocks[0].category = SecurityCategory::BroadMarketEtf;
    assert!(matches!(
        GameSession::new(bad_code_category, 42),
        Err(SessionError::InvalidSetup(_))
    ));
}

#[test]
fn etf_hedging_view_tracks_setup_across_snapshots_and_restore() {
    for enabled in [false, true] {
        let mut setup = build_etf_setup(255, 15, 3);
        setup.stabilization_fund = None;
        setup.etf_market.as_mut().unwrap().hedging_enabled = enabled;
        let mut game = GameSession::new(setup, 42).unwrap();

        assert_eq!(game.snapshot().etf_market.unwrap().hedging_enabled, enabled);
        game.step().unwrap();
        let runtime = game.runtime_snapshot().etf_market.unwrap();
        assert_eq!(runtime.hedging_enabled, enabled);
        let saved = game.save().unwrap();
        assert_eq!(
            saved.setup.etf_market.as_ref().unwrap().hedging_enabled,
            enabled
        );
        let restored = GameSession::restore(&saved).unwrap();
        assert_eq!(restored.snapshot().etf_market.unwrap(), runtime);
    }
}

#[test]
fn etf_float_allocation_is_conserved_across_special_accounts_and_npcs() {
    let setup = build_etf_setup(255, 15, 3);
    let session = GameSession::new(setup.clone(), 42).expect("合法 ETF + 平准基金配置必须建局成功");
    let catalog = setup.stock_catalog().unwrap();
    let etf_id = catalog.id("510300").unwrap();
    let snap = session.snapshot();
    let saved = session.save().expect("开局存档投影成功");

    let mut total_etf_shares: u64 = 0;
    for acc_snap in saved.snapshot.accounts.values() {
        if let Some(pos) = acc_snap.positions.get(&etf_id) {
            total_etf_shares += u64::from(pos.qty);
        }
    }
    assert_eq!(
        total_etf_shares, 20_000_000,
        "ETF 做市商 + 平准基金 + 普通 NPC 的初始份额必须严格守恒等于 float_shares"
    );
    let init_alloc = session
        .initial_allocation()
        .expect("含 ETF 专户的新局 initial_allocation 守恒校验必须通过");
    assert!(init_alloc.stocks.iter().all(|s| s.unallocated_shares == 0));

    let etf_view = snap.etf_market.expect("快照必须暴露 ETF IOPV 视图");
    assert_eq!(etf_view.code, StockCode("510300".to_string()));
    assert_eq!(etf_view.iopv, Money::from_cents(400));
    assert_eq!(
        etf_view.market_maker_inventory, 0,
        "基金公司零自有库存：开局不持有任何 ETF"
    );

    let stab_view = snap
        .stabilization_fund
        .expect("快照必须暴露平准基金状态视图");
    assert_eq!(stab_view.mode, StabilizationMode::Idle);
    assert_eq!(stab_view.anchor_price, Money::from_cents(400));
    assert_eq!(stab_view.shares, 1_000_000);
    assert_eq!(stab_view.cash, Money::from_cents(1_000_000_000));
}

#[test]
fn minute_tick_trading_day_runs_market_maker_and_roundtrips_save_slot() {
    // 分钟级 Tick 预设：255 ticks/day（15 开盘窗口 = 10 申报 + 5 静默；237 连续竞价；3 收盘竞价）
    let setup = build_etf_setup(255, 15, 3);
    let catalog = setup.stock_catalog().unwrap();
    let etf_id = catalog.id("510300").unwrap();

    let mut setup = setup;
    // 玩家需有足够现金买入 1 整篮 ETF（100 万份 × 4.40 元）
    setup.config.starting_cash = Money::from_cents(10_000_000_000);
    let mut session = GameSession::new(setup, 7).expect("分钟级 Tick 建局必须成功");
    assert_eq!(session.phase(), TradingPhase::CallAuction);

    // 推进至连续竞价（前 15 tick 为开盘集合竞价与盘前静默）
    for _ in 0..16 {
        session.step().expect("开盘与首拍连续竞价步进成功");
    }
    assert_eq!(session.phase(), TradingPhase::Continuous);

    // 基金公司零库存、不做常驻双边报价：玩家挂出 1 整篮（100 万份）溢价买单，基金公司应铸造整篮并卖出成交
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: etf_id,
                side: Side::Buy,
                price: LimitPrice::Fixed(Money::from_cents(440)),
                qty: 1_000_000,
            },
        )
        .expect("玩家买入 ETF 意图入队成功");

    for _ in 0..10 {
        session.step().expect("连续竞价步进成功");
    }
    let snap_mid = session.snapshot();
    let player_etf_qty = snap_mid
        .accounts
        .get(&AccountId(0))
        .and_then(|a| a.positions.get(&etf_id))
        .map_or(0, |p| p.qty);
    assert_eq!(
        player_etf_qty, 1_000_000,
        "玩家的整篮溢价买单应由基金公司铸造整篮承接成交"
    );

    // 跑完剩余当日 ticks 直至日终
    while session.tick() < 255 {
        session.step().expect("完整分钟级交易日步进成功");
    }
    assert_eq!(session.day(), 1, "跑满 255 ticks 后应完成第 1 个交易日日结");

    // 存档 → 恢复闭环校验
    let saved = session.save().expect("日终存档成功");
    assert!(saved.etf_market_maker.is_some());
    assert!(saved.stabilization_state.is_some());

    let restored = GameSession::restore(&saved).expect("带 ETF 与平准基金的存档恢复必须成功");
    let restored_snap = restored.snapshot();
    assert!(restored_snap.etf_market.is_some());
    assert!(restored_snap.stabilization_fund.is_some());

    // 篡改存档（删除 stabilization_state 但保留 setup.stabilization_fund）必须显式拒绝
    let mut corrupted = saved.clone();
    corrupted.stabilization_state = None;
    assert!(matches!(
        GameSession::restore(&corrupted),
        Err(SessionError::InvalidSave(_))
    ));
}

/// 先由平准基金挂出卖单，玩家只买一手。下一日反向成交，余单到期。
#[test]
fn fund_amounts_follow_partial_fills_and_survive_restore() {
    // 固定一名静默持有人。锚只驱动基金按 400 分挂单，避免溢价触发通道申购。
    let mut setup = build_etf_setup(255, 15, 3);
    setup.npcs.retail_count = 1;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.strategy_params.retail.arrival_rate = 0.0;
    setup
        .stabilization_fund
        .as_mut()
        .unwrap()
        .anchor_drop_trigger_bp = -250;
    let mut game = GameSession::new(setup, 7).unwrap();
    let code = game.stock_id("510300").unwrap();
    let id = game
        .account_roster()
        .into_iter()
        .find(|id| game.account(*id).unwrap().kind() == engine::AccountKind::StabilizationFund)
        .unwrap();
    let mut total = [0i64; 2];
    for (anchor, side) in [(300, Side::Buy), (407, Side::Sell)] {
        let mut save = game.save().unwrap();
        save.stabilization_state.as_mut().unwrap().anchor_price = Money::from_cents(anchor);
        game = GameSession::restore(&save).unwrap();
        let mut day = [0i64; 2];
        for tick in 1..=255 {
            if tick == 19 {
                game.enqueue_player_intent(
                    AccountId(0),
                    Intent::PlaceLimit {
                        code,
                        side,
                        price: LimitPrice::Fixed(Money::from_cents(400)),
                        qty: 100,
                    },
                )
                .unwrap();
            }
            for event in game.step().unwrap() {
                if let engine::Event::Trade {
                    maker,
                    taker,
                    price,
                    qty,
                    ..
                } = event
                {
                    for (k, owner) in [taker, maker].into_iter().enumerate() {
                        if owner == id {
                            let gross = price.cents() * qty as i64;
                            day[k] += gross;
                            total[k] += gross;
                        }
                    }
                }
            }
            let v = game.runtime_snapshot().stabilization_fund.unwrap();
            assert_eq!(
                [v.daily_buy_amount.cents(), v.daily_sell_amount.cents()],
                day,
                "第 {tick} 拍当日成交"
            );
            assert_eq!(
                [v.total_buy_amount.cents(), v.total_sell_amount.cents()],
                total,
                "第 {tick} 拍累计成交"
            );
        }
        assert_eq!(
            day,
            if side == Side::Buy {
                [0, 40000]
            } else {
                [40000, 0]
            }
        );
        let saved = game.save().unwrap();
        let restored = GameSession::restore(&saved).unwrap();
        assert_eq!(
            restored.snapshot().stabilization_fund,
            game.snapshot().stabilization_fund
        );
        game.end_civil_day().unwrap();
    }
}

#[test]
fn legacy_estimates_never_become_turnover() {
    let session = GameSession::new(build_etf_setup(255, 15, 3), 7).unwrap();
    let mut save = session.save().unwrap();
    let mut wire = serde_json::to_value(&save).unwrap();
    // SaveSnapshot 不持久化派生视图，旧版估算只从运行态迁移。
    assert!(wire["snapshot"].get("stabilization_fund").is_none());
    let old = &mut wire["stabilization_state"];
    for key in ["turnover_day", "partial_turnover", "daily_buy_amount"] {
        old.as_object_mut().unwrap().remove(key);
    }
    for key in [
        "total_buy_amount",
        "total_sell_amount",
        "daily_sell_amount",
        "daily_buy_spent",
    ] {
        old[key] = "13724100".into();
    }
    save = serde_json::from_value(wire).unwrap();
    let migrated = GameSession::restore(&save).unwrap();
    let f = migrated.snapshot().stabilization_fund.unwrap();
    assert_eq!(
        [
            f.daily_buy_amount,
            f.daily_sell_amount,
            f.total_buy_amount,
            f.total_sell_amount
        ],
        [Money::ZERO; 4]
    );
    let next = migrated.save().unwrap();
    assert_eq!(
        next.stabilization_state
            .as_ref()
            .unwrap()
            .daily_buy_spent
            .cents(),
        13724100
    );
    assert_eq!(serde_json::to_value(&f).unwrap()["partial_turnover"], true);
    assert_eq!(
        GameSession::restore(&next)
            .unwrap()
            .snapshot()
            .stabilization_fund,
        Some(f)
    );
}

#[test]
fn invalid_fund_turnover_is_rejected() {
    let game = GameSession::new(build_etf_setup(255, 15, 3), 7).unwrap();
    for (day, total) in [(1, 0), (-1, 0), (0, -1)] {
        let mut save = game.save().unwrap();
        let state = save.stabilization_state.as_mut().unwrap();
        state.daily_buy_amount = Money::from_cents(day);
        state.total_buy_amount = Money::from_cents(total);
        assert!(matches!(
            GameSession::restore(&save),
            Err(SessionError::InvalidSave(_))
        ));
    }
}

/// 延迟镜像仍逐拍提交成交回单，日终整态刷新不能重算同一笔。
#[test]
fn deferred_mirrors_count_each_real_fund_fill_once() {
    for policy in [
        engine::RuntimeSyncPolicy::OnDemand,
        engine::RuntimeSyncPolicy::DayEnd,
    ] {
        let mut setup = build_etf_setup(255, 15, 3);
        setup.runtime_sync_policy = policy;
        let mut saved = GameSession::new(setup, 7).unwrap().save().unwrap();
        saved.stabilization_state.as_mut().unwrap().anchor_price = Money::from_cents(300);
        let mut game = GameSession::restore(&saved).unwrap();
        let id = game
            .account_roster()
            .into_iter()
            .find(|id| game.account(*id).unwrap().kind() == engine::AccountKind::StabilizationFund)
            .unwrap();
        let mut gross = 0;
        for _ in 1..=255 {
            for event in game.step().unwrap() {
                if let engine::Event::Trade {
                    maker, price, qty, ..
                } = event
                {
                    if maker == id {
                        gross += price.cents() * qty as i64;
                    }
                }
            }
            let fund = game.runtime_snapshot().stabilization_fund.unwrap();
            assert_eq!(fund.total_sell_amount.cents(), gross);
            assert_eq!(fund.daily_sell_amount.cents(), gross);
        }
        assert!(gross > 0);
    }
}
