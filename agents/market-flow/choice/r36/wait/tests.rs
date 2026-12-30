#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_and_feedback() {
        let early = pressure(1, 0.6, 3, 2, None);
        let late = pressure(60, 0.6, 3, 2, None);
        assert!(late > early && early > 0.0 && late < 1.0);
        assert!(late > pressure(60, 0.6, 3, 2, Some(2)));
        assert!(late > pressure(60, 0.6, 3, 22, None));
        assert!(late < pressure(60, 0.6, 30, 2, None));
        assert!(late > pressure(60, 0.1, 3, 2, None));
    }
    #[test]
    fn one_observation() {
        let m = Memory {
            day: 1,
            minute: 100,
            buy: true,
            urge: 0.8,
        };
        assert!(m.recall(1, 101, true) > m.recall(1, 180, true));
        assert_eq!(m.recall(1, 101, false), 0.);
        assert_eq!(m.recall(2, 101, true), 0.);
    }
    #[test]
    fn age_zero() {
        assert_eq!(pressure(0, 0.3, 10, 2, None), 0.);
    }
    #[test]
    #[should_panic]
    fn crossed() {
        pressure(3, 0.5, 0, 0, None);
    }
}

#[cfg(test)]
mod split {
    use super::*;
    #[test]
    fn isolate_cancel_and_requote() {
        assert_eq!(arms("0"), (false, false));
        assert_eq!(arms("1"), (true, true));
        assert_eq!(arms("2"), (true, false));
        assert_eq!(arms("3"), (false, true));
        assert_eq!(arms("4"), (true, true));
        assert_eq!(enabled(), (true, true));
    }
    #[test]
    #[should_panic]
    fn reject_bad_arm() {
        arms("invalid");
    }
}
