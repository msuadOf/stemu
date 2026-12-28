//! 以生产 GameSession::step 采样。无玩家干预，每个 seed 单独进程。
mod metrics;
mod setup;
use engine::{Event, GameSession, Market, SessionSetup, TradingPhase};
use metrics::Stats;
use setup::setup;
use std::collections::BTreeMap;
use std::io::Write;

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
    // 只为诊断对照导出原始 Trade，原有日级 CSV 保持不变。
    let mut receipts = std::env::args_os()
        .nth(3)
        .map(std::fs::File::create_new)
        .transpose()?
        .map(std::io::BufWriter::new);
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
        for tick in 1..=setup.ticks_per_day {
            let phase = session.phase();
            for e in session.step()? {
                if let Event::Trade {
                    code,
                    price,
                    qty,
                    maker,
                    seq,
                    taker,
                } = e
                {
                    let (spec, _, stats) = stocks.get_mut(&code).ok_or("成交证券不在样本")?;
                    if let Some(out) = &mut receipts {
                        writeln!(
                            out,
                            "{date},{tick},{},{},{qty},{},{},{seq}",
                            spec.code.0,
                            price.cents(),
                            maker.0,
                            taker.0
                        )?;
                    }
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
    if let Some(mut out) = receipts {
        out.flush()?;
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
