use std::collections::BTreeMap;

use engine::session::protocol::ProtocolSession;
use engine::setup_schema::{
    default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
};
use engine::{
    BetweenKindDistribution, CivilDate, FloatAllocation, GameConfig, HotParams, InstParams, Money,
    NpcSetup, RetailParams, SecurityCategory, SessionSetup, StockCode, StockExchange, StockSpec,
    StrategyParams, WithinKindDistribution, SIMULATION_POLICY_ID,
};

fn base_web_setup(retail_count: u32) -> SessionSetup {
    let mut config = GameConfig::proposed_defaults();
    config.price_cage_enabled = false;
    config.intraday_u_curve_enabled = true;
    config.starting_cash = Money::from_cents(1_000_000_000_000);
    SessionSetup {
        stocks: vec![
            StockSpec {
                code: StockCode("600101".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(1120),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 8_928_571_429,
                float_shares: 3_571_428_571,
            },
            StockSpec {
                code: StockCode("002156".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(2735),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 2_925_045_704,
                float_shares: 2_047_531_993,
            },
            StockSpec {
                code: StockCode("300260".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(3680),
                tick: Money::from_cents(1),
                category: SecurityCategory::ChiNext,
                limit_pct: 0.20,
                total_shares: 815_217_391,
                float_shares: 611_413_043,
            },
            StockSpec {
                code: StockCode("600610".into()),
                exchange: StockExchange::Shanghai,
                initial_price: Money::from_cents(755),
                tick: Money::from_cents(1),
                category: SecurityCategory::MainBoard,
                limit_pct: 0.10,
                total_shares: 1_059_602_649,
                float_shares: 847_682_119,
            },
            StockSpec {
                code: StockCode("000812".into()),
                exchange: StockExchange::Shenzhen,
                initial_price: Money::from_cents(285),
                tick: Money::from_cents(1),
                category: SecurityCategory::StMainBoard,
                limit_pct: 0.10,
                total_shares: 1_052_631_579,
                float_shares: 842_105_263,
            },
        ],
        npcs: NpcSetup {
            retail_count,
            inst_count: 25,
            hot_count: 6,
            retail_cash_median: Money::from_cents(200_000_000),
        },
        config,
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.55,
                order_size_mean: 2_000,
                chase_prob: 0.4,
            },
            inst: InstParams {
                margin: 0.02,
                order_size: 50_000,
            },
            hot: HotParams {
                lookback: 20,
                trend_threshold: 0.03,
                order_size: 30_000,
            },
        },
        ticks_per_day: 15_300,
        auction_ticks: 900,
        closing_auction_ticks: 180,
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
        start_date: CivilDate::from_ymd(2030, 1, 1).unwrap(),
        simulation_policy_id: SIMULATION_POLICY_ID.to_owned(),
        runtime_sync_policy: Default::default(),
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

fn run_seed(seed: u64) {
    let schema = new_game_setup_schema();
    let mut values: BTreeMap<String, SetupFieldValue> = default_setup_values(&schema);
    values.insert("tick_granularity".into(), SetupFieldValue::String("1m".into()));
    values.insert("etf.enabled".into(), SetupFieldValue::Bool(true));
    values.insert("etf.stabilization_enabled".into(), SetupFieldValue::Bool(true));
    values.insert("etf.stabilization_preset".into(), SetupFieldValue::String("Strong".into()));
    values.insert(
        "etf.stabilization_inventory_policy".into(),
        SetupFieldValue::String("RebalanceToTarget".into()),
    );

    let setup = resolve_new_game_setup(base_web_setup(180), &values).unwrap();
    let mut session = ProtocolSession::new(setup, seed).unwrap();
    let mut trading_days = 0;
    while trading_days < 3 {
        if session.civil_day_ready().unwrap() {
            if let Err(err) = session.end_civil_day_update() {
                panic!("REPRODUCED on end_civil_day seed={seed} day={trading_days}: {err:?}");
            }
            continue;
        }
        trading_days += 1;
        let mut step = 0;
        while !session.civil_day_ready().unwrap() {
            if let Err(err) = session.step_frame() {
                panic!("REPRODUCED on step_frame seed={seed} day={trading_days} step={step}: {err:?}");
            }
            step += 1;
        }
    }
}

#[test] fn plan_t0_order_isolation_seed_1() { run_seed(1); }
#[test] fn plan_t0_order_isolation_seed_3() { run_seed(3); }
#[test] fn plan_t0_order_isolation_seed_5() { run_seed(5); }
#[test] fn plan_t0_order_isolation_seed_7() { run_seed(7); }
