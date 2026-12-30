mod personal;
use personal::atom_weights;

#[test]
fn profile_orders_conflicting_evidence() {
    for (trend, technical, expected) in [
        (4500, 2000, std::cmp::Ordering::Greater),
        (1000, 1500, std::cmp::Ordering::Less),
        (1000, 1000, std::cmp::Ordering::Equal),
    ] {
        let (sma, rsi) = atom_weights(trend, technical);
        assert_eq!(sma.cmp(&rsi), expected);
    }
}

#[test]
fn individuals_with_the_same_style_can_disagree() {
    assert_eq!(atom_weights(700, 1300), (700, 1300));
    assert_eq!(atom_weights(1300, 700), (1300, 700));
}

#[test]
fn zero_preference_and_missing_observations_are_distinct() {
    assert_eq!(atom_weights(0, 700), (0, 700));
    assert_eq!(atom_weights(0, 0), (7, 3));
}

use engine::{behavior, strategy, Money};
mod signals;
mod types;
use signals::{technical_signal, weighted_technical_signal};
use strategy::{RelativeStrengthIndex, SimpleMovingAverage, TechnicalError};

fn average(window: usize, cents: i64) -> Result<SimpleMovingAverage, TechnicalError> {
    Ok(SimpleMovingAverage {
        window,
        average: Money::from_cents(cents),
    })
}

fn rsi(value: u16) -> Result<RelativeStrengthIndex, TechnicalError> {
    Ok(RelativeStrengthIndex {
        window: 14,
        valid_samples: 14,
        value,
        all_flat: false,
    })
}

#[test]
fn r36_bearish_signals_preserve_their_direction() {
    let (short, long, rsi) = (average(20, 30831), average(60, 31284), rsi(59));
    let baseline = technical_signal(&short, &long, &rsi).unwrap();
    assert_eq!(baseline.score().unwrap().value(), -3380);
    for (pair, expected) in [((7, 3), -3380), ((1, 1), -3700), ((2, 3), -3860)] {
        let out = weighted_technical_signal(&short, &long, &rsi, pair).unwrap();
        assert_eq!(out.score().unwrap().value(), expected);
    }
}

#[test]
fn competing_signals_support_opposite_scores() {
    for (pair, expected) in [((3, 1), 5000), ((1, 3), -5000), ((1, 1), 0)] {
        let out = weighted_technical_signal(&average(20, 1050), &average(60, 1000), &rsi(70), pair)
            .unwrap();
        assert_eq!(out.score().unwrap().value(), expected);
    }
}

#[test]
fn insufficient_history_does_not_manufacture_an_observation() {
    let short = average(20, 1000);
    let long = Err(TechnicalError::InsufficientHistory {
        available: 20,
        required: 60,
    });
    let out = weighted_technical_signal(&short, &long, &rsi(70), (9, 1)).unwrap();
    assert_eq!(out.score().unwrap().value(), -10000);
    assert_eq!(
        out.unavailable_atoms(),
        &[types::SignalUnavailableReason::MissingSma60]
    );
    let missing = Err(TechnicalError::InsufficientHistory {
        available: 1,
        required: 15,
    });
    assert_eq!(
        weighted_technical_signal(&short, &long, &missing, (9, 1))
            .unwrap()
            .score(),
        None
    );
    assert!(weighted_technical_signal(&short, &average(60, 0), &rsi(70), (9, 1)).is_err());
}

#[test]
fn personal_rsi_interpretation_respects_preference_and_direction() {
    let short = average(20, 1000);
    let long = average(60, 1000);
    for (weights, index, expected) in [
        ((3, 2), 70, 4000),
        ((3, 2), 30, -4000),
        ((3, 2), 50, 0),
        ((2, 3), 70, -6000),
        ((2, 3), 30, 6000),
        ((2, 2), 70, -5000),
    ] {
        let lens =
            signals::style_technical_signal(&short, &long, &rsi(index), weights, true).unwrap();
        assert_eq!(lens.score().unwrap().value(), expected);
        let off =
            signals::style_technical_signal(&short, &long, &rsi(index), weights, false).unwrap();
        assert_eq!(
            off,
            weighted_technical_signal(&short, &long, &rsi(index), weights).unwrap()
        );
    }
}

#[test]
fn interpretation_does_not_invert_the_average() {
    let missing = Err(TechnicalError::InsufficientHistory {
        available: 1,
        required: 15,
    });
    let out = signals::style_technical_signal(
        &average(20, 950),
        &average(60, 1000),
        &missing,
        (3, 2),
        true,
    )
    .unwrap();
    assert_eq!(out.score().unwrap().value(), -10000);
    assert_eq!(
        out.unavailable_atoms(),
        &[types::SignalUnavailableReason::MissingRsi14]
    );
}
