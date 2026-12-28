use engine::{
    CivilDate, FloatAllocation, GameConfig, HotParams, InstParams, Money, NpcSetup, RetailParams,
    SecurityCategory, SessionSetup, StockCode, StockExchange, StockSpec, StrategyParams,
    WithinKindDistribution, SIMULATION_POLICY_ID,
};

pub fn setup(web: bool, ticks_per_minute: u64) -> SessionSetup {
    use SecurityCategory::{ChiNext, MainBoard, StMainBoard};
    use StockExchange::{Shanghai, Shenzhen};
    let stocks = [
        (
            "600101",
            Shanghai,
            MainBoard,
            1120,
            8_928_571_429,
            3_571_428_571,
        ),
        (
            "002156",
            Shenzhen,
            MainBoard,
            2735,
            2_925_045_704,
            2_047_531_993,
        ),
        ("300260", Shenzhen, ChiNext, 3680, 815_217_391, 611_413_043),
        (
            "600610",
            Shanghai,
            MainBoard,
            755,
            1_059_602_649,
            847_682_119,
        ),
        (
            "000812",
            Shenzhen,
            StMainBoard,
            285,
            1_052_631_579,
            842_105_263,
        ),
    ]
    .into_iter()
    .map(
        |(code, exchange, category, cents, total, float_shares)| StockSpec {
            code: StockCode(code.to_owned()),
            exchange,
            category,
            initial_price: Money::from_cents(cents),
            limit_pct: category.limit_pct(),
            tick: Money::from_cents(1),
            total_shares: if web {
                total
            } else {
                ((float_shares + 20) / 40) * 2
            },
            float_shares: if web {
                float_shares
            } else {
                (float_shares + 20) / 40
            },
        },
    )
    .collect();
    let mut config = GameConfig::proposed_defaults();
    config.price_cage_enabled = false;
    SessionSetup {
        stocks,
        config,
        npcs: NpcSetup {
            retail_count: if web { 20_000 } else { 500 },
            inst_count: 25,
            hot_count: 6,
            retail_cash_median: Money::from_cents(200_000_000),
        },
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
        ticks_per_day: 255 * ticks_per_minute,
        auction_ticks: 15 * ticks_per_minute,
        closing_auction_ticks: 3 * ticks_per_minute,
        history_len: 20,
        t1_enabled: true,
        float_allocation: FloatAllocation::class_percentages(
            0.45,
            0.53,
            0.02,
            WithinKindDistribution::Random,
        ),
        start_date: CivilDate::from_iso("2030-01-02").expect("固定日期合法"),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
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
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}
