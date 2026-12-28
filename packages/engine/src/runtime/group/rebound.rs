#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_bid_can_reward_one_accumulation_but_not_another() {
        assert!(worth_taking(1000, 990, 1001, 1000, 800));
        assert!(!worth_taking(1000, 990, 1001, 1000, 1500));
        assert!(!worth_taking(1000, 999, 1001, 1000, 800));
        assert!(!worth_taking(990, 990, 1001, 1000, 800));
        assert!(!worth_taking(1000, 970, 1001, 990, 800));
    }
}
