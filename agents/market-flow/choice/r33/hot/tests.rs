#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window() {
        assert_eq!(stop(19, 20, 1139, None), None);
        assert_eq!(stop(20, 20, 1139, None), Some("expired"));
        assert_eq!(stop(27, 20, 1139, None), Some("expired"));
    }

    #[test]
    fn competition() {
        assert_eq!(stop(1, 20, 1139, Some(1140)), None);
        assert_eq!(stop(2, 20, 1139, Some(1140)), Some("outbid"));
        assert_eq!(stop(2, 20, 1139, Some(1139)), None);
        assert_eq!(stop(3, 20, 1139, Some(1138)), None);
    }

    #[test]
    fn avoid_repeated_rescue() {
        assert!(blocked(true, true, true, false));
        assert!(blocked(true, true, false, false));
        assert!(!blocked(false, true, false, false));
        assert!(!blocked(true, false, false, false));
        assert!(!blocked(true, true, false, true));
    }
}
