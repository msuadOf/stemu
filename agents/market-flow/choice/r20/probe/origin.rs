//! R15 分时逐笔归因。按 ADR-0042 区分成交腿与主动方向。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retain_motive_across_ticks_and_partial_fills() {
        let mut m = Origins::default();
        m.add((2, 8), 508, 'T', Side::Buy, 100, 16);
        m.add((3, 8), 508, 'P', Side::Sell, 150, 17);
        assert_eq!(m.fill((3, 8), Side::Sell, 120), (508, 'P', 17));
        assert_eq!(m.fill((2, 8), Side::Buy, 100), (508, 'T', 16));
        assert_eq!(m.fill((3, 8), Side::Sell, 30), (508, 'P', 17));
    }
    #[test]
    #[should_panic(expected = "成交腿与委托方向不符")]
    fn cannot_swap_buy_and_sell() {
        let mut m = Origins::default();
        m.add((0, 1), 1, 'H', Side::Sell, 100, 1);
        m.fill((0, 1), Side::Buy, 100);
    }
    #[test]
    #[should_panic(expected = "成交量超过委托剩余量")]
    fn cannot_overfill() {
        let mut m = Origins::default();
        m.add((0, 1), 1, 'R', Side::Buy, 100, 1);
        m.fill((0, 1), Side::Buy, 101);
    }
}

use engine::diagnostics::causal::{CausalFactKind as F, OrderMotive as M};
use engine::Side;
use std::collections::BTreeMap;

struct Ticket {
    owner: u64,
    motive: char,
    side: Side,
    left: u64,
    tick: u64,
}

#[derive(Default)]
pub struct Origins(BTreeMap<(u32, u64), Ticket>);
impl Origins {
    fn add(&mut self, key: (u32, u64), owner: u64, motive: char, side: Side, left: u64, tick: u64) {
        assert!(
            self.0
                .insert(
                    key,
                    Ticket {
                        owner,
                        motive,
                        side,
                        left,
                        tick
                    }
                )
                .is_none(),
            "日内委托重复"
        );
    }
    fn fill(&mut self, key: (u32, u64), side: Side, qty: u64) -> (u64, char, u64) {
        let ticket = self.0.get_mut(&key).expect("找不到当日原委托");
        assert_eq!(ticket.side, side, "成交腿与委托方向不符");
        ticket.left = ticket.left.checked_sub(qty).expect("成交量超过委托剩余量");
        (ticket.owner, ticket.motive, ticket.tick)
    }
    pub fn record(&mut self, session: &engine::GameSession, n: usize, day: u32, tick: u64) {
        use std::fmt::Write;
        let mut out = String::new();
        for fact in session
            .causal_facts_since(n)
            .expect("读取逐拍委托和成交失败")
        {
            match &fact.kind {
                F::Submitted(o) => {
                    let m = match o.motive.expect("受理委托缺真实动机") {
                        M::Retail { .. } => 'R',
                        M::Hot { .. } => 'H',
                        M::InstitutionPlan { .. } => 'P',
                        M::InstitutionIntraday => 'T',
                        other => panic!("五股无玩家市场意外来源 {other:?}"),
                    };
                    self.add((o.code.0, o.order.0), o.account.0, m, o.side, o.qty, tick);
                    let s = if o.side == Side::Buy { 'B' } else { 'S' };
                    writeln!(
                        out,
                        "O,{day},{tick},{},N,{m},{s},{},{}",
                        o.code.0, o.qty, o.account.0
                    )
                    .unwrap();
                }
                F::Execution {
                    code,
                    maker,
                    taker,
                    qty,
                    side,
                    price_cents,
                    ..
                } => {
                    let (buy, b, bt) = self.fill((code.0, taker.0), Side::Buy, *qty);
                    let (sell, s, st) = self.fill((code.0, maker.0), Side::Sell, *qty);
                    let a = match side {
                        Some(Side::Buy) => 'B',
                        Some(Side::Sell) => 'S',
                        None => 'A',
                    };
                    writeln!(out,"O,{day},{tick},{},{a},{b},{s},{qty},{buy},{sell},{bt},{st},{price_cents},{},{}",code.0,taker.0,maker.0).unwrap();
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            eprint!("{out}");
        }
    }
}
