//! 散户在买一排队时，以五档买方占比估计错失当前卖价的可能性。

pub(super) fn buy_probability(base: f64, chase: f64, imbalance: f64, spread: i64) -> f64 {
    if spread <= 0 {
        return base;
    }
    // 游戏假设：失去卖一后再追价的代价为一分，以追势倾向和五档买方占比折算。
    // 只对尚未决定立即买入的部分比较该代价和跨价差成本。
    let missed_cents = chase * (1. + imbalance) / 2.;
    base + (1. - base) * missed_cents / (spread as f64 + missed_cents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_pressure_and_personal_preference_compete_with_spread() {
        let base = 0.28;
        let ordinary = buy_probability(base, 0.5, 0., 1);
        assert!(ordinary > base);
        assert!(buy_probability(base, 0.5, -0.8, 1) < ordinary);
        assert!(buy_probability(base, 0.5, 0.8, 1) > ordinary);
        assert!(buy_probability(base, 0.5, 0., 2) < ordinary);
        assert!(buy_probability(base, 1., 0., 1) > ordinary);
        assert!(buy_probability(base, 1., 1., 1) < 1.);
    }

    #[test]
    fn no_additional_pressure_without_competition_or_preference() {
        assert_eq!(buy_probability(0.28, 0., 0.75, 1), 0.28);
        assert_eq!(buy_probability(0.28, 0.9, -1., 1), 0.28);
        assert_eq!(buy_probability(0.28, 0.9, 0., 0), 0.28);
        assert_eq!(buy_probability(0.28, 0.9, 0., -1), 0.28);
    }
}
