#[cfg(test)]
mod tests {
    use super::*;

    fn sample(tick: u64) -> Opinion {
        Opinion {
            tick,
            bid: Some(100),
            ask: Some(101),
            trades: 321,
            held: 1000,
            cost: 96,
            score: Some(-200),
            buy: true,
        }
    }
    #[test]
    fn only_explicit_strong_contradiction() {
        assert!(recheck("veto"));
        for verdict in ["wait", "trim", "confirm", "idle"] {
            assert!(!recheck(verdict));
        }
    }
    #[test]
    fn within_one_unbroken_interval() {
        assert!(retain(sample(120), sample(135)));
        assert!(!retain(sample(119), sample(135)));
        assert!(!retain(sample(135), sample(136)));
        assert!(!retain(sample(252), sample(271)));
    }
    #[test]
    fn update_with_market_and_private_facts() {
        let prior = sample(70);
        assert!(prior.buy);
        let now = sample(71);
        assert!(retain(prior, Opinion { buy: false, ..now }));
        for new in [
            Opinion { held: 1200, ..now },
            Opinion { cost: 97, ..now },
            Opinion { trades: 322, ..now },
            Opinion {
                score: Some(-201),
                ..now
            },
            Opinion { bid: None, ..now },
            Opinion {
                ask: Some(102),
                ..now
            },
        ] {
            assert!(!retain(prior, new));
        }
    }
    #[test]
    fn missing_is_not_stability() {
        let prior = Opinion {
            score: None,
            ..sample(70)
        };
        assert!(!retain(prior, Opinion { tick: 72, ..prior }));
    }
}
