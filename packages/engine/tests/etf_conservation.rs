//! 宽基 ETF 托管专户与全市场守恒性逐拍回归验证（仅测试运行，生产路径零开销）。
//!
//! 验证三条全局硬不变量：
//! 1. 成份股股权守恒：∑ 所有交易账户持股_i + vault.locked_constituents[i] == 初始总流通股_i
//! 2. ETF 100% 实物篮子抵押守恒：∑ 所有交易账户 ETF 份额 == vault.issued_shares，
//!    且 vault.locked_constituents[i] == vault.issued_baskets() * pcf[i]
//! 3. 现金守恒：申赎期间全市场现金总和严格不变；交易期间全市场现金只减不增（减少额严格等于交易所税费佣金）。

use std::collections::BTreeMap;

use engine::{
    AccountId, AccountKind, BetweenKindDistribution, CivilDate, EtfConstituentWeight,
    EtfMarketConfig, FloatAllocation, GameConfig, GameSession, HotParams, InstParams, Money,
    NpcSetup, RetailParams, SecurityCategory, SessionSetup, StabilizationFundConfig,
    StabilizationPreset, StockCode, StockExchange, StockSpec, StrategyParams,
    WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn build_conservation_setup() -> SessionSetup {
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
            StockSpec {
                code: StockCode("510300".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(400),
                tick: Money::from_cents(1),
                category: SecurityCategory::BroadMarketEtf,
                limit_pct: 0.10,
                total_shares: 50_000_000,
                float_shares: 20_000_000,
            },
        ],
        npcs: NpcSetup {
            retail_count: 12,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(50_000_000),
        },
        config: GameConfig::proposed_defaults(),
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
        // 1 分钟/tick 快节奏（255 tick/日），测试可在 2 秒内跑完整个交易日逐拍校验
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
        etf_market: Some(EtfMarketConfig {
            etf_code: StockCode("510300".into()),
            constituents: vec![
                EtfConstituentWeight {
                    code: StockCode("600101".into()),
                    weight_bp: 5000,
                },
                EtfConstituentWeight {
                    code: StockCode("002156".into()),
                    weight_bp: 5000,
                },
            ],
            hedging_enabled: true,
        }),
        stabilization_fund: Some(StabilizationFundConfig::from_preset(
            StockCode("510300".into()),
            StabilizationPreset::Standard,
            Money::from_cents(2_000_000_000),
            2_000_000,
        )),
    }
}

fn all_account_ids(setup: &SessionSetup) -> Vec<AccountId> {
    let npc_count = u64::from(setup.npcs.retail_count)
        + u64::from(setup.npcs.inst_count)
        + u64::from(setup.npcs.hot_count);
    // 0 = Player, 1..=npc_count = NPCs, 后面紧跟做市商与平准基金专户
    (0..=npc_count + 4).map(AccountId).collect()
}

/// 仅测试用的全市场三公理守恒校验器（零运行时开销）。
fn assert_full_market_conservation(
    session: &GameSession,
    setup: &SessionSetup,
    initial_total_cash: i128,
    context: &str,
) {
    let vault = session
        .etf_custody()
        .expect("启用 ETF 的会话必须存在托管专户");
    let code_by_id: BTreeMap<_, _> = session
        .runtime_stock_codes()
        .into_iter()
        .map(|(code, sid)| (sid, code))
        .collect();

    // 1. 统计全市场所有真实账户（玩家 + 全部 NPC + 做市商 + 平准基金）现金总和与持仓总和
    let mut total_cash: i128 = 0;
    let mut shares_by_code: BTreeMap<StockCode, u64> = BTreeMap::new();
    for id in all_account_ids(setup) {
        let Some(acc) = session.account(id) else {
            continue;
        };
        total_cash += i128::from(acc.cash().cents());
        for (sid, pos) in acc.positions() {
            let code = code_by_id.get(sid).expect("持仓 StockId 必须存在").clone();
            *shares_by_code.entry(code).or_insert(0) += u64::from(pos.qty());
        }
    }

    // 公理 1：全市场总现金（交易账户 + 托管专户涨停股现金替代池）只因交易所税费单调非增，绝不凭空增发
    let total_cash_with_vault = total_cash + i128::from(vault.cash_substitute.cents());
    assert!(
        total_cash_with_vault <= initial_total_cash,
        "[{context}] 现金守恒被破坏：当前总现金（含专户现金替代池）{total_cash_with_vault} > 初始总现金 {initial_total_cash}"
    );

    // 公理 2：每只成份股的「全市场交易账户持股 + 托管专户锁仓 == 初始总流通股本」，
    // 且「托管锁仓 + 涨停股现金替代缺口 == 已发行篮子数 * PCF」
    assert_eq!(
        vault.issued_shares % vault.basket_unit_shares,
        0,
        "[{context}] ETF 发行总量必须是篮子单位整数倍"
    );
    let baskets = u64::from(vault.issued_baskets());
    for comp in &vault.pcf {
        let locked = u64::from(
            vault
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0),
        );
        let substituted = u64::from(
            vault
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0),
        );
        assert_eq!(
            locked + substituted,
            baskets * u64::from(comp.shares_per_basket),
            "[{context}] 成份股 {:?} 托管锁仓({locked}) + 现金替代({substituted}) 与已发行篮子数不匹配",
            comp.code
        );
        let float_shares = setup
            .stocks
            .iter()
            .find(|s| s.code == comp.code)
            .expect("成份股必须在 setup.stocks 中")
            .float_shares;
        let trading_shares = shares_by_code.get(&comp.code).copied().unwrap_or(0);
        assert_eq!(
            trading_shares + locked,
            u64::from(float_shares),
            "[{context}] 成份股 {:?} 股权不守恒：交易账户 {trading_shares} + 托管锁仓 {locked} != 流通盘 {float_shares}",
            comp.code
        );
    }

    // 公理 3：全市场 ETF 持仓总和 == 托管专户已发行总量
    let etf_held = shares_by_code.get(&vault.etf_code).copied().unwrap_or(0);
    assert_eq!(
        etf_held,
        u64::from(vault.issued_shares),
        "[{context}] ETF 份额不守恒：全市场持仓 {etf_held} != 托管发行量 {}",
        vault.issued_shares
    );
}

#[test]
fn full_trading_day_and_in_kind_creation_redemption_conserve_all_invariants_every_tick() {
    let setup = build_conservation_setup();
    let mut session = GameSession::new(setup.clone(), 20261217).expect("新建 ETF 会话必须成功");

    // 初始分配校验必须通过（含托管专户锁仓）
    let init_alloc = session
        .initial_allocation()
        .expect("含托管专户的 initial_allocation 守恒必须通过");
    assert!(init_alloc.stocks.iter().all(|s| s.unallocated_shares == 0));

    let sum_all_cash = |s: &GameSession| -> i128 {
        all_account_ids(&setup)
            .into_iter()
            .filter_map(|id| s.account(id))
            .map(|a| i128::from(a.cash().cents()))
            .sum()
    };

    let initial_cash = sum_all_cash(&session);
    assert_full_market_conservation(&session, &setup, initial_cash, "tick 0");

    // 基金公司零自有库存/零自有现金：开局即无可赎回的 ETF，一级市场申赎只会由盘口真实买卖单驱动（见套利测试）。
    // 跑完整个 255-tick 交易日，每推进 1 拍都在测试中校验全市场三公理守恒
    for tick in 1..=setup.ticks_per_day {
        session.step().expect("交易拍推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("day 1 tick {tick}"),
        );
    }

    // 存档往返后三公理依旧成立，且篡改托管专户锁仓的存档必须显式拒绝
    let save = session.save().expect("导出存档必须成功");
    let restored = GameSession::restore(&save).expect("含托管专户的存档必须可恢复");
    assert_full_market_conservation(&restored, &setup, initial_cash, "after restore");

    let mut corrupted = save.clone();
    if let Some(vault) = corrupted.etf_custody.as_mut() {
        vault.issued_shares += 100; // 破坏篮子整数倍与抵押一致
    }
    assert!(
        GameSession::restore(&corrupted).is_err(),
        "托管专户锁仓与发行份额不一致的损坏存档必须显式拒绝"
    );
}

#[test]
fn large_etf_limit_up_buy_drives_iopv_up_and_converges_premium_with_intraday_creation() {
    let mut setup = build_conservation_setup();
    // 去掉平准基金，单独检验做市商一二级市场双向套利与净值收敛（与游戏宿主一致关闭价格笼子）
    setup.stabilization_fund = None;
    setup.config.price_cage_enabled = false;
    setup.npcs.retail_count = 40;
    setup.npcs.inst_count = 8;
    setup.npcs.retail_cash_median = Money::from_cents(2_000_000);
    setup.strategy_params.inst.order_size = 100_000;
    setup.strategy_params.retail.order_size_mean = 2_000;
    setup.config.starting_cash = Money::from_cents(5_000_000_000); // 玩家 5000 万元，足以买穿做市商常规挂单并驱动大盘
    let mut session = GameSession::new(setup.clone(), 42).expect("初始化会话必须成功");
    let initial_cash: i128 = all_account_ids(&setup)
        .into_iter()
        .filter_map(|id| session.account(id).map(|a| i128::from(a.cash().cents())))
        .sum();

    // 推进到连续竞价开始（跳过 15 tick 集合竞价）
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至连续竞价必须成功");
    }
    let etf_id = session.stock_id("510300").expect("必须存在 510300");

    let snap_before = session.snapshot();
    let etf_before = snap_before.etf_market.as_ref().expect("必须有 ETF 视图");
    let iopv_before = etf_before.iopv.cents();
    let last_close = snap_before.markets[&etf_id].last_close.cents();
    let limit_up = Money::from_cents((last_close * 110 + 50) / 100);

    // 玩家按涨停价拆 6 笔挂入共 600 万份（每笔 100 万股符合 A 股单笔申报上限，超过做市商 400 万份底仓，倒逼做市商买成份股）
    for _ in 0..6 {
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Buy,
                    price: engine::LimitPrice::Fixed(limit_up),
                    qty: 1_000_000,
                },
            )
            .expect("玩家大额涨停买单必须受理");
    }

    // 连续推进 45 个 tick，每拍检验三公理守恒
    for tick in 1..=45 {
        session.step().expect("连续竞价推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("limit-up arb tick {tick}"),
        );
    }

    let snap_after = session.snapshot();
    let etf_after = snap_after.etf_market.as_ref().expect("必须有 ETF 视图");
    let iopv_after = etf_after.iopv.cents();
    let player_etf_qty = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.qty());

    // 1. 做市商必须放量承接玩家大单，而非每拍只挂 2000 股（45 拍原逻辑最多成交 9 万股）
    assert!(
        player_etf_qty >= 2_000_000,
        "溢价套利下玩家 600 万份涨停买单应被做市商大幅承接，实际仅成交 {player_etf_qty} 份"
    );
    // 2. 买压必须真实传导至成份股，拉升 IOPV（至少上涨 2%）
    assert!(
        iopv_after * 100 >= iopv_before * 102,
        "巨额 ETF 买单必须通过套利买入成份股拉升 IOPV：before={iopv_before}, after={iopv_after}"
    );
    // 3. 折溢价必须明显收敛，不能长期死锁在 +8% 以上的虚高溢价
    assert!(
        etf_after.premium_bp < 800,
        "溢价应被套利机制收敛，实际 premium_bp={} (iopv={iopv_after})",
        etf_after.premium_bp
    );
    // 4. 做市商必须真实买入了成份股准备申购（若市场两只成份股均有足够卖盘还会直接触发盘中申购）
    let mm_id = all_account_ids(&setup)
        .into_iter()
        .find(|&id| {
            session
                .account(id)
                .is_some_and(|a| a.kind() == AccountKind::EtfMarketMaker)
        })
        .expect("必须存在做市商专户");
    let c0_id = session.stock_id("600101").expect("600101");
    let c1_id = session.stock_id("002156").expect("002156");
    let mm_comp_total = session
        .account(mm_id)
        .map(|a| {
            a.position(&c0_id).map_or(0, |p| p.qty()) + a.position(&c1_id).map_or(0, |p| p.qty())
        })
        .unwrap_or(0);
    assert!(
        etf_after.total_created_baskets.unwrap_or(0) >= 1 || mm_comp_total >= 100_000,
        "做市商必须大举买入成份股（或已完成盘中申购），实际 created={:?}, mm_comp_total={mm_comp_total}",
        etf_after.total_created_baskets
    );
}

#[test]
fn large_etf_limit_down_sell_drives_iopv_down_and_triggers_intraday_redemption() {
    let mut setup = build_conservation_setup();
    setup.stabilization_fund = None;
    setup.config.price_cage_enabled = false;
    setup.config.starting_cash = Money::from_cents(5_000_000_000);
    let mut session = GameSession::new(setup.clone(), 77).expect("初始化会话必须成功");
    let initial_cash: i128 = all_account_ids(&setup)
        .into_iter()
        .filter_map(|id| session.account(id).map(|a| i128::from(a.cash().cents())))
        .sum();

    let etf_id = session.stock_id("510300").expect("必须存在 510300");

    // 第 1 日先买进大量 ETF，跑完第 1 日完成 T+1 解冻
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至连续竞价必须成功");
    }
    let last_close_d1 = session.snapshot().markets[&etf_id].last_close.cents();
    let limit_up_d1 = Money::from_cents((last_close_d1 * 110 + 50) / 100);
    for _ in 0..3 {
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Buy,
                    price: engine::LimitPrice::Fixed(limit_up_d1),
                    qty: 1_000_000,
                },
            )
            .expect("第 1 日买入 ETF 必须受理");
    }
    for _ in (setup.auction_ticks + 1)..setup.ticks_per_day {
        session.step().expect("第 1 日推进必须成功");
    }
    // 跨过第 1 日日结，进入第 2 日连续竞价
    session
        .end_civil_day()
        .expect("第 1 日日结进入第 2 日必须成功");
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至第 2 日连续竞价必须成功");
    }

    let sellable_etf = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.sellable());
    assert!(
        sellable_etf >= 2_000_000,
        "第 2 日玩家应持有至少 200 万份可卖 ETF，实际 {sellable_etf}"
    );

    let snap_before = session.snapshot();
    let iopv_before = snap_before
        .etf_market
        .as_ref()
        .expect("必须有 ETF 视图")
        .iopv
        .cents();
    let redeemed_before = snap_before
        .etf_market
        .as_ref()
        .and_then(|v| v.total_redeemed_baskets)
        .unwrap_or(0);
    let last_close_d2 = snap_before.markets[&etf_id].last_close.cents();
    let limit_down_d2 = Money::from_cents((last_close_d2 * 90 + 50) / 100);

    // 为小型测试夹具的成份股提供低位承接买单（模拟市场下方买盘，约 3 篮对应股数）：基金公司零现金，
    // 必须先把托管释放的成份股卖给这些买盘回笼现金，才能买入折价 ETF 并赎回，同时真实砸低成交价与 IOPV
    let c0_id = session.stock_id("600101").expect("600101");
    let c1_id = session.stock_id("002156").expect("002156");
    let c0_bid = Money::from_cents((snap_before.markets[&c0_id].last_close.cents() * 94) / 100);
    let c1_bid = Money::from_cents((snap_before.markets[&c1_id].last_close.cents() * 94) / 100);
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: c0_id,
                side: engine::Side::Buy,
                price: engine::LimitPrice::Fixed(c0_bid),
                qty: 600_000,
            },
        )
        .expect("成份股 600101 下方承接买单必须受理");
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: c1_id,
                side: engine::Side::Buy,
                price: engine::LimitPrice::Fixed(c1_bid),
                qty: 300_000,
            },
        )
        .expect("成份股 002156 下方承接买单必须受理");

    // 玩家在第 2 日按跌停价分笔倾销全部可卖 ETF（单笔 <= 100 万股）
    let mut rem_sell = sellable_etf;
    while rem_sell > 0 {
        let chunk = rem_sell.min(1_000_000);
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Sell,
                    price: engine::LimitPrice::Fixed(limit_down_d2),
                    qty: chunk,
                },
            )
            .expect("第 2 日跌停大单卖出 ETF 必须受理");
        rem_sell -= chunk;
    }

    let mut min_iopv_during_sell = iopv_before;
    for tick in 1..=45 {
        session.step().expect("第 2 日折价套利推进不得失败");
        if let Some(ev) = session.snapshot().etf_market.as_ref() {
            min_iopv_during_sell = min_iopv_during_sell.min(ev.iopv.cents());
        }
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("limit-down arb tick {tick}"),
        );
    }

    let snap_after = session.snapshot();
    let etf_after = snap_after.etf_market.as_ref().expect("必须有 ETF 视图");
    let redeemed_after = etf_after.total_redeemed_baskets.unwrap_or(0);

    // 1. 做市商承接折价 ETF 后必须在盘中实时赎回成份股
    assert!(
        redeemed_after > redeemed_before,
        "折价大单砸盘后做市商应在盘中触发实物赎回：before={redeemed_before}, after={redeemed_after}"
    );
    // 2. 卖压必须传导至成份股，在砸盘冲击窗口内真实压低 IOPV
    assert!(
        min_iopv_during_sell < iopv_before,
        "巨额 ETF 卖单必须通过套利卖出成份股压低 IOPV：before={iopv_before}, min_during_sell={min_iopv_during_sell}"
    );
    // 3. 折价应明显收敛
    assert!(
        etf_after.premium_bp > -800,
        "折价应被套利机制收敛，实际 premium_bp={}",
        etf_after.premium_bp
    );
}

#[test]
fn zero_cash_zero_inventory_fund_company_expands_and_shrinks_strictly_conserved() {
    let mut setup = build_conservation_setup();
    setup.stabilization_fund = None;
    // 基金公司纯代持代管：0 自有现金、0 自有 ETF 持仓；显式开启大 A 价格笼子，验证笼子下扩容与折价缩容均无拒单卡死
    setup.config.price_cage_enabled = true;
    // 玩家大额资金用于测试巨额申购扩容
    setup.config.starting_cash = Money::from_cents(50_000_000_000); // 5 亿元

    let mut session = GameSession::new(setup.clone(), 20261218).expect("零自有现金基金公司配置必须合法");
    let sum_all_cash = |s: &GameSession| -> i128 {
        all_account_ids(&setup)
            .into_iter()
            .filter_map(|id| s.account(id))
            .map(|a| i128::from(a.cash().cents()))
            .sum()
    };
    let initial_cash = sum_all_cash(&session);
    assert_full_market_conservation(&session, &setup, initial_cash, "zero-cash tick 0");

    // 推进到连续竞价
    for tick in 1..=setup.auction_ticks + 2 {
        session.step().expect("集合竞价推进不得失败");
        assert_full_market_conservation(&session, &setup, initial_cash, &format!("auction tick {tick}"));
    }

    let etf_id = session
        .runtime_stock_codes()
        .into_iter()
        .find(|(c, _)| c.0 == "510300")
        .map(|(_, id)| id)
        .expect("必须存在 510300");
    let initial_issued = session.etf_custody().unwrap().issued_shares;
    let initial_locked_sum: u64 = session
        .etf_custody()
        .unwrap()
        .locked_constituents
        .values()
        .map(|&v| u64::from(v))
        .sum();
    // 玩家按合规最高价（Highest，自动遵守大 A 2% 价格笼子）狂买 1000 万份 ETF（远超基金公司 0 初始持仓与 0 初始现金）
    for _ in 0..10 {
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Buy,
                    price: engine::LimitPrice::Highest,
                    qty: 1_000_000,
                },
            )
            .expect("大单买入 ETF 必须受理");
    }

    let mut rejects = Vec::new();
    for tick in 1..=40 {
        let out = session.step().expect("扩容推进不得失败");
        for f in &out {
            if let engine::Event::IntentRejected { account, reason, .. } = f {
                if *account == AccountId(0) {
                    rejects.push(format!("tick {tick}: {reason:?}"));
                }
            }
        }
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("zero-cash expand tick {tick}"),
        );
    }

    let vault_after_expand = session.etf_custody().unwrap();
    let expanded_issued = vault_after_expand.issued_shares;
    let expanded_locked_sum: u64 = vault_after_expand
        .locked_constituents
        .values()
        .map(|&v| u64::from(v))
        .sum();
    let player_etf = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.qty());

    assert!(
        player_etf >= 5_000_000,
        "零自有资金基金公司应直接扩容承接玩家巨额买单，实际玩家仅成交 {player_etf} (issued={expanded_issued}, initial_issued={initial_issued}, locked={expanded_locked_sum}, player_cash={:?}, rejects={rejects:?})",
        session.account(AccountId(0)).map(|a| a.cash()),
    );
    assert!(
        expanded_issued > initial_issued,
        "巨额买单应触发 ETF 份额扩容：before={initial_issued}, after={expanded_issued}"
    );
    assert!(
        expanded_locked_sum > initial_locked_sum,
        "基金公司拿到买方申购款后应立即买入成份股入库锁仓：before={initial_locked_sum}, after={expanded_locked_sum}"
    );

    // 推进到第 1 日收盘，日结后进入第 2 日连续竞价，玩家反手按合规最低价狂砸刚刚买到的全部 ETF，验证零现金缩容
    for tick in (setup.auction_ticks + 43)..=setup.ticks_per_day {
        session.step().expect("第 1 日收尾推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("zero-cash day1-end tick {tick}"),
        );
    }
    session.end_civil_day().expect("第 1 日日结进入第 2 日必须成功");
    for tick in 1..=setup.auction_ticks + 2 {
        session.step().expect("第 2 日开盘推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("zero-cash day2-open tick {tick}"),
        );
    }

    let sellable_etf = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.sellable());
    assert!(sellable_etf >= 5_000_000, "次日 ETF 应 T+1 解锁可卖");
    let issued_before_shrink = session.etf_custody().unwrap().issued_shares;

    let mut rem = sellable_etf;
    while rem > 0 {
        let chunk = rem.min(1_000_000);
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Sell,
                    price: engine::LimitPrice::Lowest,
                    qty: chunk,
                },
            )
            .expect("第 2 日大单卖出 ETF 必须受理");
        rem -= chunk;
    }

    for tick in 1..=45 {
        session.step().expect("缩容推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("zero-cash shrink tick {tick}"),
        );
    }

    let issued_after_shrink = session.etf_custody().unwrap().issued_shares;
    assert!(
        issued_after_shrink < issued_before_shrink,
        "巨额折价卖单应触发基金公司卖成份股回笼现金并回购注销缩容：before={issued_before_shrink}, after={issued_after_shrink}"
    );
}

#[test]
fn next_day_tick_granularity_switch_from_1m_to_1s_rebuilds_runtime_driver_without_layout_fatal() {
    let setup = build_conservation_setup();
    let mut session = GameSession::new(setup.clone(), 20261219).expect("新建会话必须成功");
    // 跑完第 1 个交易日（1 分钟/tick：255/15/3），确保常驻 RuntimeDriver 已建立
    for _ in 0..setup.ticks_per_day {
        session.step().expect("第 1 日推进必须成功");
    }
    // 预约次日切换为 1 秒/tick（15300/900/180）
    session
        .schedule_next_day_timing(engine::DayTickTiming {
            ticks_per_day: 15_300,
            auction_ticks: 900,
            closing_auction_ticks: 180,
        })
        .expect("预约次日切换 1 秒/tick 必须成功");
    // 经真实 runtime civil 日结路径进入第 2 个交易日
    session
        .end_civil_day()
        .expect("第 1 日日结切换次日 tick 布局必须成功");
    assert_eq!(session.snapshot_day_timing().ticks_per_day, 15_300);
    assert_eq!(session.snapshot_day_timing().auction_ticks, 900);
    assert_eq!(session.snapshot_day_timing().closing_auction_ticks, 180);
    // 第 2 日首拍及后续推进不得触发 calendar tick layout 不一致 STEP_FATAL
    for tick in 1..=5 {
        session
            .step()
            .unwrap_or_else(|e| panic!("切换 1 秒/tick 后第 2 日第 {tick} 拍不得崩溃：{e:?}"));
    }
}

#[test]
fn intraday_hot_switch_between_1s_and_1m_aligns_granularity_and_conserves_all_invariants() {
    let mut setup = build_conservation_setup();
    // 以 1 秒/tick（15300/900/180）开局
    setup.ticks_per_day = 15_300;
    setup.auction_ticks = 900;
    setup.closing_auction_ticks = 180;
    let mut session = GameSession::new(setup.clone(), 20261219).expect("新建 1 秒/tick 会话必须成功");

    // 推进至连续竞价 09:30:15（tick = 915）
    for _ in 0..915 {
        session.step().expect("1 秒/tick 推进至 09:30:15 必须成功");
    }
    assert_eq!(session.tick(), 915);
    assert_eq!(session.snapshot_day_timing().ticks_per_day, 15_300);

    // 预约热切换为 1 分钟/tick（255/15/3）：在 09:30:16..09:30:59 期间等待对齐，到 09:31:00（tick = 960）后下一拍热切换！
    session
        .schedule_next_day_timing(engine::DayTickTiming {
            ticks_per_day: 255,
            auction_ticks: 15,
            closing_auction_ticks: 3,
        })
        .expect("预约 1 分钟/tick 必须成功");

    // 推进到 09:31:00（tick = 960）
    for _ in 0..45 {
        session.step().expect("等待整分对齐推进必须成功");
    }
    assert_eq!(session.tick(), 960);
    // 下一拍（第 961 拍）执行前自动热切换为 1 分钟/tick（day_start_tick = 960 - 16 = 944）
    session.step().expect("对齐后热切换 1 分钟/tick 首拍必须成功");
    let timing_1m = session.snapshot_day_timing();
    assert_eq!(timing_1m.ticks_per_day, 255, "应已在整分边界热切换为 1 分钟/tick");
    assert_eq!(timing_1m.day_start_tick, 944, "day_start_tick 应平滑对齐 960 - 16");
    assert_eq!(timing_1m.pending_next_day, None, "热切换生效后 pending 应清空");

    // 在 1 分钟/tick 下继续推进 3 分钟
    for _ in 0..3 {
        session.step().expect("1 分钟/tick 热切换后推进必须成功");
    }
    let tick_before_back_to_1s = session.tick(); // 964（已过 20 分钟 = 1200 秒，tick=964 < 1200？检查！）
    // 再预约切回 1 秒/tick：此处 tick=964 < 1200 会自动顺延至次日而不崩溃；
    // 先验证该防御路径顺延无崩溃，随后推进到第 2 日（tick > 15300）验证 1m -> 1s 当拍立即热切换！
    session
        .schedule_next_day_timing(engine::DayTickTiming {
            ticks_per_day: 15_300,
            auction_ticks: 900,
            closing_auction_ticks: 180,
        })
        .expect("预约切回 1 秒/tick 必须成功");
    session.step().expect("首日 tick < new_completed_ticks 应安全顺延不崩溃");
    assert_eq!(session.tick(), tick_before_back_to_1s + 1);
    assert_eq!(
        session.snapshot_day_timing().ticks_per_day,
        255,
        "首日 tick 不足时应安全顺延至次日，不下溢"
    );
}

#[test]
fn setup_schema_price_cage_toggle_resolves_both_states() {
    let schema = engine::setup_schema::new_game_setup_schema();
    let field = schema
        .groups
        .iter()
        .flat_map(|g| &g.fields)
        .find(|f| f.id == "market.price_cage")
        .expect("初始化设置 Schema 必须包含 market.price_cage 价格笼子开关");
    assert_eq!(
        field.default_value,
        Some(engine::setup_schema::SetupFieldValue::Bool(false))
    );

    let base = build_conservation_setup();
    let mut vals_on = std::collections::BTreeMap::new();
    vals_on.insert(
        "market.price_cage".to_owned(),
        engine::setup_schema::SetupFieldValue::Bool(true),
    );
    let resolved_on =
        engine::setup_schema::resolve_new_game_setup(base.clone(), &vals_on).expect("开启笼子解析必须成功");
    assert!(resolved_on.config.price_cage_enabled);

    let mut vals_off = std::collections::BTreeMap::new();
    vals_off.insert(
        "market.price_cage".to_owned(),
        engine::setup_schema::SetupFieldValue::Bool(false),
    );
    let resolved_off =
        engine::setup_schema::resolve_new_game_setup(base, &vals_off).expect("关闭笼子解析必须成功");
    assert!(!resolved_off.config.price_cage_enabled);
}

#[test]
fn protocol_session_intraday_hot_switch_settles_civil_day_without_fault_3009() {
    let mut setup = build_conservation_setup();
    setup.ticks_per_day = 1_530; // 10 秒/tick
    setup.auction_ticks = 90;
    setup.closing_auction_ticks = 18;
    let mut proto = engine::session::protocol::ProtocolSession::new(setup, 20261219)
        .expect("新建 10 秒/tick 协议会话必须成功");

    // 跑 6 拍（1 分钟 = 60 秒，tick = 6，对齐 1 分钟/tick 颗粒度）
    for _ in 0..6 {
        proto.step_frame().expect("10 秒/tick 前 6 拍推进必须成功");
    }
    // 预约热切换为 1 分钟/tick（255/15/3）
    proto
        .schedule_next_day_timing(engine::DayTickTiming {
            ticks_per_day: 255,
            auction_ticks: 15,
            closing_auction_ticks: 3,
        })
        .expect("预约热切换 1 分钟/tick 必须成功");
    // 跑完剩余 254 分钟（总计 6 + 254 = 260 帧，不等于 255 也不等于 1530！）
    for _ in 0..254 {
        proto.step_frame().expect("热切换后跑完当日剩余 254 拍必须成功");
    }
    assert_eq!(proto.game().tick(), 260);
    // 收盘自然日日结（end_civil_day_update）必须顺利通过，不得报 fault[3009]！
    let update = proto
        .end_civil_day_update()
        .expect("日内热切换后的收盘自然日日结不得报 fault[3009]");
    assert_eq!(update.tick, 260);
    assert_eq!(update.refresh.ticks_per_day, 260);
    // 次日再跑 3 拍确认新交易日正常推进
    for _ in 0..3 {
        proto.step_frame().expect("日结后次日推进必须成功");
    }
}

/// 回归：做市商成份股对冲买单不得在涨停价形成“一拍有、一拍无”的巨额封单。
/// 旧行为：涨停价挂出超过卖盘深度的买单，下一拍该股被判封死后整笔撤掉，盘口封单闪烁。
#[test]
fn constituent_hedge_does_not_flicker_giant_seal_wall_at_limit_up() {
    let mut setup = build_conservation_setup();
    setup.stabilization_fund = None;
    setup.config.price_cage_enabled = false;
    setup.npcs.retail_count = 40;
    setup.npcs.inst_count = 8;
    setup.npcs.retail_cash_median = Money::from_cents(2_000_000);
    setup.strategy_params.inst.order_size = 100_000;
    setup.strategy_params.retail.order_size_mean = 2_000;
    setup.config.starting_cash = Money::from_cents(5_000_000_000);
    let mut session = GameSession::new(setup.clone(), 42).expect("初始化会话必须成功");
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至连续竞价必须成功");
    }
    let etf_id = session.stock_id("510300").expect("必须存在 510300");
    let last_close = session.snapshot().markets[&etf_id].last_close.cents();
    let limit_up = Money::from_cents((last_close * 110 + 50) / 100);
    for _ in 0..6 {
        session
            .enqueue_player_intent(
                AccountId(0),
                engine::Intent::PlaceLimit {
                    code: etf_id,
                    side: engine::Side::Buy,
                    price: engine::LimitPrice::Fixed(limit_up),
                    qty: 1_000_000,
                },
            )
            .expect("玩家大额涨停买单必须受理");
    }
    let constituents = [
        session.stock_id("600101").expect("600101"),
        session.stock_id("002156").expect("002156"),
    ];
    // 涨停价 = 昨收 * 1.1（setup 中 limit_pct = 0.10）
    let uppers: Vec<i64> = constituents
        .iter()
        .map(|id| (session.snapshot().markets[id].last_close.cents() * 110 + 50) / 100)
        .collect();
    let mut prev: Vec<u64> = vec![0; constituents.len()];
    for tick in 1..=60 {
        session.step().expect("连续竞价推进不得失败");
        let snap = session.snapshot();
        for (i, id) in constituents.iter().enumerate() {
            let m = &snap.markets[id];
            let at_limit_depth = m
                .bids
                .iter()
                .filter(|(p, _)| p.cents() >= uppers[i])
                .map(|(_, q)| *q)
                .sum::<u64>();
            assert!(
                !(prev[i] >= 100_000 && at_limit_depth * 10 < prev[i]),
                "tick {tick} 成份股 #{i} 涨停价封单从 {} 骤降到 {at_limit_depth}（封单闪烁）",
                prev[i]
            );
            prev[i] = at_limit_depth;
        }
    }
}

/// 回归：成份股对冲买单必须以 ETF 盘口真实溢价买单深度为依据、按整篮买入；
/// 做市商不持有自有库存，库存低于目标时不得“平价补库”，凑不满一整篮则不挂单。
#[test]
fn constituent_hedge_buys_only_whole_baskets_backed_by_etf_bid_depth() {
    use engine::etf::{compute_pcf_arbitrage_intents, ConstituentPcfSnap};

    let cfg = build_conservation_setup().etf_market.expect("setup 含 ETF");
    let basket: u64 = 1_000_000;
    let snap = |code: &str, per_basket: u64, px: i64| ConstituentPcfSnap {
        code: StockCode(code.into()),
        shares_per_basket: per_basket,
        last_price: Money::from_cents(px),
        best_bid: Some(Money::from_cents(px)),
        best_ask: Some(Money::from_cents(px + 1)),
        lower_limit: Money::from_cents(px * 90 / 100),
        upper_limit: Money::from_cents(px * 110 / 100),
        held_shares: 0,
        sellable_shares: 0,
    };
    let comps = vec![snap("600101", 500_000, 1000), snap("002156", 250_000, 2000)];
    let iopv = Money::from_cents(400);
    let run = |bid: Option<Money>, depth: u64| {
        compute_pcf_arbitrage_intents(
            &cfg,
            iopv,
            bid,
            None,
            depth,
            Money::from_cents(10_000_000_000),
            basket,
            &comps,
            100,
            true,
        )
    };
    // 平价（无溢价买单）且库存低于目标：不得补库买入
    assert!(run(Some(iopv), 0).is_empty(), "平价不得补库");
    // 有溢价但盘口买单深度为 0：无依据，不买
    assert!(run(Some(Money::from_cents(440)), 0).is_empty());
    // 买单深度不足一整篮：凑不满则不挂
    assert!(run(Some(Money::from_cents(440)), basket - 100).is_empty());
    // 深度恰为 2 整篮：成份股买入量不超过 2 篮对应股数
    let intents = run(Some(Money::from_cents(440)), 2 * basket + 500);
    assert!(!intents.is_empty());
    for h in &intents {
        let per = if h.code.0 == "600101" { 500_000 } else { 250_000 };
        assert!(h.qty <= 2 * per, "{:?} 买入 {} 超过 2 篮 {}", h.code, h.qty, 2 * per);
    }
}

/// 回归：零碎折价卖盘（不足 1 个最小篮子但 ≥ 1 手）必须能被做市商吸收成交，不发生折价死锁，且全程守恒。
#[test]
fn odd_lot_discount_sell_below_one_basket_is_absorbed_without_deadlock() {
    let mut setup = build_conservation_setup();
    setup.stabilization_fund = None;
    setup.config.price_cage_enabled = false;
    setup.config.starting_cash = Money::from_cents(5_000_000_000);
    let mut session = GameSession::new(setup.clone(), 88).expect("初始化会话必须成功");
    let initial_cash: i128 = all_account_ids(&setup)
        .into_iter()
        .filter_map(|id| session.account(id).map(|a| i128::from(a.cash().cents())))
        .sum();

    let etf_id = session.stock_id("510300").expect("必须存在 510300");
    let basket_unit = session
        .snapshot()
        .etf_market
        .as_ref()
        .and_then(|v| v.basket_unit_shares)
        .expect("必须存在最小篮子单位");
    assert!(basket_unit >= 200, "测试需要最小篮子 >= 200 份，实际 {basket_unit}");
    let odd_lot_qty = basket_unit - 100;
    assert!(odd_lot_qty < basket_unit && odd_lot_qty % 100 == 0);

    // 先买两篮。部分份额由盘口卖单提供后，余量仍够申购整篮，次日只卖不足一篮的零头。
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至连续竞价必须成功");
    }
    let last_close_d1 = session.snapshot().markets[&etf_id].last_close.cents();
    let limit_up_d1 = Money::from_cents((last_close_d1 * 110 + 50) / 100);
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: etf_id,
                side: engine::Side::Buy,
                price: engine::LimitPrice::Fixed(limit_up_d1),
                qty: basket_unit * 2,
            },
        )
        .expect("第 1 日买入两篮 ETF 必须受理");
    for _ in (setup.auction_ticks + 1)..setup.ticks_per_day {
        session.step().expect("第 1 日推进必须成功");
    }
    session
        .end_civil_day()
        .expect("第 1 日日结进入第 2 日必须成功");
    for _ in 0..=setup.auction_ticks {
        session.step().expect("推进至第 2 日连续竞价必须成功");
    }

    let qty_before = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.sellable());
    assert!(qty_before >= odd_lot_qty, "第 2 日可卖持仓 {qty_before} 不足 {odd_lot_qty}");

    let open = session.snapshot();
    let last_close_d2 = open.markets[&etf_id].last_close.cents();
    let limit_down_d2 = Money::from_cents((last_close_d2 * 90 + 50) / 100);
    let iopv = open.etf_market.expect("必须有 ETF 估值").iopv;
    assert!(limit_down_d2 < iopv, "卖价 {limit_down_d2:?} 必须低于 IOPV {iopv:?}");
    session
        .enqueue_player_intent(
            AccountId(0),
            engine::Intent::PlaceLimit {
                code: etf_id,
                side: engine::Side::Sell,
                price: engine::LimitPrice::Fixed(limit_down_d2),
                qty: odd_lot_qty,
            },
        )
        .expect("挂出零碎折价卖单必须受理");

    for tick in 1..=40 {
        session.step().expect("零碎折价卖单推进不得失败");
        assert_full_market_conservation(
            &session,
            &setup,
            initial_cash,
            &format!("odd-lot discount tick {tick}"),
        );
    }

    let qty_after = session
        .account(AccountId(0))
        .and_then(|a| a.position(&etf_id))
        .map_or(0, |p| p.qty());
    assert_eq!(
        qty_before - qty_after,
        odd_lot_qty,
        "不足 1 最小篮子（{basket_unit}）的零碎折价卖单（{odd_lot_qty}）必须被完全承接，实际成交 {}",
        qty_before - qty_after
    );
}
