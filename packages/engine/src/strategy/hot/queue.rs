//! 动量游资用超额动量和成交活跃度权衡排队风险。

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
