use super::*;
use crate::{HotParams, InstParams, RetailParams};

fn gap_stock_setup() -> SessionSetup {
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
            code: StockCode("600102".to_owned()),
            exchange: StockExchange::Shanghai,
            initial_price: Money::from_cents(1_000),
            category: SecurityCategory::MainBoard,
            limit_pct: 0.10,
            tick: Money::from_cents(1),
            total_shares: 10_000_000,
            float_shares: 0,
        }],
        npcs: NpcSetup {
            retail_count: 0,
            inst_count: 0,
            hot_count: 0,
            retail_cash_median: Money::ZERO,
        },
        config: GameConfig::proposed_defaults(),
        strategy_params: StrategyParams {
            retail: RetailParams {
                arrival_rate: 0.0,
                order_size_mean: 1,
                chase_prob: 0.0,
            },
            inst: InstParams {
                margin: 0.01,
                order_size: 1,
            },
            hot: HotParams {
                lookback: 2,
                trend_threshold: 0.01,
                order_size: 1,
            },
        },
        ticks_per_day: 10,
        auction_ticks: 0,
        closing_auction_ticks: 0,
        history_len: 10,
        t1_enabled: true,
        float_allocation: FloatAllocation::random(),
        start_date: default_civil_start_date(),
        simulation_policy_id: SIMULATION_POLICY_ID.to_string(),
        etf_market: None,
        stabilization_fund: None,
        runtime_sync_policy: Default::default(),
    }
}

#[test]
fn first_auction_trade_replaces_provisional_previous_close_on_gap_up_days() {
    let code = StockId(1);
    let mut session = GameSession::new(gap_stock_setup(), 7).unwrap();
    let mut previous_close = Money::from_cents(1_000);

    for auction_open_cents in [1_100, 1_250, 1_400] {
        let auction_open = Money::from_cents(auction_open_cents);
        let close = Money::from_cents(auction_open_cents + 20);

        // 开盘前的无成交 tick 只能是占位，不能成为实体开盘价。
        session.update_active_daily_candle(&code, previous_close, 0);
        // 集合竞价后的第一笔真实成交定义今日开盘价。
        session.update_active_daily_candle(&code, auction_open, 100);
        session.update_active_daily_candle(&code, close, 50);

        let candle = session.state.candle_book.active().get(&code).unwrap();
        assert_eq!(candle.open, auction_open);
        assert_ne!(candle.open, previous_close);
        assert_eq!(candle.close, close);
        assert_eq!(candle.volume, 150);

        session.commit_active_daily_candles();
        session.state.day += 1;
        previous_close = close;
    }
}

#[test]
fn first_auction_trade_replaces_provisional_previous_close_on_gap_down_days() {
    let code = StockId(1);
    let mut session = GameSession::new(gap_stock_setup(), 11).unwrap();
    let mut previous_close = Money::from_cents(1_000);

    for auction_open_cents in [900, 800, 700] {
        let auction_open = Money::from_cents(auction_open_cents);
        let close = Money::from_cents(auction_open_cents - 20);

        session.update_active_daily_candle(&code, previous_close, 0);
        session.update_active_daily_candle(&code, auction_open, 100);
        session.update_active_daily_candle(&code, close, 50);

        let candle = session.state.candle_book.active().get(&code).unwrap();
        assert!(candle.open < previous_close, "测试数据必须保持跳空低开");
        assert_eq!(candle.open, auction_open);
        assert_eq!(candle.high, auction_open);
        assert_eq!(candle.low, close);
        assert_eq!(candle.close, close);
        assert_eq!(candle.volume, 150);

        session.commit_active_daily_candles();
        session.state.day += 1;
        previous_close = close;
    }
}
