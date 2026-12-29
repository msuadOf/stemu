#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_weighted_amount_and_last_are_distinct() {
        let mut m = Minute::default();
        m.trade(202, 100);
        m.trade(201, 300);
        assert_eq!((m.amount, m.qty, m.last), (80500, 400, Some(201)));
        assert_eq!(
            m.csv(Some(200), None, 50, 100, 250, true),
            "201,400,80500,200,,50,100,250"
        );
    }
    #[test]
    fn no_print_or_auction_must_not_invent_book_or_trade() {
        let mut m = Minute::default();
        assert_eq!(m.csv(None, None, 0, 0, 0, true), ",0,0,,,0,0,0");
        m.trade(500, 100);
        assert_eq!(m.csv(None, None, 0, 0, 0, false), "500,100,50000,,,0,0,0");
    }
    #[test]
    #[should_panic(expected = "逐笔与方向")]
    fn double_counted_self_trade_fails() {
        let mut m = Minute::default();
        m.trade(500, 100);
        m.csv(None, None, 100, 100, 0, true);
    }
}

/// 只累加真实撮合。价格和金额为分，数量为股。无成交时 last 保持为空。
#[derive(Default, Copy, Clone)]
pub struct Minute {
    amount: u128,
    qty: u64,
    last: Option<i64>,
}
impl Minute {
    pub fn trade(&mut self, cents: i64, qty: u64) {
        assert!(cents > 0 && qty > 0);
        self.last = Some(cents);
        self.qty = self.qty.checked_add(qty).expect("分钟成交量越界");
        self.amount += cents as u128 * u128::from(qty);
    }
    pub fn csv(
        &self,
        bid: Option<i64>,
        ask: Option<i64>,
        own: u64,
        buy: u64,
        sell: u64,
        continuous: bool,
    ) -> String {
        if continuous {
            assert_eq!(own + buy + sell, self.qty, "逐笔与方向统计不一致");
        } else {
            assert!(bid.is_none() && ask.is_none() && own <= self.qty && buy + sell == 0);
        }
        let show = |v: Option<i64>| v.map_or_else(String::new, |p| p.to_string());
        format!(
            "{},{},{},{},{},{own},{buy},{sell}",
            show(self.last),
            self.qty,
            self.amount,
            show(bid),
            show(ask)
        )
    }
}
