//! R22 两条既有路径的只读重放，使用真实交易时钟与拍末快照。
#[allow(dead_code)]
#[path = "../../r20/probe/setup.rs"]
mod fixture;

#[test]
fn high_price_fixture_matches_r20() {
    let setup = high_price();
    // 配置顺序与运行时 StockId 顺序不同，明确按代码取样。
    let target = setup.stocks.iter().find(|s| s.code.0 == "000812").unwrap();
    assert_eq!(target.initial_price.cents(), 7550);
    let game = GameSession::new(setup.clone(), 2001).unwrap();
    assert_eq!(game.stock_id("000812").unwrap().0, 0);
    assert_eq!(
        setup
            .stocks
            .iter()
            .find(|s| s.code.0 == "600610")
            .unwrap()
            .initial_price
            .cents(),
        20000
    );
    assert_eq!(setup.npcs.retail_cash_median.cents(), 5_298_013_245);
    assert_eq!(setup.config.strategy_mode, engine::StrategyMode::Real);
}

use engine::diagnostics::causal::CausalFactKind as Fact;
use engine::{AccountId, GameSession};
use serde_json::json;

// 同 R20 高价组，只放大开局价与散户现金，保持股数、交易时钟与最小价位。
fn high_price() -> engine::SessionSetup {
    let mut setup = fixture::configure("base");
    let scale = |v: engine::Money| {
        engine::Money::from_cents(
            v.cents()
                .checked_mul(20_000)
                .and_then(|p| p.checked_add(377))
                .expect("放大初价溢出")
                / 755,
        )
    };
    for spec in &mut setup.stocks {
        spec.initial_price = scale(spec.initial_price);
    }
    setup.npcs.retail_cash_median = scale(setup.npcs.retail_cash_median);
    setup
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let setup = high_price();
    let mut game = GameSession::new(setup, 2001)?;
    let stock = game.stock_id("000812").ok_or("找不到样本证券")?;
    assert_eq!(stock.0, 0);
    for day in 1..=25 {
        while game.day() == game.civil_clock().completed_trading_sessions_expected()? {
            game.end_civil_day()?;
        }
        // 每天拍前记录名册，单独核对隔夜量与交割。
        let mut owners = Vec::new();
        for id in 501..=525 {
            let a = game.account(AccountId(id)).ok_or("找不到机构账户")?;
            owners.push(json!([
                id,
                a.position(&stock).map_or(0, |p| p.qty()),
                a.cash().cents()
            ]));
        }
        println!(
            "{}",
            json!({"day":day,"owners":owners,"date":game.civil_date().to_string()})
        );
        for tick in 1..=255 {
            let from = game.causal_fact_count();
            game.step()?;
            let mut facts = Vec::new();
            for f in game.causal_facts_since(from)? {
                let keep = match &f.kind {
                    Fact::Submitted(o) => o.code == stock,
                    Fact::Filled { code, .. }
                    | Fact::Terminated { code, .. }
                    | Fact::Execution { code, .. } => *code == stock,
                    _ => false,
                };
                if keep {
                    facts.push(serde_json::to_value(&f.kind)?);
                }
            }
            // 第 9 拍为开盘撮合前一拍，第 15 拍为连续竞价前一拍。全簿审计只做事后验证。
            let mut resting = Vec::new();
            if tick == 9 || tick == 15 {
                for o in game.runtime_derive_envelopes()? {
                    let k = o.key();
                    if k.stock == stock {
                        resting.push(json!([
                            k.order.0,
                            k.account.0,
                            k.side,
                            o.audit().limit.cents(),
                            o.audit().remaining_qty
                        ]));
                    }
                }
            }
            let market = game.runtime_snapshot();
            println!(
                "{}",
                json!({"day":day,"tick":tick,"facts":facts,"market":market.markets[&stock],"resting":resting})
            );
        }
        game.end_civil_day()?;
    }
    Ok(())
}
