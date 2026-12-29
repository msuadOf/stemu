//! 双账户试验独立核账。主动方向来自 Execution.side，受理不代表成交。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_fill_two_prices_and_passive_residual_are_distinct() {
        let mut order = Ticket::new(1, 504, true, Side::Buy, 6000);
        order.fill(1, 2000, 900, true);
        order.fill(1, 1000, 901, true);
        order.fill(2, 3000, 901, false);
        assert_eq!(
            (order.active, order.filled, order.levels.len()),
            (3000, 6000, 2)
        );
    }
    #[test]
    #[should_panic(expected = "委托累计成交越界")]
    fn overfill_fails() {
        Ticket::new(1, 5, false, Side::Sell, 200).fill(2, 300, 900, false);
    }
    #[test]
    #[should_panic(expected = "不能把在途旧单算作主动成交")]
    fn passive_is_not_active() {
        Ticket::new(1, 5, false, Side::Sell, 200).fill(2, 100, 900, true);
    }
    #[test]
    #[should_panic(expected = "卖出超过隔夜底仓")]
    fn t1_disallows_intraday_resale() {
        validate((5000, 100), (5000, 100), 200, 200, 0);
    }
    #[test]
    fn funded_round_trip_uses_overnight_shares() {
        validate((5000, 1000), (4998, 1000), 200, 200, -2);
    }
}

use engine::diagnostics::causal::{CausalFact, CausalFactKind as F, OrderMotive};
use engine::{AccountId, AccountKind, GameSession, Side, StockId};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

struct Ticket {
    tick: u64,
    account: u64,
    inst: bool,
    side: Side,
    qty: u64,
    filled: u64,
    active: u64,
    levels: BTreeSet<i64>,
}
impl Ticket {
    fn new(tick: u64, account: u64, inst: bool, side: Side, qty: u64) -> Self {
        assert!(qty > 0);
        Self {
            tick,
            account,
            inst,
            side,
            qty,
            filled: 0,
            active: 0,
            levels: BTreeSet::new(),
        }
    }
    fn fill(&mut self, tick: u64, qty: u64, price: i64, active: bool) {
        self.filled += qty;
        assert!(self.filled <= self.qty, "委托累计成交越界");
        if active {
            assert_eq!(tick, self.tick, "不能把在途旧单算作主动成交");
            self.active += qty;
            self.levels.insert(price);
        }
    }
}

fn validate(start: (i64, u64), end: (i64, u64), buy: u64, sell: u64, net: i128) {
    assert!(sell <= start.1, "卖出超过隔夜底仓");
    assert_eq!(start.1 - sell + buy, end.1, "逐户股份不守恒");
    assert_eq!(
        i128::from(start.0) + net,
        i128::from(end.0),
        "含费逐户现金不守恒"
    );
}
struct Member {
    code: StockId,
    symbol: String,
    kind: AccountKind,
    start: (i64, u64),
}
impl Member {
    fn assets(game: &GameSession, id: AccountId, code: StockId) -> (i64, u64) {
        let a = game.account(id).expect("缺少双账户名册");
        assert!(
            a.positions()
                .iter()
                .all(|(c, p)| *c == code || p.qty() == 0),
            "出现跨股持仓"
        );
        (a.cash().cents(), a.position(&code).map_or(0, |p| p.qty()))
    }
}
pub struct Day {
    members: BTreeMap<AccountId, Member>,
    book: BTreeMap<(StockId, u64), Ticket>,
}
impl Day {
    pub fn new(game: &GameSession, symbols: &BTreeMap<StockId, String>, first: bool) -> Self {
        let mut members = BTreeMap::new();
        for kind in [AccountKind::Inst, AccountKind::Retail] {
            let ids: Vec<_> = game
                .account_roster()
                .into_iter()
                .filter(|id| game.account(*id).expect("名册完整").kind() == kind)
                .collect();
            assert_eq!(ids.len(), symbols.len());
            for (id, (&code, symbol)) in ids.into_iter().zip(symbols) {
                let start = Member::assets(game, id, code);
                if first {
                    assert!(start.0 > 0 && start.1 >= 100, "开局资金或底仓不足");
                }
                assert!(members
                    .insert(
                        id,
                        Member {
                            code,
                            symbol: symbol.clone(),
                            kind,
                            start
                        }
                    )
                    .is_none());
            }
        }
        Self {
            members,
            book: BTreeMap::new(),
        }
    }
    pub fn record(&mut self, tick: u64, continuous: bool, facts: &[CausalFact]) -> [[u64; 4]; 5] {
        let mut volumes = [[0; 4]; 5];
        for f in facts {
            if let F::Submitted(o) = &f.kind {
                let a = &self.members[&o.account];
                assert_eq!(a.code, o.code, "受理跨股委托");
                assert_eq!(o.motive, Some(OrderMotive::SimpleNpc { kind: a.kind }));
                assert!(
                    self.book
                        .insert(
                            (o.code, o.order.0),
                            Ticket::new(
                                tick,
                                o.account.0,
                                a.kind == AccountKind::Inst,
                                o.side,
                                o.qty
                            )
                        )
                        .is_none(),
                    "日内重复订单"
                );
            }
        }
        for f in facts {
            if let F::Execution {
                code,
                maker,
                taker,
                price_cents,
                qty,
                side,
                ..
            } = f.kind
            {
                let i = code.0 as usize;
                let sell = self.book[&(code, maker.0)].account;
                let buy = self.book[&(code, taker.0)].account;
                assert_ne!(sell, buy, "同户自成交");
                for (id, direction) in [(maker, Side::Sell), (taker, Side::Buy)] {
                    let order = self.book.get_mut(&(code, id.0)).expect("成交缺受理");
                    assert_eq!(order.side, direction);
                    let active = continuous && side == Some(direction);
                    order.fill(tick, qty, price_cents, active);
                    if active {
                        let j = 2 * usize::from(!order.inst) + usize::from(direction == Side::Sell);
                        volumes[i][j] += qty;
                    }
                }
            }
        }
        volumes
    }
    pub fn close(
        self,
        game: &GameSession,
        first: u64,
        day: u32,
        date: &str,
        accounts: &mut impl Write,
        orders: &mut impl Write,
    ) -> std::io::Result<()> {
        let mut filled = BTreeMap::<u64, [u64; 2]>::new();
        for ((code, id), o) in self.book {
            let a = &self.members[&AccountId(o.account)];
            assert_eq!(a.code, code);
            let passive = o.filled - o.active;
            filled.entry(o.account).or_default()[usize::from(o.side == Side::Sell)] += o.filled;
            writeln!(
                orders,
                "{day},{date},{},{},{id},{},{:?},{:?},{},{},{passive},{}",
                a.symbol,
                o.tick,
                o.account,
                a.kind,
                o.side,
                o.qty,
                o.active,
                o.levels.len()
            )?;
        }
        for (id, a) in self.members {
            let end = Member::assets(game, id, a.code);
            let mut legs = [0; 2];
            let (mut net, mut fees) = (0i128, 0i128);
            for r in game
                .personal_trade_confirmations(id)
                .into_iter()
                .flatten()
                .filter(|r| r.receipt_id >= first)
            {
                assert_eq!(r.stock, a.code, "交割存在跨股成交");
                let sell = r.side == Side::Sell;
                legs[usize::from(sell)] += r.quantity_shares;
                let gross = i128::from(r.gross_cents);
                net += if sell { gross } else { -gross };
                fees += i128::from(r.actual_fees.total().expect("缺少交割费用").cents());
            }
            let [buy, sell] = legs;
            assert_eq!(
                filled.remove(&id.0).unwrap_or([0; 2]),
                legs,
                "逐单与交割数量不一致"
            );
            validate(a.start, end, buy, sell, net - fees);
            writeln!(
                accounts,
                "{day},{date},{},{},{:?},{},{},{},{},{buy},{sell},{fees}",
                a.symbol, id.0, a.kind, a.start.0, end.0, a.start.1, end.1
            )?;
        }
        assert!(filled.is_empty());
        Ok(())
    }
}
