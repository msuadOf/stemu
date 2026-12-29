//! R19 保持 R17 的六种输出，另行记录开盘、逐单、主动方向和逐户库存。
mod dual;
#[path = "../r17/facts.rs"]
mod facts;
#[path = "../../../market-emergence/setup.rs"]
mod fixture;
use engine::diagnostics::causal::{CausalFactKind as F, Termination};
use engine::{
    AccountKind, Event, FloatAllocation, GameSession, Market, SessionSetup, Side, TradingPhase,
    WithinKindDistribution,
};
use facts::Minute;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
};

fn setup(mode: &str) -> SessionSetup {
    let mut config = fixture::setup(false, 1);
    config.npcs.hot_count = 0;
    #[cfg(r19_passive)]
    let mode = if mode == "passive" {
        config.config.simple_passive_only = true;
        "dual"
    } else {
        mode
    };
    let dual = mode == "dual";
    config.config.strategy_mode = match mode {
        "simple" | "dual" => engine::StrategyMode::Simple,
        "real" => engine::StrategyMode::Real,
        _ => panic!("非法策略组 {mode}"),
    };
    if dual {
        config.npcs.retail_count = 5;
        config.npcs.inst_count = 5;
        config.float_allocation =
            FloatAllocation::class_percentages(0.4, 0.6, 0.0, WithinKindDistribution::Random);
    } else {
        config.float_allocation =
            FloatAllocation::class_percentages(0.47, 0.53, 0.0, WithinKindDistribution::Random);
    }
    assert!(
        config.etf_market.is_none()
            && config.stabilization_fund.is_none()
            && config.company_system.is_none()
    );
    assert!(config.t1_enabled && config.config.lot_size == 100 && config.stocks.len() == 5);
    config
}

/// 每日从交割回执单独核算费用，检查资金加费用与每只股票流通数守恒。
fn reconcile(game: &GameSession, setup: &SessionSetup, first: u64, volume: u64) -> (i128, i128) {
    let mut cash = 0;
    let mut fees = 0;
    let mut positions = [0u64; 5];
    let mut legs = [0; 2];
    let mut kinds = [0u64; 4];
    for owner in game.account_roster() {
        let a = game.account(owner).expect("名册内账户存在");
        kinds[match a.kind() {
            AccountKind::Player => 0,
            AccountKind::Retail => 1,
            AccountKind::Inst => 2,
            AccountKind::Hot => 3,
            other => panic!("名册出现未配置角色 {other:?}"),
        }] += 1;
        assert!(a.cash().cents() >= 0);
        cash += i128::from(a.cash().cents());
        for (id, pos) in a.positions() {
            assert!(pos.t1_locked() <= pos.qty());
            positions[id.0 as usize] += pos.qty();
        }
        if let Some(receipts) = game.personal_trade_confirmations(owner) {
            for r in receipts.iter().filter(|r| r.receipt_id >= first) {
                fees += i128::from(r.actual_fees.total().expect("交割费用").cents());
                legs[usize::from(r.side == Side::Sell)] += r.quantity_shares;
            }
        }
    }
    assert_eq!(
        kinds,
        [
            1,
            setup.npcs.retail_count as u64,
            setup.npcs.inst_count as u64,
            0
        ]
    );
    for stock in &setup.stocks {
        let code = game.stock_id(&stock.code.0).expect("已挂牌");
        assert_eq!(positions[code.0 as usize], stock.float_shares);
    }
    assert_eq!(legs, [volume, volume], "交割双腿与日量不符");
    (cash, fees)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or("缺模式")?;
    let seed = args.next().ok_or("缺种子")?.parse::<u64>()?;
    let days = args.next().ok_or("缺日数")?.parse::<u32>()?;
    let out = PathBuf::from(args.next().ok_or("缺目录")?);
    assert!(days > 0 && args.next().is_none());
    let file = |ext: &str| File::create_new(out.join(format!("{seed}.{ext}"))).map(BufWriter::new);
    let dual = matches!(mode.as_str(), "dual" | "passive");
    if cfg!(r19_passive) {
        assert_eq!(mode, "passive", "关闭机构主动的对照必须独立命名");
    } else if cfg!(old_simple) {
        assert_eq!(mode, "simple", "旧库只允许 R17 Simple 对照");
    } else {
        assert!(mode == "dual" || mode == "real", "新版库禁止冒充其他实验组");
    }
    let setup = setup(&mode);
    let mut game = GameSession::new(setup.clone(), seed)?;
    let (mut prior, _) = reconcile(&game, &setup, 0, 0);
    let mut opening = file("open")?;
    writeln!(opening, "day,date,code,open")?;
    let mut details = if dual {
        let (mut active, mut accounts, mut orders) =
            (file("active")?, file("accounts")?, file("orders")?);
        writeln!(
            active,
            "day,date,code,tick,inst_buy,inst_sell,retail_buy,retail_sell"
        )?;
        writeln!(
            accounts,
            "day,date,code,owner,kind,cash0,cash1,qty0,qty1,buy,sell,fees"
        )?;
        writeln!(
            orders,
            "day,date,code,tick,order,owner,kind,side,accepted,active,other,levels"
        )?;
        Some((active, accounts, orders))
    } else {
        None
    };
    let mut daily = file("csv")?;
    let mut tape = file("minute")?;
    let mut book = file("depth")?;
    let mut flow = file("flow")?;
    let mut ledger = file("ledger")?;
    writeln!(
        daily,
        "seed,date,code,float,prev,upper,lower,high,low,close,qty,upper_qty,lower_qty"
    )?;
    writeln!(
        tape,
        "day,date,code,tick,prev,last,qty,amount,bid,ask,own,buy,sell"
    )?;
    writeln!(book,"day,date,code,tick,prev,bid1,bq1,bid2,bq2,bid3,bq3,bid4,bq4,bid5,bq5,ask1,aq1,ask2,aq2,ask3,aq3,ask4,aq4,ask5,aq5,last_price,bid_inner,ask_inner")?;
    writeln!(flow, "day,date,code,tick,accepted,cancelled")?;
    writeln!(ledger, "day,date,prior,cash,fees,qty,own")?;
    for day in 1..=days {
        while game.day() == game.civil_clock().completed_trading_sessions_expected()? {
            game.end_civil_day()?;
        }
        let date = game.civil_date();
        let first = game.receipt_watermark();
        let start = game.runtime_snapshot();
        let mut stocks = BTreeMap::new();
        for s in &setup.stocks {
            let id = game.stock_id(&s.code.0).ok_or("样本股缺失")?;
            let prev = start.markets[&id].last_close;
            let market = Market::new(id, prev, s.limit_pct, s.tick)?;
            stocks.insert(
                id,
                (
                    s,
                    prev.cents(),
                    market.up_stop()?.cents(),
                    market.down_stop()?.cents(),
                ),
            );
        }
        let mut audit = dual.then(|| {
            dual::Day::new(
                &game,
                &stocks
                    .iter()
                    .map(|(id, (s, ..))| (*id, s.code.0.clone()))
                    .collect(),
                day == 1,
            )
        });
        let mut totals = [[0u64; 3]; 5];
        let mut own = 0;
        for tick in 1..=setup.ticks_per_day {
            let continuous = game.phase() == TradingPhase::Continuous;
            let watermark = game.causal_fact_count();
            let mut bars = [Minute::default(); 5];
            for e in game.step()? {
                if let Event::Trade {
                    code,
                    price,
                    qty,
                    maker,
                    taker,
                    ..
                } = e
                {
                    let i = code.0 as usize;
                    let (_, _, upper, lower) = stocks[&code];
                    let p = price.cents();
                    assert!((lower..=upper).contains(&p));
                    bars[i].trade(p, qty, maker == taker);
                    totals[i][0] += qty;
                    if p == upper {
                        totals[i][1] += qty
                    }
                    if p == lower {
                        totals[i][2] += qty
                    }
                    if maker == taker {
                        assert_eq!(mode, "real", "简化组同户成交 {seed} {date} {tick} {code:?}");
                        own += qty;
                    }
                }
            }
            let facts = game.causal_facts_since(watermark)?;
            let by_role = audit.as_mut().map(|a| a.record(tick, continuous, &facts));
            let mut owners = BTreeMap::new();
            for f in &facts {
                match &f.kind {
                    F::Submitted(x) => bars[x.code.0 as usize].accepted += 1,
                    F::Terminated {
                        code,
                        reason:
                            Termination::RetailReview { .. }
                            | Termination::Voluntary
                            | Termination::Reprice,
                        ..
                    } => bars[code.0 as usize].cancelled += 1,
                    F::Filled {
                        code,
                        order,
                        account,
                        ..
                    } if continuous && bars[code.0 as usize].own > 0 => {
                        owners.insert((*code, *order), *account);
                    }
                    _ => {}
                }
            }
            let mut same = [0u64; 5];
            if continuous {
                for f in facts {
                    if let F::Execution {
                        code,
                        side,
                        qty,
                        maker,
                        taker,
                        ..
                    } = f.kind
                    {
                        let i = code.0 as usize;
                        if bars[i].own > 0 && owners[&(code, maker)] == owners[&(code, taker)] {
                            same[i] += qty;
                            continue;
                        }
                        match side.ok_or("缺连续主动腿")? {
                            Side::Buy => bars[i].buy += qty,
                            Side::Sell => bars[i].sell += qty,
                        }
                    }
                }
            }
            let snap = continuous.then(|| game.runtime_snapshot());
            for (id, (s, prev, upper, lower)) in &stocks {
                let i = id.0 as usize;
                let m = &bars[i];
                let (bid, ask, levels) = if let Some(v) = &snap {
                    let q = &v.markets[id];
                    assert_eq!(same[i], m.own);
                    let side = |xs: &[(engine::Money, u64)]| {
                        xs.iter()
                            .map(|(p, n)| {
                                assert!((*lower..=*upper).contains(&p.cents()));
                                (p.cents(), *n)
                            })
                            .collect::<Vec<_>>()
                    };
                    let bids = side(&q.bids);
                    let asks = side(&q.asks);
                    let bid = bids.first().map(|l| l.0);
                    let ask = asks.first().map(|l| l.0);
                    assert_eq!(q.best_bid.map(|p| p.cents()), bid);
                    assert_eq!(q.best_ask.map(|p| p.cents()), ask);
                    (bid, ask, facts::depth(q.last_price.cents(), &bids, &asks))
                } else {
                    (None, None, ",".repeat(22))
                };
                let c = &s.code.0;
                if let (Some(v), Some((active, _, _))) = (&by_role, &mut details) {
                    let [ib, is, rb, rs] = v[i];
                    assert_eq!((ib + rb, is + rs), (m.buy, m.sell));
                    writeln!(active, "{day},{date},{c},{tick},{ib},{is},{rb},{rs}")?;
                }
                writeln!(book, "{day},{date},{c},{tick},{prev},{levels}")?;
                writeln!(
                    flow,
                    "{day},{date},{c},{tick},{},{}",
                    m.accepted, m.cancelled
                )?;
                writeln!(
                    tape,
                    "{day},{date},{c},{tick},{prev},{}",
                    m.csv(bid, ask, continuous)
                )?;
            }
        }
        assert_eq!(game.day(), start.day + 1);
        let end = game.snapshot();
        let mut qty = 0;
        for (id, (s, prev, upper, lower)) in stocks {
            let bar = end.daily_candles[&id].last().ok_or("缺日线")?;
            let [q, up, down] = totals[id.0 as usize];
            writeln!(opening, "{day},{date},{},{}", s.code.0, bar.open.cents())?;
            assert_eq!(bar.volume, q);
            qty += q;
            writeln!(
                daily,
                "{seed},{date},{},{},{prev},{upper},{lower},{},{},{},{q},{up},{down}",
                s.code.0,
                s.float_shares,
                bar.high.cents(),
                bar.low.cents(),
                bar.close.cents()
            )?;
        }
        if let (Some(audit), Some((_, accounts, orders))) = (audit, &mut details) {
            audit.close(&game, first, day, &date.to_string(), accounts, orders)?;
        }
        let (cash, fees) = reconcile(&game, &setup, first, qty);
        assert_eq!(cash + fees, prior, "交易日 {date} 资金不守恒");
        writeln!(ledger, "{day},{date},{prior},{cash},{fees},{qty},{own}")?;
        prior = cash;
        game.end_civil_day()?;
    }
    if let Some((mut active, mut accounts, mut orders)) = details {
        active.flush()?;
        accounts.flush()?;
        orders.flush()?;
    }
    for f in [
        &mut opening,
        &mut daily,
        &mut tape,
        &mut flow,
        &mut book,
        &mut ledger,
    ] {
        f.flush()?
    }
    let mut saved = file("save")?;
    let slot = game.save()?;
    if dual {
        let bytes = serde_json::to_vec(&slot)?;
        let restored = GameSession::restore(&serde_json::from_slice(&bytes)?)?;
        assert!(
            serde_json::to_vec(&restored.save()?)? == bytes,
            "日终存档重读字节不一致"
        );
    }
    serde_json::to_writer(&mut saved, &slot)?;
    saved.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_controls_are_explicit() {
        for mode in ["simple", "real", "dual"] {
            assert_eq!(setup(mode).npcs.hot_count, 0);
        }
    }

    #[test]
    #[should_panic]
    fn no_simple_with_hot() {
        setup("hot-simple");
    }
}

#[cfg(test)]
mod dual_tests {
    use super::*;

    #[test]
    fn dual_uses_two_real_accounts_per_stock_and_keeps_real_untouched() {
        let dual = setup("dual");
        assert_eq!(dual.config.strategy_mode, engine::StrategyMode::Simple);
        assert_eq!(
            (
                dual.npcs.retail_count,
                dual.npcs.inst_count,
                dual.npcs.hot_count
            ),
            (5, 5, 0)
        );
        assert_eq!(dual.stocks.len(), 5);
        assert!(dual.stocks.iter().all(|s| s.tick.cents() == 1));
        let real = setup("real");
        assert_eq!(
            (
                real.npcs.retail_count,
                real.npcs.inst_count,
                real.npcs.hot_count
            ),
            (500, 25, 0)
        );
    }
}

#[cfg(all(test, r19_passive))]
#[test]
fn passive_differs_only_by_switch() {
    let mut expected = serde_json::to_value(setup("dual")).unwrap();
    expected["config"]["simple_passive_only"] = serde_json::Value::Bool(true);
    assert_eq!(expected, serde_json::to_value(setup("passive")).unwrap());
}
