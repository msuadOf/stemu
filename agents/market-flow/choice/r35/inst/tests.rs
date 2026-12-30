#[cfg(test)]
mod tests {
    use super::*;

    const FINISHED: Done = Done {
        sequence: 2,
        day: 10,
        target: 196240,
        score: -9133,
        delta: 1000,
    };

    #[test]
    fn same_day_keeps_prior_behavior() {
        assert!(FINISHED.defer(10, 203840, 26700, -8232));
    }

    #[test]
    fn later_sessions_do_not_reset_an_unchanged_target() {
        let on = std::env::var("R35_INST").unwrap() == "1";
        assert_eq!(FINISHED.defer(11, 207440, 30100, -9121), on);
        assert_eq!(FINISHED.defer(23, 207440, 30100, -9121), on);
    }

    #[test]
    fn refilled_inventory_can_be_sold_again() {
        assert!(!FINISHED.defer(11, 207440, 11200, -9121));
        assert_eq!(
            FINISHED.defer(11, 207440, 11300, -9121),
            std::env::var("R35_INST").unwrap() == "1"
        );
    }

    #[test]
    fn material_news_can_override_the_original_target() {
        let sale = Done {
            score: -5000,
            ..FINISHED
        };
        assert!(!sale.defer(11, 196240, 100, -6000));
        assert_eq!(
            sale.defer(11, 196240, 100, -5999),
            std::env::var("R35_INST").unwrap() == "1"
        );
    }
}
