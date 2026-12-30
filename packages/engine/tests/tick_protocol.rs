use engine::session::protocol::{EventFact, TickBatch, TickFrame, TickTimeseriesPayload};
use engine::{AccountId, Event, StockId};
use std::sync::Arc;

fn frame(tick: u64, before: u64, count: u64) -> TickFrame {
    // 独立测试 fixture 的 producer：事件只在此构造一次并携带 typed 身份。
    let cursor = engine::session::protocol::SessionFactCursor::default();
    let events = (before + 1..=before + count)
        .map(|seq| Event::IntentRejected {
            seq,
            account: AccountId(0),
            code: StockId(0),
            reason: engine::RejectionReason::UnknownStock,
        })
        .collect();
    TickFrame {
        facts: cursor.assign_session_facts(events).unwrap(),
        tick,
        seq_from: before,
        seq_to: before + count,
        timeseries_payload: TickTimeseriesPayload::default(),
    }
}

#[test]
fn replay_rejects_mutated_payload_but_accepts_reversed_facts() {
    use engine::session::protocol::{EngineUpdate, ReplayDecision, ReplayGuard};
    let original = frame(1, 0, 3);
    let mut guard = ReplayGuard::new(0, 0);
    let update = |frame| {
        EngineUpdate::TickBatch(
            TickBatch {
                frames: vec![Arc::new(frame)],
                runtime_snapshot: None,
                runtime_delta: None,
            }
            .into(),
        )
    };
    assert_eq!(
        guard.ingest(&update(original.clone())).unwrap(),
        ReplayDecision::Applied
    );
    let mut reversed = original.clone();
    reversed.facts.reverse();
    assert_eq!(
        guard.ingest(&update(reversed)).unwrap(),
        ReplayDecision::ExactRetry
    );
    // 篡改载荷的账户实体而不改 key：typed 数值身份映射必须拒绝，不依赖 JSON 签名。
    let mut mutated = original.clone();
    mutated.facts[0].event = Event::OrderCanceled {
        seq: mutated.facts[0].event.seq(),
        account: AccountId(1),
        code: StockId(0),
        id: engine::OrderId(0),
        remaining_qty: 1,
    };
    assert!(mutated.validate().is_err());
    assert!(guard.ingest(&update(mutated)).is_err());
    let mut duplicate = original;
    duplicate.facts[1].key = duplicate.facts[0].key.clone();
    assert!(duplicate.validate().is_err());
}

#[test]
fn empty_frame_carries_unchanged_exclusive_cursor() {
    let empty = frame(4, 12, 0);
    assert!(empty.validate().is_ok());
    assert_eq!((empty.seq_from, empty.seq_to), (12, 12));
}

#[test]
fn event_permutation_preserves_frame_validation_and_timeseries() {
    let mut reordered = frame(1, 0, 3);
    let timeseries = serde_json::to_value(&reordered.timeseries_payload).unwrap();
    reordered.facts.reverse();
    assert!(reordered.validate().is_ok());
    assert_eq!(
        serde_json::to_value(&reordered.timeseries_payload).unwrap(),
        timeseries
    );
}

#[test]
fn missing_duplicate_and_outside_sequence_are_rejected() {
    let original = frame(1, 0, 3);
    let mut missing = original.clone();
    missing.facts.pop();
    assert!(missing.validate().is_err());
    let mut duplicate = original.clone();
    duplicate.facts[1] = EventFact {
        key: duplicate.facts[0].key.clone(),
        event: duplicate.facts[0].event.clone(),
    };
    assert!(duplicate.validate().is_err());
    let mut outside = original;
    outside.seq_from = 1;
    outside.seq_to = 4;
    assert!(outside.validate().is_err());
}

#[test]
fn batches_preserve_all_frames_including_empty_ticks() {
    let frames = vec![frame(1, 0, 2), frame(2, 2, 0), frame(3, 2, 1)];
    let batch = TickBatch {
        frames: frames.into_iter().map(Arc::new).collect(),
        runtime_snapshot: None,
        runtime_delta: None,
    };
    assert!(batch.validate().is_ok());
    assert_eq!(batch.frames.len(), 3);
    assert_eq!(batch.frames[1].tick, 2);
}

#[test]
fn batches_reject_tick_reorder_duplicate_gap_and_sequence_gap() {
    for frames in [
        vec![frame(2, 0, 1), frame(1, 1, 1)],
        vec![frame(1, 0, 1), frame(1, 1, 1)],
        vec![frame(1, 0, 1), frame(3, 1, 1)],
        vec![frame(1, 0, 1), frame(2, 2, 1)],
        vec![],
    ] {
        let frames = frames.into_iter().map(Arc::new).collect();
        assert!(TickBatch {
            frames,
            runtime_snapshot: None,
            runtime_delta: None,
        }
        .validate()
        .is_err());
    }
}

#[test]
fn final_snapshot_must_match_both_frame_cursors() {
    let mirror_origin = engine::RuntimeMirrorOrigin {
        authority_epoch: 1,
        install_sequence: 1,
        source_tick: 1,
        source_generation: 0,
        day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
        non_tick_revision: 0,
        mirror_phase: engine::TradingPhase::Continuous,
    };
    assert!(mirror_origin.validate().is_ok());
    let snapshot = engine::Snapshot {
        seq: 1,
        tick: 1,
        day: 0,
        phase: engine::TradingPhase::Continuous,
        mirror_origin,
        markets: Default::default(),
        accounts: Default::default(),
        daily_candles: Default::default(),
        active_daily_candles: Default::default(),
        etf_market: None,
        stabilization_fund: None,
        day_timing: None,
    };
    let mut batch = TickBatch {
        frames: vec![Arc::new(frame(1, 0, 1))],
        runtime_snapshot: Some(snapshot.clone()),
        runtime_delta: None,
    };
    assert!(batch.validate().is_ok());
    batch.runtime_snapshot = Some(engine::Snapshot {
        tick: 2,
        ..snapshot.clone()
    });
    assert!(batch.validate().is_err());
    batch.runtime_snapshot = Some(engine::Snapshot { seq: 2, ..snapshot });
    assert!(batch.validate().is_err());
}

#[test]
fn wire_rejects_integers_beyond_javascript_safe_range() {
    let mut oversized = frame(1, 0, 0);
    oversized.tick = 9_007_199_254_740_992;
    assert!(serde_json::to_value(&oversized).is_err());
    let valid = serde_json::to_value(frame(1, 0, 0)).unwrap();
    let mut malicious = valid;
    malicious["seq_to"] = serde_json::json!(9_007_199_254_740_992_u64);
    assert!(serde_json::from_value::<TickFrame>(malicious).is_err());
}
