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
        assert_eq!(m.csv(Some(403), Some(405), true), "404,250,100600,403,405,50,200,0");
    }

    #[test]
    fn no_auction_quotes() {
        let mut m = Minute::default();
        assert_eq!(m.csv(None,None,false),",0,0,,,0,0,0");
        m.trade(402, 100, false);
        assert_eq!(m.csv(None,None,false),"402,100,40200,,,0,0,0");
    }

    #[test]
    #[should_panic(expected = "连续成交分腿不守恒")]
    fn rejects_missing_taker() {
        let mut m=Minute::default();
        m.trade(402,100,false);
        m.csv(None,None,true);
    }

    #[test]
    fn sixth_bid_is_inside_five_tick_range() {
        let bids = [(50,1),(49,10),(48,20),(47,30),(46,40),(45,50),(41,60)];
        let asks = [(51,30),(53,50),(56,100)];
        assert_eq!(depth(50,&bids,&asks), "50,1,49,10,48,20,47,30,46,40,51,30,53,50,56,100,,,,,50,5,2");
        assert_eq!(depth(50,&[],&[]).split(',').count(),23);
    }

    #[test]
    #[should_panic(expected = "盘口非严格排序")]
    fn must_not_sort_bad_book() {
        depth(50,&[],&[(53,1),(52,2)]);
    }
}
