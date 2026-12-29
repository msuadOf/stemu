//! 策略模式只决定 NPC 的决策入口，不允许悄悄删除账户或改写初始分配。
use super::{npc_working_quote_tests::quote_setup, *};
use crate::StrategyMode;

fn simple() -> SessionSetup {
    let mut setup = quote_setup(0);
    setup.npcs.retail_count = 1;
    setup.stocks[0].float_shares = 100_000;
    setup.config.strategy_mode = StrategyMode::Simple;
    setup
}

fn rejects(setup: SessionSetup, code: u16) {
    assert!(matches!(setup.validate(), Err(SessionError::InvalidSetup(f)) if f.code == code));
}

#[test]
fn strategy_mode_rejects_hot_accounts_or_initial_weight() {
    let mut setup = simple();
    setup.validate().unwrap();
    setup.npcs.hot_count = 1;
    rejects(setup.clone(), 1071);
    setup.config.strategy_mode = StrategyMode::Real;
    setup.validate().unwrap();

    let mut setup = simple();
    setup.float_allocation =
        FloatAllocation::class_percentages(0.0, 0.9, 0.1, WithinKindDistribution::Random);
    rejects(setup, 1072);
}

#[test]
fn strategy_mode_rejects_etf_even_without_market_maker() {
    let mut setup = simple();
    setup.stocks[0].code = StockCode("510300".to_owned());
    setup.stocks[0].category = SecurityCategory::BroadMarketEtf;
    rejects(setup, 1073);
}

#[test]
fn strategy_mode_restore_rejects_an_incompatible_roster() {
    let mut setup = quote_setup(0);
    setup.npcs.hot_count = 1;
    let session = GameSession::new(setup, 9).unwrap();
    let mut save = session.save().unwrap();
    save.setup.config.strategy_mode = StrategyMode::Simple;
    rejects(save.setup.clone(), 1071);
    // validate_save_slot 统一将所有非法配置包装为 InvalidSave 2002。
    assert!(
        matches!(GameSession::restore(&save), Err(SessionError::InvalidSave(f)) if f.code == 2002)
    );
}

#[test]
fn strategy_mode_rejects_company_and_market_extensions() {
    let mut setup = simple();
    setup.company_system = Some(crate::company::config::CompanySystemConfig::Simulation);
    rejects(setup, 1074);

    let mut setup = simple();
    setup.etf_market = Some(crate::etf::EtfMarketConfig {
        etf_code: StockCode("510300".to_owned()),
        constituents: Vec::new(),
        hedging_enabled: false,
    });
    rejects(setup, 1073);

    let mut setup = simple();
    setup.stabilization_fund = Some(crate::etf::StabilizationFundConfig::from_preset(
        StockCode("510300".to_owned()),
        crate::etf::StabilizationPreset::Standard,
        Money::ZERO,
        0,
    ));
    rejects(setup, 1073);
}
