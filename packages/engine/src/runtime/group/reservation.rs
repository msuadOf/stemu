//! 机构用本人可接受的等待价复核远离参考价的同侧盘口。
#[cfg(test)]
mod tests {
    use super::reference;

    #[test]
    fn prices_depend_on_personal_risk_and_keep_the_tighter_quote() {
        let quote = |risk| reference(Some(950), Some(1050), 1000, 1000, risk);
        assert_eq!(quote(300), (Some(997), Some(1003)));
        assert_eq!(quote(1000), (Some(990), Some(1010)));
        assert_eq!(
            reference(Some(999), Some(1001), 1000, 1000, 300),
            (Some(999), Some(1001))
        );
    }

    #[test]
    fn preserve_single_sided_and_stale_opposite_books() {
        for (bid, ask) in [
            (None, None),
            (Some(950), None),
            (None, Some(1050)),
            (Some(970), Some(980)),
            (Some(1020), Some(1030)),
        ] {
            assert_eq!(reference(bid, ask, 1000, 1000, 300), (bid, ask));
        }
    }

    #[test]
    fn require_both_references_and_round_outward() {
        assert_eq!(
            reference(Some(930), Some(1090), 1001, 1030, 300),
            (Some(997), Some(1034))
        );
        assert_eq!(
            reference(Some(1), Some(3), 2, 2, 1),
            (Some(1), Some(3))
        );
    }
}
