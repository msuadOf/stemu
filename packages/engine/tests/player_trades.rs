//! 同一会话内核对本席账户、委托与真实交割。展示窗口不改变权威存档。
#[path = "publications/session_fixture.rs"]
mod fixture;
#[path = "player_trades/history.rs"]
mod history;
#[path = "player_trades/visibility.rs"]
mod visibility;

use engine::session::baseline::CapturedBaseline;
use engine::session::protocol::{PlayerTradeTimes, ProtocolSession};
use engine::session::OpaqueSubjectId;
use engine::{
    AccountId, CivilDate, GameSession, Intent, LimitPrice, Money, Side, StockCode, StockId,
};

fn setup() -> engine::SessionSetup {
    let mut config = fixture::civil_setup(CivilDate::from_iso("2030-01-02").unwrap());
    config.ticks_per_day = 4;
    config.history_len = 1;
    config.npcs.retail_count = 0;
    config.npcs.inst_count = 0;
    config.npcs.hot_count = 0;
    config.stocks[0].total_shares = 100_000;
    config.stocks[0].float_shares = 0;
    config
}

fn order(side: Side) -> Intent {
    Intent::PlaceLimit {
        code: StockId(1),
        side,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    }
}

fn two_member_day_end() -> engine::SaveSlot {
    let mut game = GameSession::new(setup(), 42).unwrap();
    let other = game
        .join_market(OpaqueSubjectId::new("seller".into()).unwrap(), false)
        .unwrap()
        .account_id;
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605901".into());
    game.list_stock(issued, &[(other, 100)]).unwrap();
    game.enqueue_player_intent(other, order(Side::Sell))
        .unwrap();
    game.enqueue_player_intent(AccountId(0), order(Side::Buy))
        .unwrap();
    for _ in 0..4 {
        game.step().unwrap();
    }
    game.end_civil_day().unwrap();
    let save = game.save().unwrap();
    assert_eq!(save.personal_trade_confirmations[&other].len(), 1);
    assert_eq!(save.snapshot.accounts.len(), 2);
    save
}

fn player_baseline(session: &ProtocolSession) -> CapturedBaseline {
    CapturedBaseline::for_player(session, None).unwrap()
}

fn assert_local(snapshot: &engine::Snapshot) {
    assert_eq!(
        snapshot.accounts.keys().copied().collect::<Vec<_>>(),
        [AccountId(0)],
        "本地席位的可见账户集不可随读取入口改变"
    );
}

#[test]
fn all_native_baselines_keep_the_same_seat_after_restore_and_listing() {
    let slot = two_member_day_end();
    let opened = ProtocolSession::restore(&slot).unwrap();
    assert_local(&player_baseline(&opened).snapshot);
    let mut restored = ProtocolSession::restore_owned(slot).unwrap();
    assert_local(&player_baseline(&restored).snapshot);
    let mut issued = setup().stocks.remove(0);
    issued.code = StockCode("605902".into());
    restored.list_stock(issued, &[]).unwrap();
    assert_local(&player_baseline(&restored).snapshot);
    let saved = restored.save().unwrap();
    assert_eq!(saved.snapshot.accounts.len(), 2);
    assert_eq!(saved.personal_trade_confirmations.len(), 2);
}

#[test]
fn restored_rows_are_always_scoped_to_the_local_seat() {
    let market = ProtocolSession::restore_owned(two_member_day_end()).unwrap();
    let recent = PlayerTradeTimes::default().capture(&market);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].confirmation.side, Side::Buy);
    assert_eq!(recent[0].timing, None);
}

#[test]
fn save_borrows_only_the_local_seats_confirmations() {
    let mut slot = two_member_day_end();
    let rows = slot.player_trade_confirmations();
    assert!(std::ptr::eq(
        rows,
        slot.personal_trade_confirmations[&AccountId(0)].as_slice()
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].side, Side::Buy);
    slot.personal_trade_confirmations.remove(&AccountId(0));
    assert_eq!(slot.personal_trade_confirmations.len(), 1);
    assert!(slot.player_trade_confirmations().is_empty());
}

#[test]
fn trading_day_uses_both_clock_fields_or_the_legacy_tick_layout() {
    let mut slot = two_member_day_end();
    assert_eq!(slot.trading_day().unwrap(), 1);
    for (start, day) in [(Some(4), None), (None, Some(1)), (None, None)] {
        slot.day_start_tick = start;
        slot.day_index = day;
        assert_eq!(slot.trading_day().unwrap(), 1);
        assert_eq!(GameSession::restore(&slot).unwrap().day(), 1);
    }
    // 孤立的错误日序不用于推算，完整恢复仍由原信息时钟守卫拒绝。
    slot.day_index = Some(99);
    assert_eq!(slot.trading_day().unwrap(), 1);
    assert!(
        matches!(GameSession::restore(&slot), Err(engine::SessionError::InvalidSave(f)) if f.code == 2791 && f.context == [7, 4, 4, 4, 4, 1, 99])
    );
    slot.day_index = None;
    slot.snapshot.tick = 11;
    assert_eq!(slot.trading_day().unwrap(), 2);
    slot.day_start_tick = Some(10);
    slot.day_index = Some(3);
    assert_eq!(slot.trading_day().unwrap(), 3);
}

#[test]
fn trading_day_checks_legacy_arithmetic_without_reordering_restore_guards() {
    use engine::SessionError;
    let mut slot = two_member_day_end();
    slot.day_index = None;
    slot.day_start_tick = None;
    slot.snapshot.tick = (u64::from(u32::MAX) + 1) * slot.setup.ticks_per_day;
    assert!(slot.trading_day().is_err());
    assert!(
        matches!(GameSession::restore(&slot), Err(SessionError::InvalidSave(f)) if f.code == 2000)
    );
    slot.setup.ticks_per_day = 0;
    assert!(slot.trading_day().is_err());
    assert!(
        matches!(GameSession::restore(&slot), Err(SessionError::InvalidSave(f)) if f.code == 2002)
    );
}
