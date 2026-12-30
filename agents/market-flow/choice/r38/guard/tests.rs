#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_536622037_gap_print() {
        assert!(enabled());
        assert_eq!(
            protect(false, 1013, 1167, Some(1013), Some(1160), 500),
            1158
        );
        assert_eq!(protect(true, 1160, 1013, Some(1013), Some(1160), 500), 1015);
    }
    #[test]
    fn passive_and_improvements_do_not_change() {
        assert_eq!(
            protect(false, 10002, 12000, Some(10000), Some(10004), 300),
            10002
        );
        assert_eq!(
            protect(true, 10003, 9900, Some(10000), Some(10004), 300),
            10003
        );
    }
    #[test]
    fn personal_budget_is_symmetric_at_the_tick_boundary() {
        for (risk, allowance) in [(300, 11), (600, 13), (1000, 15)] {
            for cost in [1, 3, allowance, allowance + 1, 200] {
                assert_eq!(
                    protect(
                        true,
                        10000 + cost,
                        10000,
                        Some(10000),
                        Some(10000 + cost),
                        risk
                    ),
                    10000 + cost.min(allowance)
                );
                assert_eq!(
                    protect(
                        false,
                        10000 - cost,
                        10000,
                        Some(10000 - cost),
                        Some(10000),
                        risk
                    ),
                    10000 - cost.min(allowance)
                );
            }
        }
    }
    #[test]
    fn one_side_uses_last_and_never_invents_an_opponent() {
        assert_eq!(protect(false, 1000, 1200, Some(1000), None, 300), 1198);
        assert_eq!(protect(true, 1200, 1000, None, Some(1200), 300), 1002);
        assert_eq!(protect(false, 1000, 1200, None, Some(1200), 300), 1000);
        assert_eq!(protect(true, 1200, 1000, Some(1000), None, 300), 1200);
    }
    #[test]
    fn nearest_opportunity_can_replace_stale_observation() {
        assert_eq!(
            protect(false, 1000, 1200, Some(1000), Some(1001), 300),
            1000
        );
        assert_eq!(protect(true, 1200, 1000, Some(1199), Some(1200), 300), 1200);
    }
}
