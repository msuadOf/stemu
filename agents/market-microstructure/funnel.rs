//! 生产引擎的散户买入决策漏斗。以股票日为单位，同时保留其他股票作对照。
#[path = "../market-emergence/setup.rs"]
mod setup;

#[cfg(test)]
use engine::DecisionReason;
use engine::{
    session::RetailOrderDiagnosticEvent as Order, AccountId, AccountKind, GameSession,
    PositionAction, PositionDecision, Side, StockId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Stats {
    holders: usize,
    cash_covers_lot: usize,
    people: BTreeSet<AccountId>,
    checked: usize,
    selected: usize,
    other_buy: usize,
    buy_action: usize,
    buy_target: usize,
    buy_executable: usize,
    buy_round_lot: usize,
    buy_submitted: usize,
    sell_submitted: usize,
    rejected: usize,
    aborted: usize,
    choices: BTreeMap<String, usize>,
}

impl Stats {
    // 只在该股确实进入本人的诊断记录时调用。不同股票的 checked 不可加总。
    fn observe(
        &mut self,
        account: AccountId,
        code: StockId,
        decision: &PositionDecision,
        lot: u32,
    ) {
        self.people.insert(account);
        self.checked += 1;
        let buy = matches!(
            decision.action,
            PositionAction::TryBuy | PositionAction::Add
        );
        if decision.code != Some(code) {
            self.other_buy += usize::from(buy && decision.code.is_some());
            return;
        }
        self.selected += 1;
        *self
            .choices
            .entry(format!("{:?}.{:?}", decision.action, decision.reason))
            .or_default() += 1;
        self.buy_action += usize::from(buy);
        self.buy_target += usize::from(decision.desired_delta_shares > 0);
        self.buy_executable += usize::from(decision.executable_delta_shares > 0);
        self.buy_round_lot += usize::from(decision.executable_delta_shares >= i64::from(lot));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let seed = args.next().ok_or("缺少 seed")?.parse::<u64>()?;
    let days = args.next().ok_or("缺少交易日数")?.parse::<u32>()?;
    let focus = args.next();
    if days == 0 || args.next().is_some() {
        return Err("用法：funnel seed 正整数交易日数 [跟踪的证券代码]".into());
    }
    let setup = setup::setup(false, 1);
    let mut game = GameSession::new(setup.clone(), seed)?;
    let mut names = BTreeMap::new();
    for spec in &setup.stocks {
        names.insert(
            game.stock_id(&spec.code.0).ok_or("缺少 StockId")?,
            &spec.code.0,
        );
    }
    let focus = focus
        .map(|code| {
            game.stock_id(&code)
                .ok_or_else(|| format!("未知证券 {code}"))
        })
        .transpose()?;
    let config = &setup.config;
    println!("seed,date,code,retail_accounts,holders,cash_covers_lot,decisions,checked_people,checked,selected,other_buy,buy_action,buy_target,buy_executable,buy_round_lot,buy_submitted,sell_submitted,rejected,aborted,choices");
    for _ in 0..days {
        while game.day() == game.civil_clock().completed_trading_sessions_expected()? {
            game.end_civil_day()?;
        }
        let date = game.civil_date();
        let start = game.runtime_snapshot();
        let mut people = Vec::new();
        for id in game.account_roster() {
            let account = game.account(id).ok_or("账户名册缺失")?;
            if account.kind() == AccountKind::Retail {
                people.push(account);
            }
        }
        let count = people.len();
        let mut stocks = BTreeMap::new();
        for code in names.keys() {
            let gross = start.markets[code]
                .last_close
                .mul_shares(u64::from(config.lot_size))?;
            let cost = gross
                .add(config.commission(gross)?)?
                .add(config.transfer_fee(gross)?)?;
            let mut row = Stats::default();
            for account in &people {
                row.holders += usize::from(account.position(code).is_some_and(|p| p.qty() > 0));
                row.cash_covers_lot += usize::from(account.cash() >= cost);
            }
            stocks.insert(*code, row);
        }

        let mut decisions = 0;
        for day_tick in 1..=setup.ticks_per_day {
            let phase = game.phase();
            game.step()?;
            let tick = game.tick();
            for entry in game.last_retail_decisions() {
                decisions += 1;
                let record = game
                    .npc_decision_trace(entry.account)
                    .and_then(|mut records| records.pop())
                    .ok_or_else(|| format!("{date} tick {tick} {:?} 缺诊断记录", entry.account))?;
                if record.tick != tick
                    || record.account != entry.account
                    || entry
                        .decision
                        .code
                        .is_some_and(|c| !record.codes.contains(&c))
                {
                    return Err(format!("{date} tick {tick} 观察与决策不匹配 {record:?}").into());
                }
                if entry.decision.code == focus
                    && focus.is_some()
                    && entry.decision.desired_delta_shares > 0
                {
                    eprintln!(
                        "{date} {day_tick} {phase:?} {:?} {:?}",
                        entry.account, entry.decision
                    );
                }
                for code in record.codes {
                    stocks.get_mut(&code).ok_or("观察到非样本股")?.observe(
                        entry.account,
                        code,
                        &entry.decision,
                        config.lot_size,
                    );
                }
            }
            for event in game.last_retail_order_events() {
                if let Order::Submitted {
                    side: Side::Buy,
                    code,
                    ..
                }
                | Order::Rejected { code, .. }
                | Order::Aborted { code, .. } = event
                {
                    if Some(*code) == focus {
                        eprintln!("{date} {day_tick} {phase:?} {event:?}");
                    }
                }
                match event {
                    Order::Submitted { code, side, .. } => {
                        let row = stocks.get_mut(code).ok_or("非样本股委托")?;
                        match side {
                            Side::Buy => row.buy_submitted += 1,
                            Side::Sell => row.sell_submitted += 1,
                        }
                    }
                    Order::Rejected { code, .. } => {
                        stocks.get_mut(code).ok_or("非样本股拒单")?.rejected += 1
                    }
                    Order::Aborted { code, .. } => {
                        stocks.get_mut(code).ok_or("非样本股中止")?.aborted += 1
                    }
                    Order::Filled { .. } | Order::Canceled { .. } => {}
                }
            }
        }
        for (code, row) in stocks {
            let choices = row
                .choices
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("|");
            println!("{seed},{date},{},{count},{},{},{decisions},{},{},{},{},{},{},{},{},{},{},{},{},{choices}", names[&code], row.holders,row.cash_covers_lot,row.people.len(),row.checked,row.selected,row.other_buy,row.buy_action,row.buy_target,row.buy_executable,row.buy_round_lot,row.buy_submitted,row.sell_submitted,row.rejected,row.aborted);
        }
        game.end_civil_day()?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_stock_is_not_always_selected() {
        let mut s = Stats::default();
        let decision = PositionDecision {
            code: Some(StockId(1)),
            action: PositionAction::Add,
            reason: DecisionReason::PersonalAnalysis,
            target_position_fraction: 0.5,
            desired_delta_shares: 150,
            executable_delta_shares: 150,
        };
        s.observe(AccountId(1), StockId(0), &decision, 100);
        assert_eq!((s.checked, s.selected, s.other_buy), (1, 0, 1));
        assert_eq!(
            (
                s.buy_action,
                s.buy_target,
                s.buy_executable,
                s.buy_submitted
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn repeats_and_sub_lot_targets_are_not_new_buyers_or_orders() {
        let mut s = Stats::default();
        let mut d = PositionDecision {
            code: Some(StockId(0)),
            action: PositionAction::TryBuy,
            reason: DecisionReason::BaselinePositioning,
            target_position_fraction: 0.5,
            desired_delta_shares: 50,
            executable_delta_shares: 50,
        };
        s.observe(AccountId(1), StockId(0), &d, 100);
        d.executable_delta_shares = 0;
        s.observe(AccountId(1), StockId(0), &d, 100);
        assert_eq!((s.checked, s.people.len(), s.selected), (2, 1, 2));
        assert_eq!(
            (
                s.buy_action,
                s.buy_target,
                s.buy_executable,
                s.buy_round_lot,
                s.buy_submitted
            ),
            (2, 2, 1, 0, 0)
        );
    }
}
