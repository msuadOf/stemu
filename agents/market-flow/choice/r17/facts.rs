//! 分时事实与完整盘口的聚合。价、额均用分，量均用股。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minute_uses_last_not_mean() {
        let mut m = Minute::default();
        m.trade(402, 200, false);
        m.trade(404, 50, true);
        m.buy = 200;
        assert_eq!(
            m.csv(Some(403), Some(405), true),
            "404,250,100600,403,405,50,200,0"
        );
    }

    #[test]
    fn no_auction_quotes() {
        let mut m = Minute::default();
        assert_eq!(m.csv(None, None, false), ",0,0,,,0,0,0");
        m.trade(402, 100, false);
        assert_eq!(m.csv(None, None, false), "402,100,40200,,,0,0,0");
    }

    #[test]
    #[should_panic(expected = "连续成交分腿不守恒")]
    fn rejects_missing_taker() {
        let mut m = Minute::default();
        m.trade(402, 100, false);
        m.csv(None, None, true);
    }

    #[test]
    fn sixth_bid_is_inside_five_tick_range() {
        let bids = [
            (50, 1),
            (49, 10),
            (48, 20),
            (47, 30),
            (46, 40),
            (45, 50),
            (41, 60),
        ];
        let asks = [(51, 30), (53, 50), (56, 100)];
        assert_eq!(
            depth(50, &bids, &asks),
            "50,1,49,10,48,20,47,30,46,40,51,30,53,50,56,100,,,,,50,5,2"
        );
        assert_eq!(depth(50, &[], &[]).split(',').count(), 23);
    }

    #[test]
    #[should_panic(expected = "盘口非严格排序")]
    fn must_not_sort_bad_book() {
        depth(50, &[], &[(53, 1), (52, 2)]);
    }
}

#[derive(Default, Clone, Copy)]
pub struct Minute {
    pub amount: u128,
    pub qty: u64,
    pub last: Option<i64>,
    pub own: u64,
    pub buy: u64,
    pub sell: u64,
    pub accepted: u64,
    pub cancelled: u64,
}
impl Minute {
    pub fn trade(&mut self, price: i64, qty: u64, same: bool) {
        assert!(price > 0 && qty > 0);
        self.amount += price as u128 * u128::from(qty);
        self.last = Some(price);
        self.qty += qty;
        if same {
            self.own += qty
        }
    }
    pub fn csv(&self, bid: Option<i64>, ask: Option<i64>, continuous: bool) -> String {
        if continuous {
            assert_eq!(
                self.own + self.buy + self.sell,
                self.qty,
                "连续成交分腿不守恒"
            );
        } else {
            assert!(bid.is_none() && ask.is_none() && self.buy + self.sell == 0);
        }
        let show = |v: Option<i64>| v.map_or_else(String::new, |p| p.to_string());
        format!(
            "{},{},{},{},{},{},{},{}",
            show(self.last),
            self.qty,
            self.amount,
            show(bid),
            show(ask),
            self.own,
            self.buy,
            self.sell
        )
    }
}

/// 完整价位计数独立于显示的前五档，防止遗漏与现价同档排队之后的第六档。
pub fn depth(last: i64, bids: &[(i64, u64)], asks: &[(i64, u64)]) -> String {
    assert!(last > 0);
    if let (Some(b), Some(a)) = (bids.first(), asks.first()) {
        assert!(b.0 < a.0, "连续拍末盘口交叉")
    }
    let mut out = Vec::with_capacity(23);
    let mut inside = [0; 2];
    for (idx, quotes) in [bids, asks].into_iter().enumerate() {
        let side = if idx == 0 { -1 } else { 1 };
        assert!(
            quotes.windows(2).all(|p| (p[1].0 - p[0].0) * side > 0),
            "盘口非严格排序"
        );
        for &(price, qty) in quotes {
            assert!(price > 0 && qty > 0);
            if (1..=5).contains(&((price - last) * side)) {
                inside[idx] += 1
            }
        }
        for i in 0..5 {
            if let Some((p, q)) = quotes.get(i) {
                out.push(p.to_string());
                out.push(q.to_string())
            } else {
                out.push(String::new());
                out.push(String::new())
            }
        }
    }
    out.push(last.to_string());
    out.extend(inside.map(|n| n.to_string()));
    out.join(",")
}
