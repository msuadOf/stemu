#[path = "publications/session_fixture.rs"]
mod fixture;

use engine::session::protocol::*;
use engine::session::CivilPhase;
use engine::{CivilDate, DayStatus};

fn settled(date: &str) -> (ProtocolSession, TickBatch, CivilUpdate) {
    let mut session =
        ProtocolSession::new(fixture::civil_setup(CivilDate::from_iso(date).unwrap()), 41).unwrap();
    let mut frames = Vec::new();
    if session.game().civil_clock().phase() == CivilPhase::IntradayTrading {
        for _ in 0..fixture::TICKS_PER_DAY {
            frames.push(session.step_frame().unwrap());
        }
    }
    let batch = TickBatch {
        frames,
        runtime_snapshot: None,
        runtime_delta: None,
    };
    let civil = session.end_civil_day_update().unwrap();
    (session, batch, civil)
}

#[test]
fn real_calendar_transitions_produce_exact_ordered_kinds() {
    for (date, kinds) in [
        ("2030-01-05", vec![CivilUpdateKind::CivilAdvance]),
        ("2030-01-06", vec![CivilUpdateKind::BeforeOpen]),
        ("2030-01-04", vec![CivilUpdateKind::AfterClose]),
        (
            "2030-01-02",
            vec![CivilUpdateKind::AfterClose, CivilUpdateKind::BeforeOpen],
        ),
    ] {
        let (_, _, update) = settled(date);
        assert_eq!(update.kinds, kinds);
        update.validate().unwrap();
    }
}

#[test]
fn restored_closed_day_continues_civil_fact_identity_at_same_tick() {
    // 两个连续闭市日没有市场 tick、Desk 抢占或 NPC 输入，固定相同自然日事实。
    let (mut live, _, saturday) = settled("2030-01-05");
    let slot = live
        .save_candidate(&SaveCandidateKey {
            seq: saturday.seq_to,
            settled_date: saturday.boundary.settled_date,
        })
        .unwrap();
    let mut restored = ProtocolSession::restore(&slot).unwrap();
    let next = live.end_civil_day_update().unwrap();
    let repeated = restored.end_civil_day_update().unwrap();
    assert_eq!(
        (repeated.tick, repeated.seq_from, repeated.seq_to),
        (next.tick, next.seq_from, next.seq_to)
    );
    assert_eq!(repeated.boundary, next.boundary);
    assert_eq!(
        repeated.events().collect::<Vec<_>>(),
        next.events().collect::<Vec<_>>()
    );
    assert_eq!(
        repeated.facts, next.facts,
        "相同已提交 Civil 事实在恢复后不得更换同 tick 的稳定身份"
    );
}

#[test]
fn malformed_boundary_matrix_rejects_without_relying_on_replay_guard() {
    let (_, _, original) = settled("2030-01-02");
    let (_, _, closed) = settled("2030-01-05");
    for variant in 0..10 {
        let mut bad = original.clone();
        match variant {
            0 => {
                bad.kinds.remove(0);
            }
            1 => {
                bad.boundary.settled_date = CivilDate::from_iso("2030-01-01").unwrap();
            }
            2 => {
                bad.boundary.next_date = CivilDate::from_iso("2030-01-04").unwrap();
            }
            3 => {
                bad.boundary.settled_phase = CivilPhase::ClosedDay;
            }
            4 => {
                bad.boundary.next_status = closed.boundary.next_status.clone();
            }
            5 => {
                bad.kinds.push(CivilUpdateKind::BeforeOpen);
            }
            6 => {
                bad.kinds.reverse();
            }
            7 => {
                bad.refresh.intraday.clear();
            }
            8 => {
                bad.refresh.intraday.remove(0);
            }
            9 => {
                bad.civil_date = "2030-01-04".into();
            }
            _ => unreachable!(),
        }
        assert!(bad.validate().is_err(), "variant {variant}");
    }
    for kind in [CivilUpdateKind::AfterClose, CivilUpdateKind::BeforeOpen] {
        let mut bad = closed.clone();
        bad.kinds = vec![kind];
        assert!(bad.validate().is_err());
    }
    let mut bad_phase = closed.clone();
    bad_phase.boundary.settled_phase = CivilPhase::IntradayTrading;
    assert!(bad_phase.validate().is_err());
    assert!(matches!(original.boundary.next_status, DayStatus::Trading));
}

#[test]
fn civil_replay_is_ordered_atomic_and_detects_coherent_payload_changes() {
    // 用真实双股票生产入口保证帧内至少两个独立事实，反转不可能是单事实空操作。
    let mut setup = fixture::civil_setup(CivilDate::from_iso("2030-01-02").unwrap());
    let mut second = setup.stocks[0].clone();
    second.code = engine::StockCode("600102".into());
    assert_ne!(second.code, setup.stocks[0].code);
    setup.stocks.push(second);
    let mut session = ProtocolSession::new(setup, 41).unwrap();
    let mut frames = Vec::new();
    for _ in 0..fixture::TICKS_PER_DAY {
        frames.push(session.step_frame().unwrap());
    }
    let batch = TickBatch {
        frames,
        runtime_snapshot: None,
        runtime_delta: None,
    };
    let civil = session.end_civil_day_update().unwrap();
    assert!(civil
        .refresh
        .intraday
        .iter()
        .any(|frame| frame.facts.len() >= 2));
    let mut guard = ReplayGuard::new(0, 0);
    assert_eq!(
        guard
            .ingest(&EngineUpdate::TickBatch(Box::new(batch)))
            .unwrap(),
        ReplayDecision::Applied
    );
    let barrier = EngineUpdate::CivilUpdate(Box::new(civil.clone()));
    assert_eq!(guard.ingest(&barrier).unwrap(), ReplayDecision::Applied);
    let next = session.step_frame().unwrap();
    let following = EngineUpdate::TickBatch(
        TickBatch {
            frames: vec![next.clone()],
            runtime_snapshot: None,
            runtime_delta: None,
        }
        .into(),
    );
    assert_eq!(guard.ingest(&following).unwrap(), ReplayDecision::Applied);
    let mut reversed = civil.clone();
    reversed.facts.reverse();
    for frame in &mut reversed.refresh.intraday {
        frame.facts.reverse();
    }
    assert!(
        civil
            .refresh
            .intraday
            .iter()
            .zip(&reversed.refresh.intraday)
            .any(|(before, after)| before
                .facts
                .iter()
                .map(|fact| &fact.key)
                .ne(after.facts.iter().map(|fact| &fact.key))),
        "至少一帧的事实顺序必须真的改变，不能反转两次或在单事实/空帧上空转"
    );
    assert_eq!(
        guard
            .ingest(&EngineUpdate::CivilUpdate(Box::new(reversed)))
            .unwrap(),
        ReplayDecision::ExactRetry
    );
    let mut changed = civil.clone();
    changed.refresh.securities[0].total_shares += 100;
    changed.validate().unwrap();
    assert_eq!(
        guard.ingest(&EngineUpdate::CivilUpdate(Box::new(changed))),
        Err(ProtocolError::ReplayMismatch)
    );
    assert_eq!(
        ReplayGuard::new(0, 0).ingest(&barrier),
        Err(ProtocolError::ReplayMismatch)
    );
    assert_eq!(
        ReplayGuard::new(civil.tick, civil.seq_from).ingest(&following),
        Err(ProtocolError::ReplayMismatch)
    );
    assert_eq!(
        ReplayGuard::new(next.tick, next.seq_to).ingest(&following),
        Err(ProtocolError::ReplayMismatch)
    );
}

#[test]
fn host_orders_ignore_legacy_cage_but_respect_daily_limits() {
    use engine::{AccountId, Event, Intent, LimitPrice, Money, RejectionReason, Side};

    let mut setup = fixture::civil_setup(CivilDate::from_iso("2030-01-02").unwrap());
    setup.config.price_cage_enabled = true;
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.stocks[0].float_shares = 0;
    let fresh = ProtocolSession::new(setup.clone(), 41).unwrap();
    let mut previous = ProtocolSession::new(setup, 42).unwrap();
    for _ in 0..fixture::TICKS_PER_DAY {
        previous.step_frame().unwrap();
    }
    previous.end_civil_day_update().unwrap();
    let mut legacy = previous.save().unwrap();
    legacy.setup.config.price_cage_enabled = true;
    let restored = ProtocolSession::restore(&legacy).unwrap();

    for mut session in [fresh, restored] {
        let code = session.game().stock_id("600101").unwrap();
        for cents in [1100, 1101] {
            session
                .enqueue_player_intent(
                    AccountId(0),
                    Intent::PlaceLimit {
                        code,
                        side: Side::Buy,
                        price: LimitPrice::Fixed(Money::from_cents(cents)),
                        qty: 100,
                    },
                )
                .unwrap();
            let frame = session.step_frame().unwrap();
            if cents == 1100 {
                assert!(frame.events().any(|event| matches!(event, Event::OrderAccepted { price, .. } if price.cents() == 1100)), "{:?}", frame.facts);
            } else {
                assert!(frame.events().any(|event| matches!(
                    event,
                    Event::IntentRejected {
                        reason: RejectionReason::LimitExceeded,
                        ..
                    }
                )));
            }
        }
    }
}
