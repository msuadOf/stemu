//! 以生产 GameSession::step 采样。无玩家干预，每个 seed 单独进程。
mod metrics;
use engine::{
    CivilDate, Event, FloatAllocation, GameConfig, GameSession, HotParams, InstParams, Market,
    Money, NpcSetup, RetailParams, SecurityCategory, SessionSetup, StockCode, StockExchange,
    StockSpec, StrategyParams, TradingPhase, WithinKindDistribution, SIMULATION_POLICY_ID,
};
use metrics::Stats;
use std::collections::BTreeMap;

fn setup(web: bool, ticks_per_minute: u64) -> SessionSetup {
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

fn from_form() -> SessionSetup {
    use engine::setup_schema::{
        default_setup_values, new_game_setup_schema, resolve_new_game_setup,
    };
    let defaults = default_setup_values(&new_game_setup_schema());
    resolve_new_game_setup(setup(true, 60), &defaults).expect("Web 表单默认值必须可解析")
}

fn minute_form() -> SessionSetup {
    use engine::setup_schema::{
        default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
    };
    let mut defaults = default_setup_values(&new_game_setup_schema());
    defaults.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    resolve_new_game_setup(setup(true, 60), &defaults).expect("Web 表单分钟档应通过校验")
}

/// ADR-0042 中 Event::Trade 的 maker 固定是卖腿，不代表该委托被动成交。
fn record(stats: &mut Stats, price: i64, qty: u64, seller: engine::AccountKind) {
    if stats.sealed {
        let i = match seller {
            engine::AccountKind::Retail => 0,
            engine::AccountKind::Inst => 1,
            engine::AccountKind::Hot => 2,
            other => panic!("无玩家、无专户实验出现意外卖方 {other:?}"),
        };
        if price == stats.upper {
            stats.upper_sellers[i] += qty;
        } else {
            stats.break_sellers[i] += qty;
        }
    }
    stats.trade(price, qty);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let seed = std::env::args().nth(1).ok_or("缺少 seed")?.parse::<u64>()?;
    let mode = std::env::args().nth(2).ok_or("缺少规模")?;
    let (web, ticks, days) = match mode.as_str() {
        "small" => (false, 1, 3),
        "horizon" => (false, 1, 25),
        "multi" => (true, 1, 3),
        "web" => (true, 1, 1),
        "fine" => (true, 6, 1),
        "second" | "form" => (true, 60, 1),
        _ => return Err("运行规模无效".into()),
    };
    let setup = if mode == "multi" {
        minute_form()
    } else if mode == "form" {
        from_form()
    } else {
        setup(web, ticks)
    };
    let mut session = GameSession::new(setup.clone(), seed)?;
    println!("seed,date,code,float,prev,upper,lower,high,low,close,qty,upper_qty,lower_qty,sealed_ticks,lower_sealed,reopened,after_low,post_seal_upper_qty,post_break_high,upper_retail,upper_inst,upper_hot,below_retail,below_inst,below_hot");
    for _ in 0..days {
        while session.day()
            == session
                .civil_clock()
                .completed_trading_sessions_expected()?
        {
            session.end_civil_day()?;
        }
        let date = session.civil_date();
        let start = session.runtime_snapshot();
        let mut stocks = BTreeMap::new();
        for spec in &setup.stocks {
            let id = session.stock_id(&spec.code.0).ok_or("缺少证券")?;
            let prev = start.markets[&id].last_close;
            let market = Market::new(id, prev, spec.limit_pct, spec.tick)?;
            let stats = Stats::new(market.up_stop()?.cents(), market.down_stop()?.cents());
            stocks.insert(id, (spec, prev.cents(), stats));
        }
        for _ in 0..setup.ticks_per_day {
            let phase = session.phase();
            for e in session.step()? {
                if let Event::Trade {
                    code,
                    price,
                    qty,
                    maker,
                    ..
                } = e
                {
                    let stats = &mut stocks.get_mut(&code).ok_or("成交证券不在样本")?.2;
                    record(
                        stats,
                        price.cents(),
                        qty,
                        session.account(maker).ok_or("卖方账户不存在")?.kind(),
                    );
                }
            }
            if phase == TradingPhase::Continuous {
                for (id, quote) in session.runtime_snapshot().markets {
                    stocks.get_mut(&id).ok_or("盘口证券不在样本")?.2.quote(
                        quote.best_bid.map(|p| p.cents()),
                        quote.best_ask.map(|p| p.cents()),
                    );
                }
            }
        }
        assert_eq!(session.day(), start.day + 1, "交易日未完成");
        let end = session.snapshot();
        for (id, (spec, prev, s)) in stocks {
            let bar = end.daily_candles[&id].last().ok_or("缺少收盘日 K")?;
            assert_eq!(
                s.volume, bar.volume,
                "{seed} {date} {} 成交量与日 K 不符",
                spec.code.0
            );
            let [ur, ui, uh] = s.upper_sellers;
            let [br, bi, bh] = s.break_sellers;
            assert_eq!(ur + ui + uh, s.post_seal_upper_qty);
            println!(
                "{seed},{date},{},{},{prev},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{ur},{ui},{uh},{br},{bi},{bh}",
                spec.code.0,
                spec.float_shares,
                s.upper,
                s.lower,
                bar.high.cents(),
                bar.low.cents(),
                bar.close.cents(),
                s.volume,
                s.upper_qty,
                s.lower_qty,
                s.sealed_ticks,
                u8::from(s.lower_sealed),
                u8::from(s.reopened),
                s.after_low.map_or_else(String::new, |p| p.to_string()),
                s.post_seal_upper_qty,
                s.post_break_high.map_or_else(String::new, |p| p.to_string())
            );
        }
        session.end_civil_day()?;
    }
    Ok(())
}

#[test]
fn web_and_reduced_share_time_order_and_prices() {
    let small = setup(false, 1);
    let web = setup(true, 6);
    assert_eq!(setup(true, 60).ticks_per_day, 15_300);
    assert_eq!(web.npcs.retail_count, 20_000);
    assert_eq!(web.ticks_per_day, 1530);
    assert_eq!((web.auction_ticks, web.closing_auction_ticks), (90, 18));
    assert_eq!(web.stocks[0].float_shares, 3_571_428_571);
    assert_eq!(small.stocks[0].float_shares, 89_285_714);
    for (a, b) in small.stocks.iter().zip(web.stocks.iter()) {
        assert_eq!((&a.code, a.initial_price), (&b.code, b.initial_price));
    }
}

#[test]
fn schema_default_matches_web_form() {
    let setup = from_form();
    assert_eq!(setup.start_date.to_string(), "2030-01-01");
    assert_eq!(setup.ticks_per_day, 15_300);
    assert!(setup.config.intraday_u_curve_enabled);
    assert!(!setup.config.price_cage_enabled);
    assert!(setup.etf_market.is_none() && setup.company_system.is_none());
}

#[test]
fn three_day_form_only_changes_tick_granularity() {
    let minute = minute_form();
    let mut normalized = from_form();
    assert_eq!(
        (
            minute.ticks_per_day,
            minute.auction_ticks,
            minute.closing_auction_ticks
        ),
        (255, 15, 3)
    );
    normalized.ticks_per_day = 255;
    normalized.auction_ticks = 15;
    normalized.closing_auction_ticks = 3;
    assert_eq!(format!("{normalized:?}"), format!("{minute:?}"));
}

#[test]
fn classify_sellers_only_after_first_observed_seal() {
    let mut stats = Stats::new(1100, 900);
    record(&mut stats, 1100, 200, engine::AccountKind::Inst);
    stats.quote(Some(1100), None);
    record(&mut stats, 1100, 100, engine::AccountKind::Retail);
    record(&mut stats, 1099, 300, engine::AccountKind::Hot);
    record(&mut stats, 1100, 400, engine::AccountKind::Inst);
    assert_eq!(stats.upper_sellers, [100, 400, 0]);
    assert_eq!(stats.break_sellers, [0, 0, 300]);
}
