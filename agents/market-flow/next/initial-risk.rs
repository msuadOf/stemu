//! 按个人真实止损线判别开盘竞价风险。只看开盘前持仓，不把竞价成交后新成本带回此前。
#[path = "../../market-emergence/setup.rs"]
mod setup;

use engine::setup_schema::{
    default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
};
use engine::{AccountKind, DecisionReason, GameSession, TradingPhase};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn risk_is_evaluated_at_the_personal_threshold_inclusively() {
    assert!(crossed(1000, 950, 0.05));
    assert!(!crossed(1000, 951, 0.05));
    assert!(!crossed(1000, 950, 0.06));
}

fn crossed(cost: i64, price: i64, stop: f64) -> bool {
    assert!(cost > 0 && price > 0 && stop > 0.0);
    (price - cost) as f64 / cost as f64 <= -stop
}

#[derive(Default)]
struct Record {
    total: u64,
    unique: u64,
    prior_close: u64,
    last_open: u64,
    after_auction: u64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let seed: u64 = std::env::args().nth(1).ok_or("缺少种子")?.parse()?;
    let mut defaults = default_setup_values(&new_game_setup_schema());
    defaults.insert(
        "tick_granularity".to_owned(),
        SetupFieldValue::String("1m".to_owned()),
    );
    let s = resolve_new_game_setup(setup::setup(true, 60), &defaults)?;
    let mut game = GameSession::new(s.clone(), seed)?;
    while game.day() == game.civil_clock().completed_trading_sessions_expected()? {
        game.end_civil_day()?;
    }
    let snap = game.snapshot();
    let mut costs = BTreeMap::new();
    for account in game.account_roster() {
        let owner = game.account(account).ok_or("账户不存在")?;
        if owner.kind() != AccountKind::Retail {
            continue;
        }
        for (code, pos) in owner.positions() {
            costs.insert(
                (account, *code),
                pos.cost_price().ok_or("开局持仓缺成本")?.cents(),
            );
        }
    }
    let mut records = BTreeMap::<_, Record>::new();
    for spec in &s.stocks {
        records.insert(
            game.stock_id(&spec.code.0).ok_or("缺少股票")?,
            Record::default(),
        );
    }
    let mut seen = BTreeSet::new();
    for _ in 0..s.auction_ticks {
        let phase = game.phase();
        game.step()?;
        for event in game.last_retail_decisions() {
            let d = &event.decision;
            if d.executable_delta_shares >= 0 || d.reason != DecisionReason::PositionRisk {
                continue;
            }
            let code = d.code.ok_or("风险判断缺证券")?;
            let r = records.get_mut(&code).ok_or("未知证券")?;
            if phase == TradingPhase::PreOpen {
                r.after_auction += 1;
                continue;
            }
            assert_eq!(phase, TradingPhase::CallAuction);
            r.total += 1;
            if !seen.insert((event.account, code)) {
                continue;
            }
            r.unique += 1;
            let cost = costs[&(event.account, code)];
            let owner = game.account(event.account).ok_or("缺少散户")?;
            let v = serde_json::to_value(owner.strategy().ok_or("缺策略")?.production_state()?)?;
            let bits = v["ZiNoise"]["stop_loss_threshold"]
                .as_str()
                .ok_or("缺止损阈值")?;
            let stop = f64::from_bits(u64::from_str_radix(bits, 16)?);
            let mut days = snap.daily_candles[&code].iter().rev();
            let last = days.next().ok_or("缺昨收")?;
            let prior = days.next().ok_or("缺前收")?;
            assert!(crossed(cost, last.close.cents(), stop));
            r.prior_close += u64::from(crossed(cost, prior.close.cents(), stop));
            r.last_open += u64::from(crossed(cost, last.open.cents(), stop));
        }
    }
    for spec in &s.stocks {
        let code = game.stock_id(&spec.code.0).ok_or("缺少股票")?;
        let r = &records[&code];
        println!(
            "{seed},{},{},{},{},{},{}",
            spec.code.0, r.total, r.unique, r.prior_close, r.last_open, r.after_auction
        );
    }
    Ok(())
}
