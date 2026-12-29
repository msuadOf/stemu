//! 固定五股、分钟粒度及原始资金，沿用 R10 成交观测。
#[path = "../../../../market-emergence/setup.rs"]
mod original;
use engine::SessionSetup;
pub fn configure(mode: &str) -> SessionSetup {
    assert_eq!(mode, "base");
    let s = original::setup(false, 1);
    assert!(s.etf_market.is_none() && s.stabilization_fund.is_none() && s.company_system.is_none());
    assert_eq!(
        (s.stocks.len(), s.ticks_per_day, s.t1_enabled),
        (5, 255, true)
    );
    s
}
#[derive(Default, Clone, Copy)]
pub struct Activity {
    pub active: u64,
    pub two: u64,
    pub gap: u64,
    pub longest: u64,
    pub buy: u64,
    pub sell: u64,
}
#[test]
fn quiet_uses_executions_and_resets() {
    let mut a = Activity::default();
    for (b, s) in [(0, 0), (0, 0), (200, 0), (0, 0), (100, 100)] {
        a.push(b, s, false);
    }
    assert_eq!((a.active, a.two, a.longest, a.gap), (2, 1, 2, 0));
    a.push(0, 0, true);
    assert_eq!((a.active, a.gap), (2, 0));
}

impl Activity {
    pub fn push(&mut self, b: u64, s: u64, same: bool) {
        self.active += u64::from(b + s > 0);
        self.two += u64::from(b > 0 && s > 0);
        self.buy += b;
        self.sell += s;
        self.gap = if b + s == 0 && !same { self.gap + 1 } else { 0 };
        self.longest = self.longest.max(self.gap);
    }
}

pub fn legs(game: &engine::GameSession, n: usize, own: [u64; 5]) -> [(u64, u64, bool); 5] {
    use engine::diagnostics::causal::CausalFactKind as F;
    let facts = game.causal_facts_since(n).expect("逐笔读取失败");
    let mut owners = std::collections::BTreeMap::new();
    if own.iter().any(|q| *q > 0) {
        for f in &facts {
            if let F::Filled {
                code,
                order,
                account,
                ..
            } = f.kind
            {
                owners.insert((code, order), account);
            }
        }
    }
    let mut same = [0; 5];
    let mut legs = [(0, 0, false); 5];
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
            if own[i] > 0 && owners[&(code, maker)] == owners[&(code, taker)] {
                same[i] += qty;
                legs[i].2 = true;
            } else {
                match side.expect("必须是连续竞价") {
                    engine::Side::Buy => legs[i].0 += qty,
                    engine::Side::Sell => legs[i].1 += qty,
                }
            }
        }
    }
    assert_eq!(same, own, "逐笔同主核对");
    legs
}
