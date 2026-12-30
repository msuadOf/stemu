#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_and_no_material_signal_change() {
        let done = Done {
            sequence: 9,
            day: 3,
            target: 178130,
            score: -6976,
            delta: 1000,
        };
        assert!(done.defer(3, 182430, 14600, -7468));
        assert!(done.defer(3, 178130, 100, -6976));
        assert!(done.defer(3, 178130, 100, -6975));
    }

    #[test]
    fn new_evidence_and_new_day() {
        let done = Done {
            sequence: 9,
            day: 3,
            target: 178130,
            score: -6976,
            delta: 1000,
        };
        assert!(!done.defer(3, 178130, 100, -7976));
        assert!(!done.defer(4, 178130, 100, -6976));
    }

    #[test]
    fn inventory_replenished() {
        let done = Done {
            sequence: 9,
            day: 3,
            target: 178130,
            score: -6976,
            delta: 1000,
        };
        assert!(!done.defer(3, 182430, 4300, -6976));
        assert!(done.defer(3, 182430, 4400, -6976));
    }
}
