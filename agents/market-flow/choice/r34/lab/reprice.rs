#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_ask_replaces_outdated_last_only_for_crossing_wait() {
        assert_eq!(retry(36903, Some(33242), 6, 29527), Some(33235));
        assert_eq!(retry(1000, Some(1000), 0, 900), Some(999));
        assert_eq!(retry(999, Some(1000), 1, 900), None);
        assert_eq!(retry(1000, None, 0, 900), None);
    }

    #[test]
    fn never_force_a_bid_or_ignore_the_personal_discount() {
        assert_eq!(retry(1000, Some(900), 0, 900), None);
        assert_eq!(retry(1000, Some(903), 3, 900), None);
        assert_eq!(retry(1000, Some(903), 2, 900), Some(900));
    }
}

// 当前实验夹具一档一分。最优被动买价下再保留这次本人抽到的等待距离。
// 若连这个折让都做不到，本人继续等待，不把价格抬至下界。
pub(crate) fn retry(price: i64, ask: Option<i64>, offset: i64, floor: i64) -> Option<i64> {
    assert!(offset >= 0 && floor > 0);
    let ask = ask?;
    if price < ask {
        return None;
    }
    let next = ask.checked_sub(1)?.checked_sub(offset)?;
    (next >= floor).then_some(next)
}
