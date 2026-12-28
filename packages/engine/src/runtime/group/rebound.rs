//! 底仓低吸后的短线兑现意愿。

/// 游戏假设：以首次建仓参照识别后续低吸，以最近实际买价估计这次波段的毛收益。
/// 做 T 只要求个人中期止盈目标的一成，且最多让出最新成交价下一分钱。
/// 该判断不改变账户成本核算，也不代表扣除费用后必然盈利。
pub(super) fn worth_taking(entry: i64, buy: i64, last: i64, bid: i64, profit_bp: u32) -> bool {
    buy > 0
        && buy < entry
        && bid > buy
        && bid >= last.saturating_sub(1)
        && i128::from(bid - buy) * 100_000 >= i128::from(buy) * i128::from(profit_bp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_bid_can_reward_one_accumulation_but_not_another() {
        assert!(worth_taking(1000, 990, 1001, 1000, 800));
        assert!(!worth_taking(1000, 990, 1001, 1000, 1500));
        assert!(!worth_taking(1000, 999, 1001, 1000, 800));
        assert!(!worth_taking(990, 990, 1001, 1000, 800));
        assert!(!worth_taking(1000, 970, 1001, 990, 800));
    }
}
