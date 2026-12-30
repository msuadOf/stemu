#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_pressure_no_change() {
        assert!(limited());
        assert_eq!(discount(0., 1, 321), 0.);
        assert_eq!(discount(0.3, 1, 1), 0.3);
        assert_eq!(discount(0.3, 5, 3), 0.3);
    }
    #[test]
    fn distance_and_willingness() {
        assert!(discount(0.3, 2, 7) > discount(0.3, 1, 7));
        assert!(discount(0.3, 1, 7) > discount(0.3, 1, 8));
    }
    #[test]
    fn d2_230_does_not_dump_600_shares_due_to_waiting_alone() {
        let draw = 0.392046848415043;
        let threshold = 0.32544071856287426;
        let urge = 0.28788776983180875;
        assert!(draw > threshold && draw * (1. - urge) < threshold);
        assert!(draw * (1. - discount(urge, 1, 3208 - 2867)) > threshold);
        // 本来就愿意主动减仓时，原有偏好不被这一调整拦截。
        assert!(0.2 * (1. - discount(urge, 1, 3208 - 2867)) < threshold);
    }
    #[test]
    #[should_panic]
    fn invalid_book() {
        discount(0.1, 1, 0);
    }
}
