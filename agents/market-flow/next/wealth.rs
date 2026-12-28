//! 在表单分钟档测开局持仓与现金分布，以及盘前 15 拍的散户意愿和申报。
#[path = "../../market-emergence/setup.rs"]
mod setup;
use engine::session::RetailOrderDiagnosticEvent;
use engine::setup_schema::{
    default_setup_values, new_game_setup_schema, resolve_new_game_setup, SetupFieldValue,
};
use engine::{AccountKind, DecisionReason, GameSession, Side};

#[test]
fn cash_pressure_uses_net_worth_and_strict_boundaries() {
    assert!(!low_cash(10, 90));
    assert!(low_cash(9, 91));
    assert!(!low_cash(100, 0));
    assert!(!low_cash(0, 0));
    assert!(low_cash(0, 100));
}

// 这里的 10% 仅用于切分观测样本，不是交易条件。
fn low_cash(cash: i128, stock: i128) -> bool {
    cash * 10 < cash + stock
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
    let market = game.runtime_snapshot();
    let (mut count, mut cash, mut stock, mut poor, mut low_cash_stock) =
        (0, 0i128, 0i128, 0, 0i128);
    for id in game.account_roster() {
        let account = game.account(id).ok_or("名册中账户不存在")?;
        if account.kind() != AccountKind::Retail {
            continue;
        }
        let c = i128::from(account.cash().cents());
        let p: i128 = account
            .positions()
            .iter()
            .map(|(id, p)| i128::from(p.qty()) * i128::from(market.markets[id].last_close.cents()))
            .sum();
        count += 1;
        cash += c;
        stock += p;
        if low_cash(c, p) {
            poor += 1;
            low_cash_stock += p;
        }
    }
    assert_eq!(count, s.npcs.retail_count);
    assert_eq!(s.auction_ticks, 15);
    let (mut buys, mut sells, mut need, mut buy_shares, mut sell_shares) = (0, 0, 0, 0u128, 0u128);
    let (mut analysis_buys, mut analysis_sells, mut stop, mut profit) = (0u64, 0u64, 0u64, 0u64);
    for _ in 0..s.auction_ticks {
        game.step()?;
        for event in game.last_retail_decisions() {
            let delta = event.decision.executable_delta_shares;
            buys += u64::from(delta > 0);
            sells += u64::from(delta < 0);
            let reason = event.decision.reason;
            analysis_buys += u64::from(delta > 0 && reason == DecisionReason::PersonalAnalysis);
            analysis_sells += u64::from(delta < 0 && reason == DecisionReason::PersonalAnalysis);
            stop += u64::from(delta < 0 && reason == DecisionReason::PositionRisk);
            profit += u64::from(delta < 0 && reason == DecisionReason::TakeProfit);
            need += u64::from(event.decision.reason == DecisionReason::LiquidityNeed);
        }
        for event in game.last_retail_order_events() {
            if let RetailOrderDiagnosticEvent::Submitted { side, qty, .. } = event {
                match side {
                    Side::Buy => buy_shares += u128::from(*qty),
                    Side::Sell => sell_shares += u128::from(*qty),
                }
            }
        }
    }
    println!("{seed},{count},{cash},{stock},{poor},{low_cash_stock},{buys},{sells},{need},{buy_shares},{sell_shares},{analysis_buys},{analysis_sells},{stop},{profit}");
    Ok(())
}
