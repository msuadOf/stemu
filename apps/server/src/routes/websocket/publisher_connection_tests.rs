use super::*;
use crate::actor::{EngineUpdate, HostFailure};
use engine::session::publication::channel;
use std::num::NonZeroUsize;

fn connection(delivery: DeliveryMode) -> WsPublisherConnection {
    let (_, observer) = channel(NonZeroUsize::MIN);
    WsPublisherConnection {
        observer_protocol_v2: false,
        binary_ticks: false,
        terminal: Default::default(),
        terminal_delivery: Default::default(),
        lifecycle: engine::session::publication::lifecycle::ObserverLifecycle::default(),
        delivery,
        timeline_generation: 7,
        pump: ObserverPump::new(observer, NonZeroUsize::MIN),
        initial_orders: Some(Vec::new()),
        awaiting_resync: false,
        delivered_failure: None,
    }
}

#[test]
fn release_requires_current_generation_lease_capture_and_fence() {
    let mut connection = connection(DeliveryMode::Push);
    let lease = connection.lifecycle.hold(7);
    assert!(connection.lifecycle.fence(lease, 0));
    assert!(connection.lifecycle.release(lease));
    let mut cut = ObserverCutState::default();
    let stale = cut.begin(7);
    let current = cut.begin(7);
    assert!(!connection.release_fenced(&mut cut, current, 7, lease.lease, 0));
    assert!(cut.accept(current, 7, 0, true));
    assert!(!connection.release_fenced(&mut cut, stale, 7, lease.lease, 0));
    assert!(!connection.release_fenced(&mut cut, current, 6, lease.lease, 0));
    assert!(!connection.release_fenced(&mut cut, current, 7, lease.lease + 1, 0));
    assert!(!connection.release_fenced(&mut cut, current, 7, lease.lease, 1));
    assert!(connection.release_fenced(&mut cut, current, 7, lease.lease, 0));
    assert!(!connection.release_fenced(&mut cut, current, 7, lease.lease, 0));
}

#[test]
fn terminal_held_reports_missing_prefix_once_without_queue_credit() {
    let mut connection = connection(DeliveryMode::Push);
    connection
        .terminal
        .set(crate::actor::ObserverTerminal {
            through: 3,
            failure: failure(),
        })
        .unwrap();
    assert!(matches!(
        connection.take_terminal(true),
        Some(FrameAction::Terminal {
            missing: Some((1, 3)),
            ..
        })
    ));
    assert!(connection.take_terminal(true).is_none());
}

fn failure() -> HostFailure {
    HostFailure::step(&engine::session::StepFatal::InvariantViolation {
        location: "server.step".into(),
        description: "receipt chain broke".into(),
    })
}

fn update(tick: u64) -> EngineUpdate {
    use engine::session::protocol::{TickBatch, TickFrame};
    EngineUpdate {
        timeline_generation: 7,
        update: Some(engine::session::protocol::EngineUpdate::TickBatch(
            Box::new(TickBatch {
                frames: vec![std::sync::Arc::new(TickFrame {
                    tick,
                    seq_from: 4,
                    seq_to: 4,
                    facts: Vec::new(),
                    timeseries_payload: Default::default(),
                })],
                runtime_snapshot: None,
                runtime_delta: None,
            }),
        )),
        civil_date: "2030-01-02".into(),
        public_revision: 6,
        failure: None,
    }
}

#[test]
fn same_fact_cursor_can_have_two_distinct_observation_ordinals() {
    let mut connection = connection(DeliveryMode::Push);
    assert!(matches!(
        connection.classify(1, update(6)),
        FrameAction::Frame { ordinal: 1, .. }
    ));
    assert!(matches!(
        connection.classify(2, update(6)),
        FrameAction::Frame { ordinal: 2, .. }
    ));
}

#[test]
fn changed_timeline_gates_later_frames_until_fresh_attach() {
    let mut connection = connection(DeliveryMode::Pull);
    let mut replacement = update(6);
    replacement.timeline_generation = 8;
    assert!(matches!(
        connection.classify(1, replacement),
        FrameAction::Resync("timeline_changed")
    ));
    assert!(connection.awaiting_resync);
    assert!(matches!(
        connection.classify(2, update(6)),
        FrameAction::Ignored
    ));
}

#[test]
fn current_failure_latches_after_delivery_and_old_generation_is_rejected() {
    let mut connection = connection(DeliveryMode::Pull);
    connection.awaiting_resync = true;
    let mut failed = update(6);
    failed.timeline_generation = 6;
    failed.failure = Some(failure());
    assert!(matches!(
        connection.classify(1, failed.clone()),
        FrameAction::Resync("timeline_changed")
    ));
    failed.timeline_generation = 7;
    let FrameAction::Failure(1, delivered) = connection.classify(1, failed.clone()) else {
        panic!("当前代际首个故障必须可交付");
    };
    assert!(connection.delivered_failure.is_none());
    connection.failure_delivered(delivered);
    assert!(matches!(
        connection.classify(2, failed),
        FrameAction::Ignored
    ));
    assert!(connection.awaiting_resync);
}

#[test]
fn prepare_rejection_preserves_current_timeline_unless_a_fatal_was_delivered() {
    for delivery in [DeliveryMode::Push, DeliveryMode::Pull] {
        let mut connection = connection(delivery);
        let rejected = crate::actor::correction_prepare_rejection_fixture();
        connection.failure_delivered(rejected.clone());
        assert!(!connection.awaiting_resync);
        assert!(matches!(
            connection.classify(2, update(7)),
            FrameAction::Frame { ordinal: 2, .. }
        ));
        let fatal = failure();
        connection.failure_delivered(fatal.clone());
        connection.failure_delivered(rejected);
        assert!(connection.awaiting_resync);
        assert_eq!(connection.delivered_failure, Some(fatal));
    }
}
