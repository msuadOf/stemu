//! 动量游资用超额动量和成交活跃度权衡排队风险。

// 已经通过动量和量比门槛。超出个人趋势要求的部分越多、量能相对本人
// 要求越充足，越愿意承担隔夜风险。薄队列需补偿逆向选择，厚队列有等待成本。
pub(crate) fn queue_budget(
    size: u64,
    strength: f64,
    change: f64,
    threshold: f64,
    volume: f64,
    confirmation: f64,
) -> u64 {
    if change <= threshold || volume <= 0.0 || strength <= 0.0 || strength >= 1.0 {
        return 0;
    }
    let conviction = (1.0 - threshold / change) * (volume / (volume + confirmation));
    let support = strength / (strength + (1.0 - conviction));
    (size as f64 * conviction * support * (1.0 - strength)) as u64
}

// 将本次信号理解为期望当日累计风险敞口，已有锁仓按股扣除。
pub(crate) fn remaining(target: u64, locked: u64) -> u64 {
    target.saturating_sub(locked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_edge_and_visible_queue_both_matter() {
        let budget = |strength, change, required| {
            queue_budget(10_000, strength, change, 0.03, 1.2, required)
        };
        let normal = budget(0.2, 0.08, 0.8);
        assert!(normal > 0 && normal < 10_000);
        assert!(budget(0.2, 0.08, 1.1) < normal);
        assert!(budget(0.2, 0.04, 0.8) < normal);
        assert!(budget(0.001, 0.08, 0.8) < normal);
        assert!(budget(0.9, 0.08, 0.8) < normal);
        assert_eq!(budget(0.2, 0.03, 0.8), 0);
        assert_eq!(budget(0.0, 0.08, 0.8), 0);
        assert_eq!(budget(1.0, 0.08, 0.8), 0);
    }
}

#[test]
fn signal_budget_deducts_locked_inventory_without_reusing_pending_cash() {
    assert_eq!(remaining(2_000, 600), 1_400);
    assert_eq!(remaining(2_000, 2_400), 0);
    assert_eq!(remaining(250, 100), 150);
}

#[test]
fn only_new_highs_in_the_window_justify_another_tranche() {
    assert_eq!(tranches([100, 105, 105, 102, 105]), 1);
    assert_eq!(tranches([100, 105, 104, 106, 110]), 3);
    assert_eq!(tranches([100, 98, 101]), 1);
}

// 用当前滚动窗口内的创新高次数估算累计目标。同一窗口可分批补足，窗口滚动后重新估算。
pub(crate) fn tranches(prices: impl IntoIterator<Item = i64>) -> u64 {
    let mut iter = prices.into_iter();
    let mut high = iter.next().expect("动量判断已有至少两根分钟线");
    let mut count = 0;
    for price in iter {
        if price > high {
            count += 1;
            high = price;
        }
    }
    count
}

#[test]
fn repeated_observations_can_fill_but_not_exceed_the_same_primary_target() {
    let size = 2000;
    let parts = tranches([1000, 1040, 1080]);
    let next = |locked| remaining(size * parts, locked).min(size);
    assert_eq!(
        (next(0), next(2000), next(3500), next(4000)),
        (2000, 2000, 500, 0)
    );
    assert_eq!(tranches([1100, 1000, 1040, 1080]), 0);
    assert_eq!(tranches([1000, 1040, 1080, 1080]), 2);
}
