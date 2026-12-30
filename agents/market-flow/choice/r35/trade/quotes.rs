// 用真实报价闭包，精简夹具只提供它读取的字段。
struct View {
    best_bid: Option<i64>,
    best_ask: Option<i64>,
    max_buy_price: i64,
    daily_upper_limit: i64,
}

fn quotes(
    reference: i64,
    waiting_bid: Option<i64>,
    waiting_ask: Option<i64>,
    offset: i64,
    buy_floor: i64,
    sell_floor: i64,
    view: View,
) -> (Option<i64>, Option<i64>) {
    let observation_price = reference;
    // 在此嵌入实际闭包
    (passive_bid(offset), passive_ask(offset))
}

fn book(bid: Option<i64>, ask: Option<i64>) -> View {
    View {
        best_bid: bid,
        best_ask: ask,
        max_buy_price: 55_000,
        daily_upper_limit: 58_000,
    }
}

#[test]
fn offset_uses_each_waiting_price_without_crossing() {
    let bid = Some(20_000);
    let ask = Some(30_000);
    let enabled = std::env::var("R35_T").unwrap() == "1";
    let expected = if enabled {
        (Some(19_994), Some(30_009))
    } else {
        (Some(19_997), Some(30_003))
    };
    assert_eq!(quotes(23_000, bid, ask, 3, 1, 1, book(bid, ask)), expected);
    assert_eq!(
        quotes(23_000, bid, ask, 0, 1, 1, book(bid, ask)),
        (bid, ask)
    );
}

#[test]
fn opposing_spread_and_daily_limits_stay_in_cents() {
    assert_eq!(
        quotes(
            30_000,
            None,
            Some(20_000),
            0,
            1,
            1,
            book(None, Some(20_000))
        ),
        (Some(19_999), Some(20_000))
    );
    assert_eq!(
        quotes(1, None, Some(1), 0, 1, 1, book(None, Some(1))),
        (None, Some(1))
    );
    assert_eq!(
        quotes(
            58_000,
            Some(58_000),
            None,
            0,
            1,
            1,
            book(Some(58_000), None)
        ),
        (Some(55_000), None)
    );
    assert_eq!(
        quotes(1, Some(1), Some(2), 1, 1, 4, book(Some(1), Some(2))),
        (None, Some(4))
    );
}

#[test]
fn profit_floor_and_concession_are_separate() {
    let enabled = std::env::var("R35_T").unwrap() == "1";
    assert_eq!(
        rebound::worth_taking(30_000, 29_000, 30_000, 29_997, 800),
        enabled
    );
    assert!(!rebound::worth_taking(30_000, 29_000, 30_000, 29_996, 800));
    assert!(!rebound::worth_taking(30_000, 29_995, 30_000, 29_999, 800));
}
