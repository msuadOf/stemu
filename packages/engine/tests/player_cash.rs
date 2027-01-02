use engine::calendar::CivilDate;
use engine::{
    AccountKind, FloatAllocation, GameConfig, HotParams, InstParams, MarketCommit,
    MarketParticipant, Money, NpcSetup, RetailParams, RuntimeSyncPolicy, SecurityCategory,
    SessionSetup, Simulation, StockCode, StockExchange, StockSpec, StrategyParams,
    SIMULATION_POLICY_ID,
};

struct NoopParticipant;

impl MarketParticipant for NoopParticipant {
    type Prepared = ();
    fn prepare(&self, _sim: &Simulation, _commit: &MarketCommit) -> Result<(), String> {
        Ok(())
    }
    fn apply(&mut self, _commit: MarketCommit, _prepared: ()) {}
}

fn minimal_setup() -> SessionSetup {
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
            code: StockCode("600101".into()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 100_000,
            float_shares: 100_000,
        }],
        npcs: NpcSetup {
            retail_count: 5,
            inst_count: 2,
            hot_count: 1,
            retail_cash_median: Money::from_cents(10_000_000),
        },
        config: GameConfig::proposed_defaults(),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.5,
                order_size_mean: 500,
                chase_prob: 0.3,
            },
            inst: InstParams {
                margin: 0.02,
                order_size: 1_000,
            },
            hot: HotParams {
                lookback: 5,
                trend_threshold: 0.02,
                order_size: 1_000,
            },
        },
        ticks_per_day: 255,
        auction_ticks: 15,
        closing_auction_ticks: 3,
        history_len: 5,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: CivilDate::from_ymd(2030, 1, 2).expect("valid date"),
        runtime_sync_policy: RuntimeSyncPolicy::EveryTick,
        simulation_policy_id: SIMULATION_POLICY_ID.to_owned(),
        etf_market: None,
        stabilization_fund: None,
    }
}

#[test]
fn set_player_cash_updates_account_snapshot_and_rejects_negative() {
    let mut sim = Simulation::new(minimal_setup(), 42).expect("默认会话应可创建");
    let before = sim.market_debug_snapshot().expect("应能读取初始调试快照");
    let player_before = before
        .accounts
        .iter()
        .find(|a| a.kind == AccountKind::Player)
        .expect("应存在玩家账户");
    assert!(player_before.cash.cents() >= 0);

    // 负数必须显式拒绝且不修改余额
    assert!(sim.set_player_cash(Money::from_cents(-1)).is_err());
    let unchanged = sim.market_debug_snapshot().expect("拒绝后快照仍应可读");
    assert_eq!(
        unchanged
            .accounts
            .iter()
            .find(|a| a.kind == AccountKind::Player)
            .unwrap()
            .cash,
        player_before.cash
    );

    // 设置为 100 亿元
    let target = Money::from_cents(1_000_000_000_000);
    let updated = sim.set_player_cash(target).expect("调整玩家余额应成功");
    assert_eq!(updated, target);
    let after = sim.market_debug_snapshot().expect("调整后快照应可读");
    assert_eq!(
        after
            .accounts
            .iter()
            .find(|a| a.kind == AccountKind::Player)
            .unwrap()
            .cash,
        target
    );

    // 调整后仍可正常推进一拍
    let mut participant = NoopParticipant;
    sim.step(&mut participant)
        .expect("调整余额后单步推进应成功");
    let post = sim.market_debug_snapshot().expect("推进后快照应可读");
    assert!(post.tick > 0);
}
