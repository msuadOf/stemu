//! R20 纯交易观测。保留 R16 原价与 200 元等比例资金夹具。
#[path = "setup.rs"]
mod testbed;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_arms_preserve_roles_rules_and_share_count() {
        let base = setup(16);
        for arm in 16..=17 {
            assert_eq!(
                serde_json::to_value(&base).unwrap(),
                serde_json::to_value(setup(arm)).unwrap()
            );
            let rich = setup(300 + arm);
            assert_eq!(
                serde_json::to_value(&rich).unwrap(),
                serde_json::to_value(setup(316)).unwrap()
            );
            assert_eq!(rich.config.strategy_mode, engine::StrategyMode::Real);
            assert_eq!(rich.config.lot_size, 100);
            assert_eq!(rich.npcs.retail_cash_median.cents(), 5_298_013_245);
            for (old, new) in base.stocks.iter().zip(rich.stocks) {
                assert_eq!(new.tick.cents(), 1);
                assert_eq!(old.float_shares, new.float_shares);
                assert_eq!(old.total_shares, new.total_shares);
                assert_eq!(
                    new.initial_price.cents(),
                    (old.initial_price.cents() * 20_000 + 377) / 755
                );
                if old.code.0 == "600610" {
                    assert_eq!(new.initial_price.cents(), 20_000);
                }
            }
        }
    }
    #[test]
    #[should_panic(expected = "未知分组")]
    fn reject_old_and_invalid_arms() {
        setup(18);
    }
}

fn setup(arm: u32) -> SessionSetup {
    assert!(matches!(arm, 16..=17 | 316..=317), "未知分组");
    let mut s = testbed::configure("base");
    assert_eq!(s.config.strategy_mode, engine::StrategyMode::Real);
    if arm >= 300 {
        assert_eq!(
            s.stocks
                .iter()
                .find(|s| s.code.0 == "600610")
                .expect("基准股")
                .initial_price
                .cents(),
            755
        );
        let scale = |price: engine::Money| {
            engine::Money::from_cents(
                price
                    .cents()
                    .checked_mul(20_000)
                    .and_then(|v| v.checked_add(377))
                    .expect("放大金额溢出")
                    / 755,
            )
        };
        for stock in &mut s.stocks {
            stock.initial_price = scale(stock.initial_price);
        }
        s.npcs.retail_cash_median = scale(s.npcs.retail_cash_median);
    }
    s
}
#[path = "../../../../market-emergence/metrics.rs"]
mod metrics;
mod minute;
mod origin;
mod paired_orders;
use engine::{Event, GameSession, Market, SessionSetup, TradingPhase};
use metrics::Stats;
use std::collections::BTreeMap;
use std::io::Write;
fn initial(session: &engine::GameSession, config: &SessionSetup, day: u32) {
    for spec in &config.stocks {
        let id = session.stock_id(&spec.code.0).expect("样本证券存在");
        let mut total = 0;
        for account in session.account_roster() {
            let a = session.account(account).expect("名册账户存在");
            let qty = a.position(&id).map_or(0, |p| p.qty());
            total += qty;
            if day > 0 && a.kind() != engine::AccountKind::Inst {
                continue;
            }
            let belief = session.belief_debug(account, &id);
            let valuation = belief.map_or_else(
                || String::from(","),
                |v| {
                    format!(
                        "{},{}",
                        v.per_share_pessimistic_cents, v.per_share_optimistic_cents
                    )
                },
            );
            eprintln!(
                "I,{day},{},{},{:?},{},{},{},{},{},{}",
                spec.code.0,
                id.0,
                a.kind(),
                account.0,
                spec.initial_price.cents(),
                spec.float_shares,
                qty,
                a.cash().cents(),
                valuation
            );
        }
        assert_eq!(total, spec.float_shares);
    }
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
    let arm = std::env::var("R20")?.parse::<u32>()?;
    let setup = setup(arm);
    assert_eq!(
        cfg!(r20_fixed),
        matches!(arm, 17 | 317),
        "组别与链接版本不符"
    );
    let seed = std::env::args().nth(1).ok_or("缺少 seed")?.parse::<u64>()?;
    let command = std::env::args().nth(2).ok_or("缺少天数或名册指令")?;
    if command == "--roster" {
        let session = GameSession::new(setup.clone(), seed)?;
        initial(&session, &setup, 0);
        return Ok(());
    }
    let days = command.parse::<u64>()?;
    assert!(days > 0, "交易日数必须为正");
    let path = std::env::args_os().nth(3).ok_or("缺少分钟输出位置")?;
    let mut trace = Trace::default();
    let mut plans = std::io::BufWriter::new(std::fs::File::create_new(
        std::path::Path::new(&path).with_extension("plans"),
    )?);
    writeln!(
        plans,
        "day,tick,stock,owner,style,plan,version,side,target,filled,remaining,status,held"
    )?;
    let mut out = std::io::BufWriter::new(std::fs::File::create_new(path)?);
    writeln!(
        out,
        "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell"
    )?;
    let mut session = GameSession::new(setup.clone(), seed)?;
    let profiles = session.account_strategy_profiles();
    println!("seed,date,code,float,prev,upper,lower,high,low,close,qty,upper_qty,lower_qty,sealed_ticks,lower_sealed,reopened,after_low,post_seal_upper_qty,post_break_high,upper_retail,upper_inst,upper_hot,below_retail,below_inst,below_hot");
    for d in 1..=days {
        let day = u32::try_from(d)?;
        let mut origins = origin::Origins::default();
        let mut plan_buys = paired_orders::TicketBook::default();
        while session.day()
            == session
                .civil_clock()
                .completed_trading_sessions_expected()?
        {
            session.end_civil_day()?;
        }
        let date = session.civil_date();
        let first = session.receipt_watermark();
        let mut stats = [testbed::Activity::default(); 5];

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
            let n = session.causal_fact_count();
            let mut own = [0; 5];
            let mut traded = [false; 5];
            let mut minutes = [minute::Minute::default(); 5];
            let mut prices = [(None, None); 5];
            let mut legs = [(0, 0, false); 5];
            for e in session.step()? {
                if let Event::Trade {
                    code,
                    price,
                    qty,
                    maker,
                    taker,
                    ..
                } = e
                {
                    traded[code.0 as usize] = true;
                    if maker == taker {
                        own[code.0 as usize] += qty;
                    }
                    let (_, _, stats) = stocks.get_mut(&code).ok_or("成交证券不在样本")?;
                    minutes[code.0 as usize].trade(price.cents(), qty);
                    record(
                        stats,
                        price.cents(),
                        qty,
                        session.account(maker).ok_or("卖方账户不存在")?.kind(),
                    );
                }
            }

            trace.record(&session, &profiles, day, u64::from(tick), &mut plans)?;
            origins.record(&session, n, day, u64::from(tick));
            plan_buys.record(&session, n);
            if phase == TradingPhase::Continuous {
                legs = testbed::legs(&session, n, own);
                for (i, (b, s, same)) in legs.into_iter().enumerate() {
                    if same {
                        eprintln!("S,{date},{tick},{i},{}", own[i]);
                    }
                    stats[i].push(b, s, same);
                    if b > 0 && s > 0 {
                        eprintln!("M,{},{i},{b},{s}", session.tick());
                    }
                }

                for (id, quote) in session.runtime_snapshot().markets {
                    prices[id.0 as usize] = (
                        quote.best_bid.map(|p| p.cents()),
                        quote.best_ask.map(|p| p.cents()),
                    );
                    if let (Some(b), Some(a)) = (quote.best_bid, quote.best_ask) {
                        if a.cents() - b.cents() == 1 {
                            eprintln!(
                                "Z,{},{},{},{},{}",
                                session.tick(),
                                id.0,
                                b.cents(),
                                a.cents(),
                                u8::from(traded[id.0 as usize])
                            );
                        }
                    }
                    stocks.get_mut(&id).ok_or("盘口证券不在样本")?.2.quote(
                        quote.best_bid.map(|p| p.cents()),
                        quote.best_ask.map(|p| p.cents()),
                    );
                }
            }
            for (id, (spec, prev, _)) in &stocks {
                let i = id.0 as usize;
                let (b, a) = prices[i];
                let (buy, sell, _) = legs[i];
                let row =
                    minutes[i].csv(b, a, own[i], buy, sell, phase == TradingPhase::Continuous);
                writeln!(out, "{day},{date},{},{tick},{prev},{row}", spec.code.0)?;
            }
        }
        assert_eq!(session.day(), start.day + 1, "交易日未完成");
        let end = session.snapshot();
        for id in session.account_roster() {
            if session.account(id).expect("账户").kind() != engine::AccountKind::Inst {
                continue;
            }
            if let Some(rows) = session.personal_trade_confirmations(id) {
                let mut legs = BTreeMap::<(u32, u8), (u64, i64, i64)>::new();
                for r in rows.iter().filter(|r| r.receipt_id >= first) {
                    let v = legs
                        .entry((r.stock.0, u8::from(r.side == engine::Side::Sell)))
                        .or_default();
                    v.0 += r.quantity_shares;
                    v.1 += r.gross_cents;
                    v.2 += r.actual_fees.total().expect("费用").cents();
                }
                for ((stock, sell), (q, g, f)) in legs {
                    eprintln!(
                        "L,{},{},{},{},{},{},{}",
                        session.day(),
                        id.0,
                        stock,
                        sell,
                        q,
                        g,
                        f
                    );
                }
            }
        }
        if session.day() == 1 {
            initial(&session, &setup, 1);
        }
        for (id, (spec, prev, s)) in stocks {
            let bar = end.daily_candles[&id].last().ok_or("缺少收盘日 K")?;
            assert_eq!(
                s.volume, bar.volume,
                "{seed} {date} {} 成交量与日 K 不符",
                spec.code.0
            );
            let a = stats[id.0 as usize];
            eprintln!(
                "A,{date},{},{},{},{},{},{}",
                spec.code.0, a.active, a.two, a.longest, a.buy, a.sell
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
    out.flush()?;
    plans.flush()?;
    Ok(())
}

#[test]
fn trace_distinguishes_status_and_nonnegative_unfilled_shares() {
    assert_eq!(
        plan_status(engine::plans::PlanStatus::Completed),
        "Completed"
    );
    assert_eq!(plan_status(engine::plans::PlanStatus::Active), "Active");
    assert_eq!(remaining(300, 201), 99);
    assert_eq!(remaining(300, 301), 0);
}

fn plan_status(status: engine::plans::PlanStatus) -> String {
    match status {
        engine::plans::PlanStatus::Terminated { reason } => format!("{reason:?}"),
        engine::plans::PlanStatus::Paused { .. } => "Paused".into(),
        _ => format!("{status:?}"),
    }
}
fn remaining(target: u64, filled: u64) -> u64 {
    target.saturating_sub(filled)
}
#[derive(PartialEq, Eq, Debug, Copy, Clone)]
struct Row {
    held: u64,
    version: u32,
    target: u64,
    filled: u64,
    status: engine::plans::PlanStatus,
    side: engine::Side,
}

#[derive(Default)]
struct Trace(BTreeMap<engine::plans::PlanId, Row>);
impl Trace {
    fn record(
        &mut self,
        session: &GameSession,
        profiles: &BTreeMap<engine::AccountId, engine::StrategyProfile>,
        day: u32,
        tick: u64,
        out: &mut impl Write,
    ) -> std::io::Result<()> {
        for entry in session.plan_entries_debug() {
            use engine::plans::{PlanEntry, PlanTarget};
            let PlanEntry::Investor(p) = entry else {
                panic!("关闭企业经营时出现非个人计划")
            };
            let owner = p.account();
            let engine::StrategyProfile::Institution(style) = profiles[&owner] else {
                continue;
            };
            let PlanTarget::ShareCount(target) = p.target() else {
                panic!("机构计划使用比例目标")
            };
            let held = session
                .account(owner)
                .expect("计划账户")
                .position(p.code())
                .map_or(0, |p| p.qty());
            let id = p.plan_id();
            let row = Row {
                held,
                version: p.version(),
                target,
                filled: p.filled_qty(),
                status: p.status(),
                side: p.direction(),
            };
            if self.0.get(&id) == Some(&row) {
                continue;
            }
            if self.0.get(&id).is_some_and(|r| {
                matches!(
                    r.status,
                    engine::plans::PlanStatus::Terminated { .. }
                        | engine::plans::PlanStatus::Completed
                )
            }) {
                continue;
            }
            self.0.insert(id, row);
            let left = remaining(target, row.filled);
            assert_eq!(p.remaining_share_qty(), target.checked_sub(row.filled));
            writeln!(
                out,
                "{day},{tick},{},{},{style:?},{},{},{:?},{target},{},{left},{},{held}",
                p.code().0,
                owner.0,
                id.sequence,
                row.version,
                row.side,
                row.filled,
                plan_status(row.status)
            )?;
        }
        Ok(())
    }
}
