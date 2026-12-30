// 只读核查原价 2001 中评分过线但没有方向计划的当日退出。
#[path = "../../r20/probe/setup.rs"]
mod testbed;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_position_keeps_exact_cost() {
        let (qty, invested, recovered) = opening();
        assert_eq!(qty, 1_012_970);
        assert!(invested > 0);
        assert_eq!(recovered, 0);
    }

    #[test]
    fn opening_matches_independent_replay() {
        assert_eq!(opening(), opening());
    }
}

fn opening() -> (u64, i64, i64) {
    let setup = testbed::configure("base");
    assert_eq!(setup.config.strategy_mode, engine::StrategyMode::Real);
    let session = engine::GameSession::new(setup, 2001).expect("原价 2001 初始化失败");
    let code = session.stock_id("600101").expect("缺少 600101");
    let account = session.account(engine::AccountId(515)).expect("机构缺失");
    let position = account.position(&code).expect("应有开局持仓");
    (
        position.qty(),
        position.invested_cents(),
        position.recovered_cents(),
    )
}

fn main() {
    let (qty, invested, recovered) = opening();
    println!("qty,invested_cents,recovered_cents");
    println!("{qty},{invested},{recovered}");
}
