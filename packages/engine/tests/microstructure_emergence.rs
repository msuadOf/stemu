//! 拟真 A 股微观结构自然涌现回归验证（无 ETF、无平准基金）：
//! - 验证可选的日内 U 型活跃节律开关（`market.intraday_u_curve`）在 Schema 中可自由开启/关闭；
//! - 验证持仓机构日内做 T 与快速波动期主动买卖碰撞能够自然涌现出厚五档、低空盘率与抑制无故连续封板。

use std::collections::BTreeMap;

use engine::session::protocol::ProtocolSession;
use engine::setup_schema::{
    default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
};
use engine::{
    AccountId, BetweenKindDistribution, CivilDate, FloatAllocation, GameConfig, HotParams,
    InstParams, Money, NpcSetup, RetailParams, SecurityCategory, SessionSetup, StockCode,
    StockExchange, StockId, StockSpec, StrategyParams, TradingPhase, WithinKindDistribution,
    SIMULATION_POLICY_ID,
};

fn web_default_setup_no_etf(retail_count: u32, ticks_per_day: u64) -> SessionSetup {
    let mut config = GameConfig::proposed_defaults();
    config.price_cage_enabled = false;
    config.intraday_u_curve_enabled = true;
    config.starting_cash = Money::from_cents(1_000_000_000_000);
    let auction_ticks = if ticks_per_day <= 300 { 15 } else { 900 };
    let closing_auction_ticks = if ticks_per_day <= 300 { 3 } else { 180 };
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
        ticks_per_day,
        auction_ticks,
        closing_auction_ticks,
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
fn intraday_u_curve_toggle_is_configurable_in_setup_schema() {
    let schema = new_game_setup_schema();
    let mut on_values = default_setup_values(&schema);
    on_values.insert("etf.enabled".to_owned(), SetupFieldValue::Bool(false));
    on_values.insert(
        "market.intraday_u_curve".to_owned(),
        SetupFieldValue::Bool(true),
    );
    let resolved_on =
        resolve_new_game_setup(web_default_setup_no_etf(10, 255), &on_values).expect("U型开启合法");
    assert!(resolved_on.config.intraday_u_curve_enabled);

    let mut off_values = on_values.clone();
    off_values.insert(
        "market.intraday_u_curve".to_owned(),
        SetupFieldValue::Bool(false),
    );
    let resolved_off =
        resolve_new_game_setup(web_default_setup_no_etf(10, 255), &off_values).expect("U型关闭合法");
    assert!(!resolved_off.config.intraday_u_curve_enabled);
}

#[test]
fn holding_institution_t0_and_active_collision_keep_book_elastic_without_etf() {
    let setup = web_default_setup_no_etf(300, 80);
    let specs = setup.stocks.clone();
    let retail_end = 1 + setup.npcs.retail_count as u64;
    let inst_end = retail_end + setup.npcs.inst_count as u64;
    let mut session = ProtocolSession::new(setup, 42).expect("创建会话失败");

    let mut total_cont_stock_ticks = 0u64;
    let mut total_pinned_ticks = 0u64;
    let mut total_empty_side_ticks = 0u64;
    let mut total_vol_at_limit = 0u64;
    let mut total_vol_all = 0u64;

    let mut trading_days = 0;
    while trading_days < 3 {
        if session.civil_day_ready().expect("ready check") {
            let _ = session.end_civil_day_update().expect("closed day");
            continue;
        }
        trading_days += 1;
        let mut prev_vol: BTreeMap<StockId, u64> = BTreeMap::new();
        for idx in 0..specs.len() {
            prev_vol.insert(StockId(idx as u32), 0);
        }
        let mut day_pinned = vec![0u64; specs.len()];
        let mut day_empty = vec![0u64; specs.len()];
        let mut day_bid_sum = vec![0u64; specs.len()];
        let mut day_ask_sum = vec![0u64; specs.len()];
        let mut day_cont = 0u64;

        while !session.civil_day_ready().expect("ready check") {
            let _ = session.step_frame().expect("step_frame");
            let snap = session.snapshot();
            if snap.phase != TradingPhase::Continuous {
                continue;
            }
            day_cont += 1;
            for (idx, spec) in specs.iter().enumerate() {
                let id = StockId(idx as u32);
                let Some(m) = snap.markets.get(&id) else {
                    continue;
                };
                total_cont_stock_ticks += 1;
                let lc = m.last_close.cents();
                let up_lim = ((lc as f64) * (1.0 + spec.limit_pct)).round() as i64;
                let dn_lim = ((lc as f64) * (1.0 - spec.limit_pct)).round() as i64;
                let lp = m.last_price.cents();
                let at_lim = lp >= up_lim - 1 || lp <= dn_lim + 1;
                if at_lim {
                    total_pinned_ticks += 1;
                    day_pinned[idx] += 1;
                }
                let bid_d: u64 = m.bids.iter().map(|(_, q)| *q).sum();
                let ask_d: u64 = m.asks.iter().map(|(_, q)| *q).sum();
                day_bid_sum[idx] += bid_d;
                day_ask_sum[idx] += ask_d;
                if bid_d == 0 || ask_d == 0 {
                    total_empty_side_ticks += 1;
                    day_empty[idx] += 1;
                }
                let cur_vol = snap.active_daily_candles.get(&id).map_or(0, |c| c.volume);
                let dv = cur_vol.saturating_sub(*prev_vol.get(&id).unwrap_or(&0));
                prev_vol.insert(id, cur_vol);
                total_vol_all += dv;
                if at_lim {
                    total_vol_at_limit += dv;
                }
            }
        }
        let end_snap = session.snapshot();
        let today = session.game().civil_date();
        let mut inst_buy = 0u64;
        let mut inst_sell = 0u64;
        for n in retail_end..inst_end {
            if let Some(rows) = session.game().personal_trade_confirmations(AccountId(n)) {
                for r in rows.iter().filter(|r| r.civil_date == today) {
                    if r.side == engine::Side::Buy {
                        inst_buy += u64::from(r.quantity_shares);
                    } else {
                        inst_sell += u64::from(r.quantity_shares);
                    }
                }
            }
        }
        eprintln!(
            "Day {trading_days} | Inst B/S={inst_buy}/{inst_sell} | pinned={day_pinned:?} | empty={day_empty:?} | avgBid={:?} | avgAsk={:?}",
            day_bid_sum.iter().map(|s| s / day_cont.max(1)).collect::<Vec<_>>(),
            day_ask_sum.iter().map(|s| s / day_cont.max(1)).collect::<Vec<_>>(),
        );
        for (idx, spec) in specs.iter().enumerate() {
            let id = StockId(idx as u32);
            let vol = end_snap.daily_candles[&id].last().map_or(0, |c| c.volume);
            assert!(vol > 0, "第 {trading_days} 日 {} 不得零成交", spec.code.0);
        }
        let _ = session.end_civil_day_update().expect("end civil day");
    }

    let pinned_ratio = total_pinned_ticks as f64 / total_cont_stock_ticks.max(1) as f64;
    let empty_ratio = total_empty_side_ticks as f64 / total_cont_stock_ticks.max(1) as f64;
    let limit_vol_ratio = total_vol_at_limit as f64 / total_vol_all.max(1) as f64;
    eprintln!(
        "SUMMARY: pinned_ratio={:.2}% empty_ratio={:.2}% limit_vol_ratio={:.2}% total_vol={}",
        pinned_ratio * 100.0,
        empty_ratio * 100.0,
        limit_vol_ratio * 100.0,
        total_vol_all
    );
    assert!(
        pinned_ratio < 0.25,
        "常态无利好下封板拍占比过高：{:.2}%",
        pinned_ratio * 100.0
    );
    assert!(
        empty_ratio < 0.10,
        "常态下空盘口占比过高：{:.2}%",
        empty_ratio * 100.0
    );
    assert!(
        limit_vol_ratio < 0.35,
        "成交不应主要堆在涨跌停板上：{:.2}%",
        limit_vol_ratio * 100.0
    );
}
