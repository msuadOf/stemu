//! 机构用个人风险预算复核日内排队价与主动买入成本。

/// 游戏假设：日内被动单希望保留个人不利变动阈值的十分之一作为价格余量。
/// 买入取日内参考和观察价中较低者，卖出取较高者，再分别向外取整到分。
/// 只改善处于价差内的报价，原抽样偏移和申报边界仍由调用方处理。
pub(crate) fn reference(
    bid: Option<i64>,
    ask: Option<i64>,
    observation: i64,
    anchor: i64,
    adverse_bp: u32,
) -> (Option<i64>, Option<i64>) {
    let (Some(b), Some(a)) = (bid, ask) else {
        return (bid, ask);
    };
    let margin =
        |price: i64| ((i128::from(price) * i128::from(adverse_bp) + 99_999) / 100_000) as i64;
    let low = observation.min(anchor);
    let high = observation.max(anchor);
    let buy = low.saturating_sub(margin(low));
    let sell = high.saturating_add(margin(high));
    (
        Some(if b < buy && buy < a { buy } else { b }),
        Some(if b < sell && sell < a { sell } else { a }),
    )
}

/// 游戏假设：低吸做 T 最多用个人不利变动阈值的四分之一支付卖一溢价。
/// 按观察价计算，保留不足一个基点的差异，超预算时仍可排队。
pub(super) fn accepts_ask(observation: i64, ask: i64, adverse_bp: u32) -> bool {
    (i128::from(ask) - i128::from(observation)) * 4 * 10_000
        <= i128::from(observation) * i128::from(adverse_bp)
}

#[cfg(test)]
mod tests {
    use super::reference;

    #[test]
    fn ask_premium_uses_the_personal_budget_without_rounding() {
        let accepts = super::accepts_ask;
        assert!(!accepts(67506, 70933, 597));
        assert!(accepts(10000, 10100, 400));
        assert!(!accepts(10000, 10100, 399));
        assert!(accepts(10000, 9999, 0));
        assert!(accepts(i64::MAX, i64::MAX, 600));
    }

    #[test]
    fn prices_depend_on_personal_risk_and_keep_the_tighter_quote() {
        let quote = |risk| reference(Some(950), Some(1050), 1000, 1000, risk);
        assert_eq!(quote(300), (Some(997), Some(1003)));
        assert_eq!(quote(1000), (Some(990), Some(1010)));
        assert_eq!(
            reference(Some(999), Some(1001), 1000, 1000, 300),
            (Some(999), Some(1001))
        );
    }

    #[test]
    fn preserve_single_sided_and_stale_opposite_books() {
        for (bid, ask) in [
            (None, None),
            (Some(950), None),
            (None, Some(1050)),
            (Some(970), Some(980)),
            (Some(1020), Some(1030)),
        ] {
            assert_eq!(reference(bid, ask, 1000, 1000, 300), (bid, ask));
        }
    }

    #[test]
    fn require_both_references_and_round_outward() {
        assert_eq!(
            reference(Some(930), Some(1090), 1001, 1030, 300),
            (Some(997), Some(1034))
        );
        assert_eq!(reference(Some(1), Some(3), 2, 2, 1), (Some(1), Some(3)));
    }
}
