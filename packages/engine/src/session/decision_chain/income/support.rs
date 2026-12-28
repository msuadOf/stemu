// 单体累计净利可作本人归属收益，合并口径缺归母拆分时该年不可用。
// 合并经营现金流没有可靠归母拆分，不得把集团净额借给母公司。
pub(super) fn attributable(
    standalone: bool,
    parent: Option<i128>,
    cumulative: i128,
    operating: i128,
) -> Option<(i128, Option<i128>)> {
    if standalone {
        Some((parent.unwrap_or(cumulative), Some(operating)))
    } else {
        parent.map(|income| (income, None))
    }
}

// 未来每股份额不超过最新方案或本人已知同单位方案的均值。
// 用历年归母利润与可归属经营现金净额覆盖最新方案总额，逐年截在 0 到 100%，
// 防止单年异常盈利抵消其他年份的亏损。缺报告不按亏损算，缺归母现金流不借集团总量。
pub(super) fn supported(
    latest: i64,
    total: i64,
    past: impl Iterator<Item = i64>,
    years: impl Iterator<Item = (i128, Option<i128>)>,
) -> i64 {
    assert!(total > 0 && latest > 0, "已批准派现金额必须为正");
    let latest = i128::from(latest);
    let total = i128::from(total);
    let (sum, n) = past.fold((latest, 1), |(sum, n), amount| {
        (sum + i128::from(amount), n + 1)
    });
    let history = latest.min(sum / n);
    let (sum, n) = years.fold((0, 0), |(sum, n), (profit, cash)| {
        let covered = cash
            .map_or(profit, |value| value.min(profit))
            .clamp(0, total);
        // 先按年换算到每股分，两个正 i64 的乘积在 i128 范围内。
        (sum + latest * covered / total, n + 1)
    });
    if n > 0 {
        history.min(sum / n) as i64
    } else {
        history as i64
    }
}

#[cfg(test)]
mod tests {
    use super::supported;

    #[test]
    fn known_payout_history_and_annual_coverage_limit_one_off_yields() {
        let latest = 80;
        let gross = 800;
        let estimate = |past: &[i64], years: &[(i128, Option<i128>)]| {
            supported(latest, gross, past.iter().copied(), years.iter().copied())
        };
        assert_eq!(estimate(&[], &[]), 80);
        assert_eq!(estimate(&[20, 20], &[]), 40);
        assert_eq!(estimate(&[200], &[]), 80);
        assert_eq!(estimate(&[], &[(1000, Some(400))]), 40);
        assert_eq!(estimate(&[], &[(400, Some(1000))]), 40);
        assert_eq!(estimate(&[], &[(800, None), (-100, None)]), 40);
        assert_eq!(estimate(&[], &[(800, Some(-1))]), 0);
        assert_eq!(estimate(&[], &[(i128::MAX, Some(i128::MAX))]), 80);
        assert_eq!(estimate(&[20], &[(300, None)]), 30);
    }
}

#[test]
fn consolidated_cash_and_group_earnings_cannot_replace_parent_income() {
    assert_eq!(attributable(false, None, 50, 200), None);
    assert_eq!(attributable(false, Some(20), 50, 200), Some((20, None)));
    assert_eq!(attributable(true, None, 50, 200), Some((50, Some(200))));
}
