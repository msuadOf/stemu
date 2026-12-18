//! engine account + strategy 模块集成测试。
use engine::orderbook::Side;
use engine::Money;

#[test]
fn intent_and_marketview_construct() {
    use engine::orderbook::Side;
    use engine::strategy::{Intent, MarketView, PositionView, SelfView, StockView};
    use engine::Money;
    use std::collections::BTreeMap;

    let mut stocks = BTreeMap::new();
    stocks.insert(
        engine::StockId(0),
        StockView {
            best_bid: Some(Money::from_cents(999)),
            best_ask: Some(Money::from_cents(1001)),
            last_price: Money::from_cents(1000),
            max_buy_price: Money::from_cents(1_100),
            daily_upper_limit: Money::from_cents(1_100),
            daily_lower_limit: Money::ZERO,
            min_sell_price: Money::from_cents(900),
            recent_prices: vec![Money::from_cents(1000)],
            recent_market_minute_prices: vec![],
            relative_volume: 1.0,
            order_book_imbalance: 0.0,
            limit_seal_ratio: 0.0,
        },
    );
    let mv = MarketView {
        stocks,
        tick: 0,
        market_minute: 0,
    };
    assert_eq!(mv.stocks.len(), 1);

    let i = Intent::PlaceLimit {
        code: engine::StockId(0),
        side: Side::Buy,
        price: engine::LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    };
    assert!(matches!(
        i,
        Intent::PlaceLimit {
            side: Side::Buy,
            qty: 100,
            ..
        }
    ));

    let sv = SelfView {
        cash: Money::from_cents(1_000_000),
        positions: BTreeMap::new(),
    };
    assert_eq!(sv.cash.cents(), 1_000_000);
    let _pv = PositionView {
        qty: 0,
        sellable_qty: 0,
        cost_price: None,
    };
}

use engine::account::{AccountError, AccountKind};

#[test]
fn account_error_and_kind_basics() {
    let insufficient_cash_error = AccountError::InsufficientCash {
        needed: Money::from_cents(1500),
        have: Money::from_cents(1000),
    };
    assert!(insufficient_cash_error.to_string().contains("cash"));
    let missing_position_error = AccountError::NoPosition(engine::StockId(0));
    // 数值身份后错误文本携带 id 数值（ADR 0041）；边界显示经目录翻译。
    assert!(missing_position_error.to_string().contains("0"));
    assert_ne!(AccountKind::Retail, AccountKind::Player);
}

use engine::account::Position;

#[test]
fn position_cost_price_integer_rounding() {
    // 整除：invested=100000(1000元), recovered=0, qty=100 → cost=1000 分/股 = 10.00 元
    let p = Position::from_restored_parts(100, 0, 100_000, 0);
    assert_eq!(p.cost_price().unwrap().cents(), 1000);

    // 加权：invested=220000, qty=200 → 1100 分 = 11.00
    let npc_decisions = Position::from_restored_parts(200, 0, 220_000, 0);
    assert_eq!(npc_decisions.cost_price().unwrap().cents(), 1100);

    // 非整除 half-to-even：invested=1000, recovered=0, qty=3 → 1000/3=333.33… → 333（<.5 向下）
    let validator = Position::from_restored_parts(3, 0, 1000, 0);
    assert_eq!(validator.cost_price().unwrap().cents(), 333);

    // 恰好半（half-to-even）：invested=5, qty=2 → 2.5 → 偶数取 2
    let stock_execution = Position::from_restored_parts(2, 0, 5, 0);
    assert_eq!(stock_execution.cost_price().unwrap().cents(), 2); // 2.5 → 2 (偶)
                                                                  // invested=7, qty=2 → 3.5 → 偶数取 4
    let receipt_aggregation = Position::from_restored_parts(2, 0, 7, 0);
    assert_eq!(receipt_aggregation.cost_price().unwrap().cents(), 4); // 3.5 → 4 (偶)
}

#[test]
fn position_cost_price_negative() {
    // 净投入/持仓：invested < recovered → 负成本
    // invested=100000, recovered=200000, qty=100 → (100000-200000)/100 = -1000 分
    let p = Position::from_restored_parts(100, 0, 100_000, 200_000);
    assert_eq!(p.cost_price().unwrap().cents(), -1000);
}

#[test]
fn position_cost_price_none_when_zero_qty() {
    let p = Position::from_restored_parts(0, 0, 0, 0);
    assert!(p.cost_price().is_none());
    assert_eq!(p.sellable(), 0);
}

#[test]
fn position_sellable_minus_t1_locked() {
    let p = Position::from_restored_parts(100, 30, 0, 0);
    assert_eq!(p.sellable(), 70);
}

use engine::account::Account;
use engine::orderbook::AccountId;

#[test]
fn account_new_player_has_no_strategy() {
    let a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    assert_eq!(a.cash().cents(), 10_000_000);
    assert!(a.positions().is_empty());
    assert!(!a.has_strategy()); // 玩家 None
    assert_eq!(a.cost_price(&engine::StockId(0)), None); // 无持仓
    assert_eq!(a.sellable_qty(&engine::StockId(0)), 0);
}

use engine::config::GameConfig;

/// T+0 默认配置（lot/费率用 ref 提议值），供 apply_buy/apply_sell 测试统一构造。
fn cfg_t0() -> GameConfig {
    GameConfig::proposed_defaults()
}

#[test]
fn apply_buy_debits_cash_and_adds_position() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    // 买 10.00 × 100 = 1000 元 = 100000 分；佣金 max(100000*0.00025=25, 500)=500 分
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap();
    assert_eq!(a.cash().cents(), 10_000_000 - 100_000 - 500 - 1);
    let pos = a.positions().get(&code).unwrap();
    assert_eq!(pos.qty(), 100);
    assert_eq!(pos.invested_cents(), 100_000);
    assert_eq!(pos.recovered_cents(), 0);
    assert_eq!(pos.t1_locked(), 0); // T+0
    assert_eq!(pos.cost_price().unwrap().cents(), 1000); // 10.00
    assert_eq!(a.sellable_qty(&code), 100); // T+0 可卖
}

#[test]
fn apply_buy_batch_charges_minimum_commission_once_across_fills() {
    let mut account = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(200_502),
    );
    let code = engine::StockId(0);

    account
        .apply_trade_batch(
            &cfg_t0(),
            Side::Buy,
            code,
            &[
                (Money::from_cents(1_000), 100),
                (Money::from_cents(1_000), 100),
            ],
            false,
        )
        .unwrap();

    assert_eq!(account.cash(), Money::ZERO);
    assert_eq!(account.positions()[&code].qty(), 200);
    assert_eq!(account.positions()[&code].invested_cents(), 200_000);
}

#[test]
fn apply_buy_weighted_cost_price() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap(); // 10.00×100
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1200), 100, false)
        .unwrap(); // 12.00×100
    let pos = a.positions().get(&code).unwrap();
    assert_eq!(pos.qty(), 200);
    assert_eq!(pos.invested_cents(), 220_000); // 100000+120000
    assert_eq!(pos.cost_price().unwrap().cents(), 1100); // 11.00 加权
}

#[test]
fn apply_buy_insufficient_cash_rejected_and_unchanged() {
    let mut a = Account::new(AccountId(1), AccountKind::Player, Money::from_cents(1000)); // 只有 10 元
    let code = engine::StockId(0);
    // 买 10.00×100 需 1000 元，现金仅 10 元 → 拒绝
    let err = a
        .apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap_err();
    assert!(matches!(err, AccountError::InsufficientCash { .. }));
    assert_eq!(a.cash().cents(), 1000); // 不变
    assert!(a.positions().is_empty()); // 无半成交
}

#[test]
fn public_trade_boundary_rejects_zero_quantity_and_non_positive_price() {
    let mut account = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    assert!(matches!(
        account.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 0, true),
        Err(AccountError::InvalidTrade { .. })
    ));
    assert!(matches!(
        account.apply_sell(&cfg_t0(), code, Money::ZERO, 1),
        Err(AccountError::InvalidTrade { .. })
    ));
    assert!(account.positions().is_empty());
}

#[test]
fn buy_position_overflow_is_rejected_without_debiting_cash() {
    let mut account = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(i64::MAX),
    );
    let code = engine::StockId(0);
    account.grant_position(code, u32::MAX, Money::ZERO).unwrap();
    let cash_before = account.cash();
    let error = account
        .apply_buy(&cfg_t0(), code, Money::from_cents(1), 1, false)
        .unwrap_err();
    assert!(matches!(error, AccountError::MoneyErr(_)));
    assert_eq!(account.cash(), cash_before);
    assert_eq!(account.positions().values().next().unwrap().qty(), u32::MAX);
}

#[test]
fn apply_buy_t1_locks_sellable() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, true)
        .unwrap(); // t1_enabled
    assert_eq!(a.positions().get(&code).unwrap().t1_locked(), 100);
    assert_eq!(a.sellable_qty(&code), 0); // T+1 当日不可卖
}

#[test]
fn apply_sell_credits_net_and_clears_position() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap(); // 持 100 股
    let cash_before = a.cash().cents();
    // 卖 10.00×100：佣金 500；印花税 50；过户费 1；净额 99449。
    a.apply_sell(&cfg_t0(), code, Money::from_cents(1000), 100)
        .unwrap();
    assert_eq!(a.cash().cents(), cash_before + 99_449);
    assert!(!a.positions().contains_key(&code)); // 清仓删除
}

#[test]
fn apply_sell_rejects_when_fees_would_make_cash_negative_and_is_atomic() {
    let mut account = Account::new(AccountId(1), AccountKind::Player, Money::ZERO);
    let code = engine::StockId(0);
    account
        .grant_position(code, 50, Money::from_cents(1))
        .unwrap();
    let position_before = account.positions()[&code].clone();

    let error = account
        .apply_sell(&cfg_t0(), code, Money::from_cents(1), 50)
        .unwrap_err();

    assert!(matches!(
        error,
        AccountError::InsufficientCashForFees { .. }
    ));
    assert_eq!(account.cash(), Money::ZERO);
    let position_after = &account.positions()[&engine::StockId(0)];
    assert_eq!(position_after.qty(), position_before.qty());
    assert_eq!(position_after.t1_locked(), position_before.t1_locked());
    assert_eq!(
        position_after.invested_cents(),
        position_before.invested_cents()
    );
    assert_eq!(
        position_after.recovered_cents(),
        position_before.recovered_cents()
    );
}

#[test]
fn apply_sell_rejects_oversell() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap(); // 可卖 100
    let err = a
        .apply_sell(&cfg_t0(), code, Money::from_cents(1000), 200)
        .unwrap_err();
    assert!(matches!(
        err,
        AccountError::InsufficientShares {
            needed: 200,
            have: 100,
            ..
        }
    ));
    assert_eq!(a.positions().get(&code).unwrap().qty(), 100); // 不变
}

#[test]
fn apply_trade_batch_rejects_oversell_without_mutation() {
    let mut account = Account::new(AccountId(1), AccountKind::Player, Money::from_cents(10_000));
    let code = engine::StockId(0);
    account
        .grant_position(code, 100, Money::from_cents(1_000))
        .unwrap();
    let cash_before = account.cash();

    let error = account
        .apply_trade_batch(
            &cfg_t0(),
            Side::Sell,
            code,
            &[
                (Money::from_cents(1_000), 60),
                (Money::from_cents(1_000), 60),
            ],
            false,
        )
        .unwrap_err();

    assert!(matches!(error, AccountError::InsufficientShares { .. }));
    assert_eq!(account.cash(), cash_before);
    assert_eq!(account.positions()[&code].qty(), 100);
}

#[test]
fn apply_sell_no_position_rejects() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    let err = a
        .apply_sell(&cfg_t0(), code, Money::from_cents(1000), 1)
        .unwrap_err();
    assert!(matches!(
        err,
        AccountError::InsufficientShares { have: 0, .. }
    ));
}

#[test]
fn apply_sell_partial_updates_recovered() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap();
    a.apply_sell(&cfg_t0(), code, Money::from_cents(1200), 50)
        .unwrap(); // 12.00 卖 50
    let pos = a.positions().get(&code).unwrap();
    assert_eq!(pos.qty(), 50);
    assert_eq!(pos.recovered_cents(), 60_000); // 12.00×50=600 元=60000 分
}

#[test]
fn apply_trade_dispatches_buy_and_sell() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_trade(
        &cfg_t0(),
        Side::Buy,
        code,
        Money::from_cents(1000),
        100,
        false,
    )
    .unwrap();
    assert_eq!(a.positions().get(&code).unwrap().qty(), 100);
    a.apply_trade(
        &cfg_t0(),
        Side::Sell,
        code,
        Money::from_cents(1000),
        100,
        false,
    )
    .unwrap();
    assert!(!a.positions().contains_key(&code));
}

#[test]
fn market_value_and_unrealized_pnl() {
    let mut a = Account::new(
        AccountId(1),
        AccountKind::Player,
        Money::from_cents(10_000_000),
    );
    let code = engine::StockId(0);
    a.apply_buy(&cfg_t0(), code, Money::from_cents(1000), 100, false)
        .unwrap(); // 成本 10.00
                   // 现价 11.00：市值=11.00×100=110000 分；未实现盈亏=(1100-1000)×100=10000 分
    assert_eq!(
        a.market_value(&code, Money::from_cents(1100))
            .unwrap()
            .unwrap()
            .cents(),
        110_000
    );
    assert_eq!(
        a.unrealized_pnl(&code, Money::from_cents(1100))
            .unwrap()
            .unwrap()
            .cents(),
        10_000
    );
}

#[test]
fn grant_position_sets_cost_basis() {
    use engine::Money;
    let mut a = engine::Account::new(
        engine::AccountId(1),
        engine::AccountKind::Retail,
        Money::from_cents(1_000_000),
    );
    a.grant_position(engine::StockId(0), 1000, Money::from_cents(1000))
        .unwrap();
    let p = a.positions().get(&engine::StockId(0)).unwrap();
    assert_eq!(p.qty(), 1000);
    assert_eq!(p.invested_cents(), 1_000_000); // 1000 × 1000
    assert_eq!(p.recovered_cents(), 0);
    assert_eq!(p.t1_locked(), 0);
    assert_eq!(p.cost_price().unwrap().cents(), 1000);
}

#[test]
fn derived_values_and_grants_report_overflow() {
    let mut account = Account::new(AccountId(1), AccountKind::Player, Money::ZERO);
    let code = engine::StockId(0);
    assert!(account
        .grant_position(code, 2, Money::from_cents(i64::MAX))
        .is_err());

    account
        .grant_position(code, 2, Money::from_cents(1))
        .unwrap();
    assert!(account
        .market_value(&code, Money::from_cents(i64::MAX))
        .is_err());
    assert!(account
        .unrealized_pnl(&code, Money::from_cents(i64::MAX))
        .is_err());
}

#[test]
fn reexport_from_crate_root() {
    use engine::strategy::StrategyProfile;
    use engine::{Account, AccountError, AccountKind, Position};
    use engine::{Intent, MarketView, Strategy, StrategyFamily, ZiNoiseStrategy};

    let mut npc = Account::new(AccountId(2), AccountKind::Retail, Money::ZERO);
    let strategy = ZiNoiseStrategy::new(1.0, 100, 0.5).unwrap();
    assert_eq!(strategy.strategy_family(), StrategyFamily::RetailBehavior);
    assert!(matches!(strategy.profile(), StrategyProfile::Retail(_)));
    npc.set_strategy(Box::new(strategy));
    assert!(npc.has_strategy());
    assert!(npc.strategy().unwrap().production_state().is_ok());

    let _ = Account::new(AccountId(1), AccountKind::Player, Money::ZERO);
    let _: Position = Position::from_restored_parts(0, 0, 0, 0);
    let _: AccountError = AccountError::NoPosition(engine::StockId(7));
    let _: Intent = Intent::PlaceMarket {
        code: engine::StockId(7),
        side: engine::Side::Buy,
        qty: 1,
    };
    let mv: MarketView = MarketView {
        stocks: std::collections::BTreeMap::new(),
        tick: 0,
        market_minute: 0,
    };
    assert!(mv.stocks.is_empty());
}
