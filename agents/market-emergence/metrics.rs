#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_without_queue_is_not_a_seal() {
        let mut s = Stats::new(1100, 900);
        s.trade(1100, 100);
        s.quote(Some(1099), None);
        s.trade(1010, 400);
        assert_eq!((s.upper_qty, s.volume), (100, 500));
        assert_eq!((s.sealed, s.reopened, s.after_low), (false, false, None));
    }

    #[test]
    fn removal_of_queue_and_trading_below_limit_are_distinct() {
        let mut s = Stats::new(1100, 900);
        s.trade(1100, 100);
        s.quote(Some(1100), None);
        s.trade(1100, 400);
        s.quote(None, None);
        assert!(s.sealed && s.reopened);
        assert_eq!(s.after_low, None);
        s.trade(1050, 500);
        s.quote(Some(1100), None);
        s.trade(1100, 200);
        s.trade(1060, 100);
        assert_eq!(s.after_low, Some(1050));
        assert_eq!((s.upper_qty, s.volume), (700, 1300));
    }

    #[test]
    fn lower_trade_volume_is_single_sided() {
        let mut s = Stats::new(1100, 900);
        s.trade(900, 200);
        s.quote(None, Some(900));
        assert_eq!((s.lower_qty, s.upper_qty, s.volume), (200, 0, 200));
        assert!(s.lower_sealed && !s.sealed);
    }
}

/// 仅用真实成交和连续竞价每拍末的盘口。未采样到的拍内封单不推断。
#[derive(Default)]
pub struct Stats {
    pub upper: i64,
    pub lower: i64,
    pub volume: u64,
    pub upper_qty: u64,
    pub lower_qty: u64,
    pub sealed: bool,
    pub lower_sealed: bool,
    pub reopened: bool,
    pub after_low: Option<i64>,
    pub sealed_ticks: u64,
    pub post_seal_upper_qty: u64,
    pub upper_sellers: [u64; 3],
    pub break_sellers: [u64; 3],
    pub post_break_high: Option<i64>,
}

impl Stats {
    pub fn new(upper: i64, lower: i64) -> Self {
        Self {
            upper,
            lower,
            ..Self::default()
        }
    }

    pub fn trade(&mut self, price: i64, qty: u64) {
        assert!((self.lower..=self.upper).contains(&price) && qty > 0);
        self.volume += qty;
        if price == self.upper {
            self.upper_qty += qty;
            if self.sealed {
                self.post_seal_upper_qty += qty;
            }
        }
        if price == self.lower {
            self.lower_qty += qty;
        }
        if self.sealed && price < self.upper {
            self.reopened = true;
            self.after_low = Some(self.after_low.map_or(price, |low| low.min(price)));
        }
        if self.after_low.is_some() {
            self.post_break_high = Some(self.post_break_high.map_or(price, |high| high.max(price)));
        }
    }

    pub fn quote(&mut self, bid: Option<i64>, ask: Option<i64>) {
        let upper_queue = bid == Some(self.upper) && ask.is_none();
        self.reopened |= self.sealed && !upper_queue;
        self.sealed |= upper_queue;
        self.sealed_ticks += u64::from(upper_queue);
        self.lower_sealed |= ask == Some(self.lower) && bid.is_none();
    }
}

#[test]
fn first_seal_excludes_prior_volume_and_tracks_later_range() {
    let mut s = Stats::new(1100, 900);
    s.trade(1100, 100);
    s.quote(Some(1100), None);
    s.trade(1100, 200);
    s.quote(None, None);
    s.trade(1050, 300);
    s.trade(1030, 100);
    s.trade(1100, 400);
    assert_eq!(s.post_seal_upper_qty, 600);
    assert_eq!(s.post_break_high, Some(1100));
    assert_eq!(s.after_low, Some(1030));
}
