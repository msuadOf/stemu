//! 对照同一初始市场的自然交易与一次真实 ETF 买入需求。仅供离线研究。
#[path = "../../market-emergence/setup.rs"]
mod setup;

#[test]
fn creation_requires_actual_constituent_purchases() {
    let control = observe(false);
    let demand = observe(true);
    assert_eq!(control.initial, demand.initial);
    assert_eq!(control.player, 0);
    assert!(demand.player > 0);
    assert!(demand.issued > control.issued);
    assert!(demand.assets > control.assets);
    assert!(demand.assets > demand.initial);
    println!("自然交易 {control:?}\n提交买单 {demand:?}");
}
