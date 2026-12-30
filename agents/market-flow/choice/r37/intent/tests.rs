fn at(tick: u64) -> State {
    State {
        tick,
        day: 1,
        reason: 7,
        price: 1000,
        pnl: Some(-0.08),
        drawdown: Some(-0.06),
        score: Some(-1000),
        stress: false,
    }
}
#[test]
fn horizon() {
    assert!(!retain(at(1), at(1), 0.05));
    assert!(retain(at(1), at(16), 0.05));
    assert!(!retain(at(1), at(17), 0.05));
    assert!(!retain(at(1), State { day: 2, ..at(2) }, 0.05));
    assert!(!retain(at(1), State { reason: 8, ..at(2) }, 0.05));
}
#[test]
fn deterioration() {
    for new in [
        State {
            stress: true,
            ..at(2)
        },
        State {
            price: 990,
            ..at(2)
        },
        State {
            pnl: Some(-0.09),
            ..at(2)
        },
        State {
            drawdown: Some(-0.07),
            ..at(2)
        },
        State {
            score: Some(-2000),
            ..at(2)
        },
    ] {
        assert!(!retain(at(1), new, 0.05));
    }
    assert!(retain(
        at(1),
        State {
            price: 999,
            ..at(2)
        },
        0.05
    ));
}
#[test]
fn personal_margin() {
    let new = State {
        price: 994,
        ..at(2)
    };
    assert!(retain(at(1), new, 0.08));
    assert!(!retain(at(1), new, 0.04));
    assert!(!retain(
        at(1),
        State {
            price: 995,
            ..at(2)
        },
        0.05
    ));
}
#[test]
fn score() {
    assert!(retain(
        at(1),
        State {
            score: Some(-900),
            ..at(2)
        },
        0.05
    ));
    assert!(!retain(
        State {
            score: None,
            ..at(1)
        },
        at(2),
        0.05
    ));
    assert!(retain(
        at(1),
        State {
            score: None,
            ..at(2)
        },
        0.05
    ));
}
#[test]
fn no_submission_memory() {
    assert!(enabled());
    let mut memory = Memory::default();
    memory.pending = Some(at(1));
    assert!(memory.pending.is_some());
    assert!(memory.bought.is_none());
}
