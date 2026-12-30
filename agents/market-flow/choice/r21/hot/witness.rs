//! R20 原价种子 13 通过真实 Group、Desk 和交割重放，不注入成交。
#[allow(dead_code)]
#[path = "../../r20/probe/setup.rs"]
mod fixture;

use engine::diagnostics::causal::{CausalFactKind as Fact, Termination};
use engine::GameSession;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let setup = fixture::configure("base");
    let ticks = setup.ticks_per_day;
    let mut game = GameSession::new(setup, 13)?;
    let stock = game.stock_id("300260").ok_or("缺少目标证券")?;
    for day in 1..=8 {
        while game.day() == game.civil_clock().completed_trading_sessions_expected()? {
            game.end_civil_day()?;
        }
        for tick in 1..=ticks {
            let from = game.causal_fact_count();
            game.step()?;
            if day != 8 || !(222..=225).contains(&tick) {
                continue;
            }
            for fact in game.causal_facts_since(from)? {
                match &fact.kind {
                    Fact::Submitted(o) if o.code == stock && o.account.0 >= 526 => println!(
                        "{tick},申报,{},{},{:?},{},{:?}",
                        o.account.0, o.order.0, o.side, o.qty, o.motive
                    ),
                    Fact::Terminated {
                        account,
                        code,
                        order,
                        qty,
                        reason: Termination::Voluntary,
                    } if *code == stock && account.0 >= 526 => {
                        println!("{tick},主动撤单,{},{},,{qty},", account.0, order.0)
                    }
                    Fact::Filled {
                        account,
                        code,
                        order,
                        qty,
                        ..
                    } if *code == stock => {
                        println!("{tick},成交腿,{},{},,{qty},", account.0, order.0)
                    }
                    _ => {}
                }
            }
        }
        game.end_civil_day()?;
    }
    Ok(())
}
