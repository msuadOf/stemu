use engine::{CompactZhQuantity, GameConfig, Money};

#[test]
fn web_amount_and_buy_reservation_contract() {
    let samples: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/web-quantities.json")).expect("跨端样本");
    let config = GameConfig::new(
        0.00025,
        Money::from_cents(500),
        0.0005,
        0.1,
        0.05,
        true,
        100,
        Money::from_cents(0),
    )
    .expect("费用配置");
    for row in samples["amounts"].as_array().expect("金额样本") {
        let amount = Money::from_cents(row[0].as_str().unwrap().parse().unwrap());
        assert_eq!(amount.format_compact_zh("元"), row[1]);
    }
    for row in samples["reservations"].as_array().expect("预占样本") {
        let amount = Money::from_cents(row[0].as_str().unwrap().parse().unwrap());
        let total = amount.cents()
            + config.commission(amount).unwrap().cents()
            + config.transfer_fee(amount).unwrap().cents();
        assert_eq!(total.to_string(), row[1]);
    }
}
