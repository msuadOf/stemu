//! 研究用逐日订单索引，按 ADR-0042 追踪计划买单。
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stock_scoped_and_partial() {
        let mut book = TicketBook::default();
        book.add(0, 7, 3, 200);
        book.add(1, 7, 4, 100);
        assert_eq!(book.fill(0, 7, 100), Some(3));
        assert_eq!(book.fill(0, 7, 100), Some(3));
        assert_eq!(book.fill(1, 7, 100), Some(4));
        assert_eq!(book.fill(1, 9, 100), None);
    }
    #[test]
    #[should_panic(expected = "买单成交超过原量")]
    fn overfill() {
        let mut book = TicketBook::default();
        book.add(0, 7, 3, 100);
        book.fill(0, 7, 200);
    }
}

#[derive(Default)]
pub(crate) struct TicketBook(std::collections::BTreeMap<(u32, u64), (u64, u64)>);
impl TicketBook {
    fn add(&mut self, code: u32, id: u64, owner: u64, qty: u64) {
        assert!(self.0.insert((code, id), (owner, qty)).is_none());
    }
    fn fill(&mut self, code: u32, id: u64, qty: u64) -> Option<u64> {
        let (owner, remaining) = self.0.get_mut(&(code, id))?;
        *remaining = remaining.checked_sub(qty).expect("买单成交超过原量");
        Some(*owner)
    }
    pub(crate) fn record(&mut self, session: &engine::GameSession, n: usize) {
        use engine::diagnostics::causal::CausalFactKind as F;
        let tick = session.tick();
        let facts = session.causal_facts_since(n).expect("订单因果序列");
        let mut owners = std::collections::BTreeMap::new();
        for f in &facts {
            match &f.kind {
                F::Submitted(o) if o.side == engine::Side::Buy && o.plan.is_some() => {
                    self.add(o.code.0, o.order.0, o.account.0, o.qty);
                    eprintln!(
                        "J,{tick},{},{},{},{},{}",
                        o.account.0,
                        o.code.0,
                        o.plan.unwrap().sequence,
                        o.order.0,
                        o.qty
                    );
                }
                F::Filled {
                    code,
                    order,
                    account,
                    ..
                } => {
                    owners.insert((*code, *order), *account);
                }
                _ => {}
            }
        }
        for f in facts {
            if let F::Execution {
                code,
                maker,
                taker,
                qty,
                side,
                price_cents,
                ..
            } = f.kind
            {
                if let Some(owner) = self.fill(code.0, taker.0, qty) {
                    assert_eq!(owner, owners[&(code, taker)].0);
                    let same = u8::from(owner == owners[&(code, maker)].0);
                    let role = match side {
                        Some(engine::Side::Buy) => "B",
                        Some(engine::Side::Sell) => "S",
                        None => "A",
                    };
                    eprintln!(
                        "K,{tick},{},{},{qty},{role},{price_cents},{same}",
                        code.0, taker.0
                    );
                }
            }
        }
    }
}
