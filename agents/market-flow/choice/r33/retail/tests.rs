#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_direction_veto_beats_queue() {
        for delta in [100, -100] {
            assert_eq!(
                review(
                    "veto",
                    delta,
                    0,
                    delta > 0,
                    100,
                    1000,
                    Some((1000, 500)),
                    70
                ),
                "revoke"
            );
            assert_eq!(
                review(
                    "veto",
                    delta,
                    0,
                    delta < 0,
                    100,
                    1000,
                    Some((1000, 500)),
                    70
                ),
                "other"
            );
        }
    }
    #[test]
    fn waiting_is_not_a_veto() {
        assert_eq!(
            review("wait", 100, 0, true, 100, 1000, Some((1000, 500)), 7),
            "queue"
        );
        assert_eq!(
            review("wait", 100, 0, true, 100, 999, Some((1000, 500)), 7),
            "release"
        );
        assert_eq!(
            review("wait", -100, 0, false, 100, 1001, Some((1000, 500)), 7),
            "release"
        );
        assert_eq!(
            review("wait", 100, 0, true, 100, 1000, Some((1000, 500)), 0),
            "release"
        );
    }
    #[test]
    fn remaining_size_not_original() {
        assert_eq!(
            review("trim", 400, 200, true, 199, 998, Some((1000, 500)), 1),
            "fit"
        );
        assert_eq!(
            review("trim", -400, -200, false, 201, 1000, Some((1000, 500)), 3),
            "excess"
        );
        assert_eq!(
            review("wait", 100, 0, true, 200, 1000, Some((1000, 500)), 3),
            "excess"
        );
    }
    #[test]
    fn trim_within_target_preserves_old_price() {
        assert_eq!(
            review("trim", 400, 200, true, 100, 1001, Some((1001, 500)), 2),
            "fit"
        );
        assert_eq!(
            review("trim", -400, -200, false, 100, 1000, Some((1000, 500)), 2),
            "fit"
        );
    }
}
