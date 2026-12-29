//! Simple 每只股票拥有独立的一对 NPC，玩家不参与开局配股。
#[path = "common/flip_helpers.rs"]
mod fixture;
use engine::{
    AccountId, AccountKind, FloatAllocation, GameSession, Money, SessionError, SessionSetup,
    StockCode, StockId, StrategyMode, WithinKindDistribution,
};

fn setup() -> SessionSetup {
    let mut s = fixture::setup_1stock();
    s.config.strategy_mode = StrategyMode::Simple;
    let mut second = s.stocks[0].clone();
    second.code = StockCode("600100".to_owned());
    second.initial_price = Money::from_cents(2000);
    second.float_shares = 10_001;
    s.stocks.push(second);
    s.npcs.retail_count = 2;
    s.npcs.inst_count = 2;
    s.float_allocation =
        FloatAllocation::class_percentages(0.4, 0.6, 0., WithinKindDistribution::Random);
    s
}

#[test]
fn dedicated_owners_are_indexed_by_catalog_and_funded_once() {
    let setup = setup();
    let game = GameSession::new(setup.clone(), 7).unwrap();
    assert_eq!(game.account_roster().len(), 5);
    assert!(game.account(AccountId(0)).unwrap().positions().is_empty());
    for (id, i, qty, price) in [
        (1, 0, 4000, 2000),
        (2, 1, 40000, 1000),
        (3, 0, 6001, 2000),
        (4, 1, 60000, 1000),
    ] {
        let a = game.account(AccountId(id)).unwrap();
        assert_eq!(
            a.kind(),
            if id <= 2 {
                AccountKind::Retail
            } else {
                AccountKind::Inst
            }
        );
        assert_eq!(a.positions().len(), 1);
        assert_eq!(a.sellable_qty(&StockId(i)), qty);
        assert_eq!(a.cash(), Money::from_cents(price).mul_shares(qty).unwrap());
    }
}

#[test]
fn mismatched_roster_one_sided_allocation_and_too_little_float_are_explicit_errors() {
    let mut s = setup();
    s.npcs.retail_count = 1;
    assert!(matches!(s.validate(),Err(SessionError::InvalidSetup(f)) if f.code==1075));
    let mut s = setup();
    s.npcs.inst_count = 3;
    assert!(matches!(s.validate(),Err(SessionError::InvalidSetup(f)) if f.code==1075));
    let mut s = setup();
    s.float_allocation =
        FloatAllocation::class_percentages(0., 1., 0., WithinKindDistribution::Random);
    assert!(matches!(s.validate(),Err(SessionError::InvalidSetup(f)) if f.code==1076));
    let mut s = setup();
    s.stocks[0].float_shares = 1;
    assert!(matches!(s.validate(),Err(SessionError::InvalidSetup(f)) if f.code==1076));
}

#[test]
fn random_tiny_float_stays_two_sided_and_zero_cash_stays_zero() {
    let mut s = setup();
    s.npcs.retail_cash_median = Money::ZERO;
    s.float_allocation = FloatAllocation::random();
    s.stocks[1].float_shares = 2;
    let game = GameSession::new(s, 7).unwrap();
    for id in [1, 3] {
        let a = game.account(AccountId(id)).unwrap();
        assert_eq!(a.cash(), Money::ZERO);
        assert_eq!(a.sellable_qty(&StockId(0)), 1);
    }
}

#[test]
fn fixed_roster_rejects_dynamic_listing_and_foreign_inventory() {
    let mut s = setup();
    let mut game = GameSession::new(s.clone(), 7).unwrap();
    s.stocks[0].code = StockCode("600300".to_owned());
    assert!(
        matches!(game.list_stock(s.stocks.remove(0),&[]), Err(SessionError::InvalidSetup(f)) if f.code==1077)
    );
    let mut slot = game.save().unwrap();
    let accounts = &mut slot.snapshot.accounts;
    let p = accounts[&AccountId(1)].positions[&StockId(0)].clone();
    accounts
        .get_mut(&AccountId(1))
        .unwrap()
        .positions
        .insert(StockId(1), p);
    assert!(
        matches!(GameSession::restore(&slot),Err(SessionError::InvalidSave(f)) if f.code==2189)
    );
}
