//! 机构个人风格只改变对五日收益的解释，公开观察及当日风险信号保持原值。
use crate::plans::{trend_signal, CandidateError, SignalContribution};
use crate::strategy::{InstitutionLossResponse, InstitutionStyle, StrategyProfile};

pub(super) fn personal_trend(
    profile: &StrategyProfile,
    response: InstitutionLossResponse,
    thirty_bp: Option<i32>,
    five_day_bp: Option<i32>,
) -> Result<SignalContribution, CandidateError> {
    // 游戏假设：愿意逆势加仓的日内机构把跨日偏离理解为回归机会，
    // 仍用最近半小时的实际走势判断进场时机。其余机构维持原趋势判断。
    let outlook = if matches!(
        profile,
        StrategyProfile::Institution(InstitutionStyle::ActiveTrader)
    ) && response == InstitutionLossResponse::HoldOrAdd
    {
        five_day_bp.map(i32::saturating_neg)
    } else {
        five_day_bp
    };
    trend_signal(thirty_bp, outlook)
}

#[cfg(test)]
mod tests {
    use super::*;
    use InstitutionLossResponse::{HoldOrAdd, PauseAndReview};
    use InstitutionStyle::{ActiveTrader, Balanced};
    use StrategyProfile::Institution;

    #[test]
    fn active_investors_can_disagree_on_the_same_five_day_move() {
        for observed in [-500, 500] {
            let original = trend_signal(Some(-120), Some(observed)).unwrap();
            let signal = |style, response| {
                personal_trend(&Institution(style), response, Some(-120), Some(observed)).unwrap()
            };
            assert_eq!(signal(ActiveTrader, PauseAndReview), original);
            assert_eq!(signal(Balanced, HoldOrAdd), original);
            assert_eq!(
                signal(ActiveTrader, HoldOrAdd),
                trend_signal(Some(-120), Some(-observed)).unwrap()
            );
        }
    }

    #[test]
    fn short_term_momentum_and_missing_inputs_are_preserved() {
        for thirty in [Some(-120), Some(80), None] {
            assert_eq!(
                personal_trend(&Institution(ActiveTrader), HoldOrAdd, thirty, None).unwrap(),
                trend_signal(thirty, None).unwrap()
            );
        }
    }
}
