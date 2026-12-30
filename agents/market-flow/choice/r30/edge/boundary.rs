// 直接编译被测的 signals.rs 与 types.rs，保留已有 Money、估值与技术指标类型。
pub use engine::{behavior, strategy, Money};
pub mod signals;
pub mod types;

use signals::{fundamental_range_signal, fundamental_signal};
use strategy::{ValuationOutcome, ValuationUnavailable};
use types::{CandidateError, SignalUnavailableReason};

fn result(price: i64, low: i64, high: i64) -> i32 {
    fundamental_range_signal(
        Money::from_cents(price),
        Money::from_cents(low),
        Money::from_cents(high),
    )
    .expect("合法区间必须能评分")
    .score()
    .expect("有效区间必须给出分量")
    .value()
}

#[test]
fn closed_interval_is_neutral() {
    for p in [100, 173, 250] {
        assert_eq!(result(p, 100, 250), 0);
    }
}

#[test]
fn one_cent_above_real_upper_edge() {
    // 原价 2008 的 002156，账户 502 在拍 388 至 389 的真实样本。
    assert_eq!(result(2667, 1147, 2666), -20);
    assert_eq!(result(2666, 1147, 2666), 0);
    assert_eq!(result(251, 100, 250), -200);
}

#[test]
fn below_lower_edge_uses_current_price_as_denominator() {
    assert_eq!(result(99, 100, 250), 505);
    assert_eq!(result(1000, 1090, 1110), 4500);
}

#[test]
fn further_endpoint_cannot_move_the_score() {
    assert_eq!(result(1000, 1010, 1010), result(1000, 1010, 9000));
    assert_eq!(result(1000, 990, 990), result(1000, 1, 990));
}

#[test]
fn relative_bp_still_rounds_to_even_before_normalization() {
    assert_eq!(result(20_000, 20_001, 30_000), 0);
    assert_eq!(result(20_000, 20_003, 30_000), 10);
    assert_eq!(result(20_000, 10_000, 19_999), 0);
    assert_eq!(result(20_000, 10_000, 19_997), -10);
}

#[test]
fn twenty_percent_still_saturates() {
    assert_eq!(result(10_000, 11_999, 15_000), 9_995);
    assert_eq!(result(10_000, 12_000, 15_000), 10_000);
    assert_eq!(result(10_000, 5_000, 8_001), -9_995);
    assert_eq!(result(10_000, 5_000, 8_000), -10_000);
    assert_eq!(result(10_000, 1, 3_000), -10_000);
}

#[test]
fn invalid_input_is_an_error() {
    let m = Money::from_cents;
    assert!(matches!(
        fundamental_range_signal(m(100), m(20), m(19)),
        Err(CandidateError::InvertedValuationRange { .. })
    ));
    assert!(matches!(
        fundamental_range_signal(m(1), m(i64::MAX), m(i64::MAX)),
        Err(CandidateError::ArithmeticOverflow { .. })
    ));
    for (p, low, high) in [(0, 20, 30), (100, 0, 30), (100, 20, -1)] {
        assert!(matches!(
            fundamental_range_signal(m(p), m(low), m(high)),
            Err(CandidateError::NonPositiveMoney { .. })
        ));
    }
}

#[test]
fn unavailable_is_not_a_neutral_score() {
    let v = ValuationOutcome::Unavailable {
        reason: ValuationUnavailable::NonPositiveNetIncome,
    };
    let f = fundamental_signal(Money::from_cents(100), &v).expect("可记录缺失原因");
    assert_eq!(f.score(), None);
    assert_eq!(
        f.unavailable_atoms(),
        &[SignalUnavailableReason::FundamentalUnavailable]
    );
}
