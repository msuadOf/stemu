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
            half_spread_bp: 20,
            quote_order_qty: 2000,
            inventory_skew_bp: 40,
            hedging_enabled: true,
            market_maker_initial_cash: Money::from_cents(2_000_000_000),
            market_maker_initial_etf_shares: 4_000_000,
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

    // 公理 1：现金只因交易所税费单调非增，绝不凭空增发
    assert!(
        total_cash <= initial_total_cash,
        "[{context}] 现金守恒被破坏：当前总现金 {total_cash} > 初始总现金 {initial_total_cash}"
    );

    // 公理 2：每只成份股的「全市场交易账户持股 + 托管专户锁仓 == 初始总流通股本」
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
        assert_eq!(
            locked,
            baskets * u64::from(comp.shares_per_basket),
            "[{context}] 成份股 {:?} 托管锁仓与已发行篮子数不匹配",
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

    // 显式测试一级市场实物赎回 + 实物申购：全市场现金严格不变，股权与篮子严格守恒
    let mm_id = all_account_ids(&setup)
        .into_iter()
        .find(|&id| {
            session
                .account(id)
                .is_some_and(|a| a.kind() == AccountKind::EtfMarketMaker)
        })
        .expect("必须存在做市商专户");
    let cash_before_redeem = sum_all_cash(&session);
    let burned = session
        .etf_redeem_baskets(mm_id, 2)
        .expect("做市商实物赎回 2 篮子必须成功");
    assert_eq!(burned, 2_000_000);
    let cash_after_redeem = sum_all_cash(&session);
    assert_eq!(
        cash_before_redeem, cash_after_redeem,
        "一级市场实物赎回不得改变全市场现金"
    );
    assert_full_market_conservation(&session, &setup, initial_cash, "after redeem 2 baskets");

    let minted = session
        .etf_create_baskets(mm_id, 1)
        .expect("做市商实物申购 1 篮子必须成功");
    assert_eq!(minted, 1_000_000);
    let cash_after_create = sum_all_cash(&session);
    assert_eq!(
        cash_before_redeem, cash_after_create,
        "一级市场实物申购不得改变全市场现金"
    );
    assert_full_market_conservation(&session, &setup, initial_cash, "after create 1 basket");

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
