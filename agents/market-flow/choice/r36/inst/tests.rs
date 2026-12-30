fn sample() -> Stop {
    Stop {
        sequence: 3,
        day: 1,
        target: 900,
        filled: 200,
        score: -3500,
        delta: 1000,
        pv: -1200,
        seen: false,
    }
}

#[test]
fn partial_and_unfilled() {
    assert_eq!(
        sample().review(1, Some(-3200), -1300, 1050, 300, 100),
        (Some(sample()), 100)
    );
    let s = Stop {
        filled: 0,
        ..sample()
    };
    assert_eq!(s.review(1, Some(-3200), -1300, 1050, 300, 100).1, 300);
    assert_eq!(sample().review(1, Some(-3200), -1300, 950, 300, 100).1, 0);
}
#[test]
fn confirm_then_allow() {
    let (s, n) = sample().review(1, Some(-3200), -2400, 1200, 300, 100);
    assert_eq!(n, 0);
    let s = s.unwrap();
    assert!(s.seen);
    assert_eq!(s.review(1, Some(-3200), -2400, 1200, 300, 100).1, 300);
    assert_eq!(
        s.review(1, Some(-1300), -2400, 1200, 0, 100).0,
        Some(sample())
    );
}
#[test]
fn invalidated_or_expired() {
    for (day, score) in [(1, 0), (2, -3100), (1, -4500)] {
        assert_eq!(
            sample().review(day, Some(score), -3300, 1050, 300, 100),
            (None, 300)
        );
    }
}
#[test]
#[should_panic]
fn reject_time_travel() {
    sample().review(0, Some(-3000), 0, 1000, 100, 100);
}
