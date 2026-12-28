use super::*;
use crate::TradingPhase::{CallAuction, ClosingAuction, Continuous, PreOpen};
use RetailQuoteReview::{Cancel, Keep, Submit};

#[test]
fn retail_quote_review_uses_desired_price_without_spending_locked_resources() {
    use crate::behavior::{DecisionReason, PositionAction, PositionDecision};
    use crate::strategy::{MarketView, RetailQuoteContext, StockView, StrategyData};
    let code = crate::StockId(0);
    let stock = StockView {
        best_bid: Some(Money::from_cents(999)),
        best_ask: Some(Money::from_cents(1_001)),
        last_price: Money::from_cents(1_000),
        min_sell_price: Money::from_cents(900),
        max_buy_price: Money::from_cents(1_100),
        daily_lower_limit: Money::from_cents(900),
        daily_upper_limit: Money::from_cents(1_100),
        recent_prices: vec![],
        recent_market_minute_prices: vec![],
        relative_volume: 1.0,
        order_book_imbalance: 0.0,
        limit_seal_ratio: 0.0,
    };
    let market = MarketView {
        stocks: [(code, stock)].into(),
        tick: 15,
        market_minute: 15,
    };
    let decide = |account: &GroupAccount, desired: i64, executable: i64| {
        let position = PositionDecision {
            code: Some(code),
            action: if desired > 0 {
                PositionAction::TryBuy
            } else {
                PositionAction::Exit
            },
            reason: DecisionReason::Momentum,
            target_position_fraction: if desired > 0 { 0.5 } else { 0.0 },
            desired_delta_shares: desired,
            executable_delta_shares: executable,
        };
        submit_or_review_retail_quote(
            account,
            Continuous,
            &StrategyData::retail(1.0, 100, 0.4),
            &position,
            &market,
            &crate::runtime::decision::build_self_view(account),
            &GameConfig::proposed_defaults(),
            None,
            Some(RetailQuoteContext {
                pre_trade_reference: None,
                continuous: true,
                dispersion_seed: 48,
                bid_depth_shares: 500,
            }),
        )
    };
    let mut account = GroupAccount::new(0, 2);
    account.foreign_active[0] = 1;
    account.pending_sell_qty[0] = 100;
    let (orders, cancel) = decide(&account, -100, 0);
    assert!(orders.is_empty());
    assert_eq!(cancel, Some(0), "原卖单锁住全部筹码时仍能表达主动改价意愿");
    account.pending_sell_qty[0] = 0;
    account.buy_purse_held_cents = 120_000;
    let (orders, cancel) = decide(&account, 100, 0);
    assert!(orders.is_empty());
    assert_eq!(cancel, Some(0), "原买单占用现金时仍可撤单");
    account.foreign_active[0] = 0;
    account.foreign_active[1] = 1;
    let (orders, cancel) = decide(&account, 100, 100);
    assert!(orders.is_empty(), "不能拿另一股票挂买占用的款项提交新单");
    assert_eq!(cancel, None);
}

#[test]
fn pending_direction_change_cancels_only_this_stock_and_waits_for_resource_return() {
    let mut account = GroupAccount::new(19_000, 2);
    account.foreign_active[1] = 2;
    account.buy_purse_held_cents = 105_000;
    let before = account.clone();
    let code = Some(crate::StockId(1));
    assert_eq!(
        review_retail_quote(&account, Continuous, code, -100, false),
        Cancel(1)
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, code, 100, false),
        Keep
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, code, 0, false),
        Keep
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, Some(crate::StockId(0)), -100, false),
        Submit
    );
    assert_eq!(account, before, "撤单意图不退回买单资金，也不修改在途计数");
    account.foreign_active[1] = 0;
    account.cash += account.buy_purse_held_cents;
    account.buy_purse_held_cents = 0;
    assert_eq!(
        review_retail_quote(&account, Continuous, code, -100, false),
        Submit
    );
}

#[test]
fn resting_sell_reversal_and_noncontinuous_windows_do_not_duplicate_quotes() {
    let mut account = GroupAccount::new(500_000, 1);
    account.foreign_active[0] = 1;
    account.pending_sell_qty[0] = 100;
    let code = Some(crate::StockId(0));
    assert_eq!(
        review_retail_quote(&account, Continuous, code, 100, false),
        Cancel(0)
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, code, -100, false),
        Keep
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, code, -100, true),
        Cancel(0)
    );
    assert_eq!(
        review_retail_quote(&account, Continuous, None, 0, false),
        Keep
    );
    for phase in [CallAuction, PreOpen, ClosingAuction] {
        assert_eq!(review_retail_quote(&account, phase, code, 100, false), Keep);
    }
}
