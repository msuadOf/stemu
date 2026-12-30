//! 只认同一条输入流的成功提交。账户、在途单和输入确认必须属于同一版本。
#![cfg(feature = "verification-harness")]

use engine::session::{authority_contract::setup, protocol::ProtocolSession};
use engine::{AccountId, Event, Intent, LimitPrice, Money, Side, StockId};

fn order(side: Side) -> Intent {
    Intent::PlaceLimit {
        code: StockId(0),
        side,
        price: LimitPrice::Fixed(Money::from_cents(1000)),
        qty: 100,
    }
}

#[test]
fn a_frozen_account_acknowledges_only_inputs_before_its_cutoff() {
    let mut session = ProtocolSession::new(setup(), 42).unwrap();
    let input = session.shared_ingress();
    let first = input.submit(AccountId(0), order(Side::Buy)).unwrap();
    assert!(!session.processed_inputs().includes(&first));
    let frame = session.step_frame().unwrap();
    let later = input.submit(AccountId(0), order(Side::Sell)).unwrap();
    session.tick_batch(vec![frame]).unwrap();
    let old = session.published_player_runtime().unwrap();
    assert!(old.processed_inputs().includes(&first));
    assert!(!old.processed_inputs().includes(&later));
    assert_eq!(old.working_orders().len(), 1);
    let rejected = session.step_frame().unwrap();
    assert!(rejected.facts.iter().any(|fact| matches!(
        fact.event,
        Event::IntentRejected {
            account: AccountId(0),
            ..
        }
    )));
    session.tick_batch(vec![rejected]).unwrap();
    assert!(session
        .published_player_runtime()
        .unwrap()
        .processed_inputs()
        .includes(&later));
    assert!(!old.processed_inputs().includes(&later));
}

#[test]
fn two_sessions_with_equal_ordinals_cannot_confirm_each_others_inputs() {
    let mut a = ProtocolSession::new(setup(), 1).unwrap();
    let mut b = ProtocolSession::new(setup(), 1).unwrap();
    let first = a
        .shared_ingress()
        .submit(AccountId(0), order(Side::Buy))
        .unwrap();
    let other = b
        .shared_ingress()
        .submit(AccountId(0), order(Side::Buy))
        .unwrap();
    a.step_frame().unwrap();
    b.step_frame().unwrap();
    assert!(a.processed_inputs().includes(&first));
    assert!(b.processed_inputs().includes(&other));
    assert!(!a.processed_inputs().includes(&other));
    assert!(!b.processed_inputs().includes(&first));
}
