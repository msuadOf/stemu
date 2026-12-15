//! 按账户评分候选并转换目标。

mod signals;
mod targets;
mod types;

pub use signals::{
    experience_cost_signal, fundamental_range_signal, fundamental_signal, normalized_score,
    price_volume_signal, technical_signal, trend_signal,
};
pub use targets::{
    eligible_candidates, target_position_weight_bp, target_share_quantity, CandidateTargetProposal,
    QuantityRounding, TargetShareQuantity,
};
pub use types::{
    CandidateAssessment, CandidateError, CandidateSignals, ExcludedSignal, SignalComponent,
    SignalContribution, SignalScore, SignalUnavailableReason,
};

use crate::strategy::AnalysisWeights;

use self::signals::div_round_half_even;

pub fn blend_candidate(
    weights: &AnalysisWeights,
    signals: &CandidateSignals,
) -> CandidateAssessment {
    let components = weighted_components(weights, signals);
    blend_components(components)
}

fn weighted_components<'a>(
    weights: &AnalysisWeights,
    signals: &'a CandidateSignals,
) -> [(SignalComponent, u32, &'a SignalContribution); 5] {
    [
        (
            SignalComponent::Fundamental,
            weights.fundamental_bp(),
            &signals.fundamental,
        ),
        (SignalComponent::Trend, weights.trend_bp(), &signals.trend),
        (
            SignalComponent::PriceVolume,
            weights.price_volume_bp(),
            &signals.price_volume,
        ),
        (
            SignalComponent::Technical,
            weights.technical_bp(),
            &signals.technical,
        ),
        (
            SignalComponent::ExperienceCost,
            weights.experience_cost_bp(),
            &signals.experience,
        ),
    ]
}

impl CandidateSignals {
    /// 与综合分同向且加权贡献最大的可用分项。只用于解释，不参与决策。
    pub(crate) fn leading_signal(
        &self,
        weights: &AnalysisWeights,
        score: SignalScore,
    ) -> Option<SignalComponent> {
        weighted_components(weights, self)
            .into_iter()
            .filter_map(|(component, weight, input)| {
                let contribution = i64::from(weight) * i64::from(input.score?.value());
                (contribution * i64::from(score.value()) > 0)
                    .then_some((component, contribution.abs()))
            })
            .max_by_key(|(_, magnitude)| *magnitude)
            .map(|(component, _)| component)
    }
}

fn blend_components(
    components: [(SignalComponent, u32, &SignalContribution); 5],
) -> CandidateAssessment {
    let mut numerator = 0_i128;
    let mut used_weight_bp = 0_u32;
    let mut excluded = Vec::new();
    for (component, weight, contribution) in components {
        match (weight, contribution.score) {
            (0, _) => excluded.push(ExcludedSignal {
                component,
                reason: SignalUnavailableReason::ZeroWeight,
            }),
            (weight, Some(score)) => {
                numerator += i128::from(weight) * i128::from(score.value());
                used_weight_bp += weight;
            }
            (_, None) => excluded.push(ExcludedSignal {
                component,
                reason: contribution
                    .unavailable_atoms
                    .first()
                    .cloned()
                    .unwrap_or(SignalUnavailableReason::MissingObservation),
            }),
        }
    }
    if used_weight_bp == 0 {
        CandidateAssessment::InsufficientInformation { excluded }
    } else {
        let value = i32::try_from(div_round_half_even(numerator, i128::from(used_weight_bp)))
            // SAFE-EXPECT: a weighted mean of bounded scores remains in -10_000..=10_000.
            .expect("weighted bounded scores remain in i32 range");
        CandidateAssessment::Scored {
            score: SignalScore::bounded(value),
            used_weight_bp,
            excluded,
        }
    }
}

#[test]
fn explanation_uses_weighted_contribution_aligned_with_final_score() {
    let signal = |value| SignalContribution::available(SignalScore::new(value).unwrap());
    let signals = CandidateSignals {
        fundamental: signal(-9000),
        trend: signal(6000),
        price_volume: signal(8000),
        technical: signal(10000),
        experience: signal(0),
    };
    let weights = AnalysisWeights::new(4000, 3500, 2500, 0, 0).unwrap();
    let CandidateAssessment::Scored { score, .. } = blend_candidate(&weights, &signals) else {
        panic!("所有分项均可用");
    };
    assert!(score.value() > 0);
    assert_eq!(
        signals.leading_signal(&weights, score),
        Some(SignalComponent::Trend)
    );
}
