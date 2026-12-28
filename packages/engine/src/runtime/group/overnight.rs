//! 机构在自由高抛前，以可见买方需求评估继续持有到下一交易日的价值。

/// 游戏假设：正向五档失衡越强、买一相对本人拟卖量越厚，越相信当日涨幅能再延续一天。
/// 若未延续，持有人以本人认为不利的价格变动门槛估算隔夜回撤。两种情形等值时保留原交易意愿。
pub(crate) fn prefer_holding(
    price: i64,
    reference: i64,
    imbalance: f64,
    bid_qty: u64,
    sale_qty: u64,
    adverse_move_bp: u32,
) -> bool {
    debug_assert!(reference > 0 && sale_qty > 0 && adverse_move_bp > 0);
    debug_assert!((-1.0..=1.0).contains(&imbalance));
    if price <= reference || imbalance <= 0.0 {
        return false;
    }
    let rise_bp = (price - reference) as f64 * 10_000.0 / reference as f64;
    let continuation = imbalance * bid_qty as f64 / (bid_qty as f64 + sale_qty as f64);
    continuation * rise_bp > (1.0 - continuation) * f64::from(adverse_move_bp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prospective_gain_must_outweigh_the_personal_reversal_scenario() {
        // 延续概率为 1/2，预期上行 500 bp。不同持有人担心的回撤幅度不同。
        assert!(prefer_holding(1050, 1000, 1.0, 500, 500, 300));
        assert!(!prefer_holding(1050, 1000, 1.0, 500, 500, 500));
        assert!(!prefer_holding(1050, 1000, 1.0, 500, 500, 700));
    }

    #[test]
    fn stale_or_weak_demand_cannot_justify_waiting_for_another_rise() {
        assert!(!prefer_holding(1000, 1000, 1.0, 900, 100, 300));
        assert!(!prefer_holding(990, 1000, 1.0, 900, 100, 300));
        assert!(!prefer_holding(1050, 1000, -0.1, 900, 100, 300));
        assert!(!prefer_holding(1050, 1000, 1.0, 10, 100, 300));
        assert!(!prefer_holding(1050, 1000, 0.2, 900, 100, 300));
        assert!(prefer_holding(1050, 1000, 0.8, 900, 100, 300));
        assert!(prefer_holding(i64::MAX, 1, 1.0, u64::MAX, u64::MAX, 300));
    }
}
