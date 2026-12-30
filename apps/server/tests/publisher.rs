use engine::session::protocol::{EngineUpdate as ProtocolUpdate, EventFact, TickBatch, TickFrame};
use engine::{Event, Money, TradingPhase};
use server::{ClientFrameBuffer, EngineUpdate, MAX_BUFFERED_EVENTS_PER_CLIENT};
use std::sync::Arc;

fn update(tick: u64, seq: u64) -> EngineUpdate {
    let events = vec![Event::AuctionTick {
        seq,
        tick,
        phase: TradingPhase::ClosingAuction,
        code: engine::StockId(0),
        indicative_price: Some(Money::from_cents(1001)),
        matched_volume: 100,
        imbalance: 0,
    }];
    EngineUpdate {
        update: Some(ProtocolUpdate::TickBatch(
            TickBatch {
                frames: vec![Arc::new(TickFrame {
                    tick,
                    facts: events
                        .into_iter()
                        .map(|event| EventFact {
                            key: engine::session::pipeline::EventStableKey::for_event(&event, 0),
                            event,
                        })
                        .collect(),
                    timeseries_payload: Default::default(),
                    seq_from: seq - 1,
                    seq_to: seq,
                })],
                runtime_snapshot: None,
                runtime_delta: None,
            }
            .into(),
        )),
        civil_date: "2030-01-02".into(),
        public_revision: 4,
        timeline_generation: 7,
        failure: None,
    }
}

#[test]
fn publisher_preserves_every_frame_fact_and_metadata_without_compaction() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    let first = update(1, 1);
    let second = update(2, 2);
    buffer.push(first.clone()).unwrap();
    buffer.push(second.clone()).unwrap();

    let published = [buffer.take().unwrap(), buffer.take().unwrap()];

    assert_eq!(
        serde_json::to_value(&published).unwrap(),
        serde_json::to_value([first, second]).unwrap()
    );
    assert!(buffer.take().is_none());
}

#[test]
fn publisher_rejects_malformed_protocol_without_partial_insertion() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    let mut malformed = update(1, 1);
    let Some(ProtocolUpdate::TickBatch(batch)) = &mut malformed.update else {
        panic!()
    };
    Arc::make_mut(&mut batch.frames[0]).facts.clear();

    assert!(buffer.push(malformed).is_err());

    assert!(buffer.take().is_none());
}

#[test]
fn publisher_rejects_cursor_gaps_even_after_take() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    buffer.push(update(1, 1)).unwrap();
    buffer.take().unwrap();

    assert!(buffer.push(update(3, 3)).is_err());

    assert!(buffer.take().is_none());
}

#[test]
fn publisher_rejects_generation_changes_without_resync() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    buffer.push(update(1, 1)).unwrap();
    let mut changed = update(2, 2);
    changed.timeline_generation += 1;

    assert!(buffer.push(changed).is_err());
}

#[test]
fn exact_and_mutated_stale_retries_require_resync() {
    for mutated in [false, true] {
        let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
        let original = update(1, 1);
        buffer.push(original.clone()).unwrap();
        buffer.take().unwrap();
        let mut retry = original;
        if mutated {
            retry.public_revision += 1;
        }

        let result = buffer.push(retry);

        assert!(matches!(
            result,
            Err(server::FrameBufferError::CursorMismatch)
        ));
        assert!(buffer.take().is_none());
    }
}

#[test]
fn snapshot_and_public_metadata_stay_with_their_own_wire_batch() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    let mut first = update(1, 1);
    let Some(ProtocolUpdate::TickBatch(batch)) = &mut first.update else {
        panic!()
    };
    batch.runtime_snapshot = Some(engine::Snapshot {
        seq: 1,
        tick: 1,
        day: 0,
        phase: TradingPhase::ClosingAuction,
        mirror_origin: engine::RuntimeMirrorOrigin {
            authority_epoch: 1,
            install_sequence: 1,
            source_tick: 1,
            source_generation: 0,
            day_end_stage: engine::RuntimeMirrorDayEndStage::Tick,
            non_tick_revision: 0,
            mirror_phase: TradingPhase::ClosingAuction,
        },
        markets: Default::default(),
        accounts: Default::default(),
        daily_candles: Default::default(),
        active_daily_candles: Default::default(),
        etf_market: None,
        stabilization_fund: None,
        day_timing: None,
    });
    let mut second = update(2, 2);
    second.public_revision = 5;
    second.civil_date = "2030-01-03".into();
    buffer.push(first).unwrap();
    buffer.push(second).unwrap();

    let first = serde_json::to_value(buffer.take().unwrap()).unwrap();
    let second = serde_json::to_value(buffer.take().unwrap()).unwrap();

    assert_eq!(first["update"]["TickBatch"]["runtime_snapshot"]["tick"], 1);
    assert!(second["update"]["TickBatch"]["runtime_snapshot"].is_null());
    assert_eq!(first["civil_date"], "2030-01-02");
    assert_eq!(second["civil_date"], "2030-01-03");
    assert_eq!(first["public_revision"], 4);
    assert_eq!(second["public_revision"], 5);
    assert_eq!(first["timeline_generation"], 7);
    assert!(first.get("events").is_none());
}

#[test]
fn publisher_preserves_an_oversized_update_when_backlog_is_flushed() {
    let mut buffer = ClientFrameBuffer::new(120, 0).unwrap();
    let mut oversized = update(1, 1);
    let Some(ProtocolUpdate::TickBatch(batch)) = &mut oversized.update else {
        panic!()
    };
    batch.frames = (1..=MAX_BUFFERED_EVENTS_PER_CLIENT + 1)
        .map(|tick| TickFrame {
            tick: u64::try_from(tick).unwrap(),
            facts: vec![],
            timeseries_payload: Default::default(),
            seq_from: 0,
            seq_to: 0,
        })
        .map(Arc::new)
        .collect();

    let next_tick = u64::try_from(MAX_BUFFERED_EVENTS_PER_CLIENT + 2).unwrap();
    let next = EngineUpdate {
        update: Some(ProtocolUpdate::TickBatch(
            TickBatch {
                frames: vec![Arc::new(TickFrame {
                    tick: next_tick,
                    facts: vec![],
                    timeseries_payload: Default::default(),
                    seq_from: 0,
                    seq_to: 0,
                })],
                runtime_snapshot: None,
                runtime_delta: None,
            }
            .into(),
        )),
        civil_date: "2030-01-02".into(),
        public_revision: 4,
        timeline_generation: 7,
        failure: None,
    };
    buffer.push(oversized).unwrap();
    assert!(matches!(
        buffer.push(next.clone()),
        Err(server::FrameBufferError::BufferCapacityExceeded { .. })
    ));
    let delivered = buffer.take().unwrap();
    let Some(ProtocolUpdate::TickBatch(batch)) = delivered.update else {
        panic!("large tick batch must remain a tick batch");
    };
    assert_eq!(batch.frames.len(), MAX_BUFFERED_EVENTS_PER_CLIENT + 1);
    assert_eq!(batch.frames.first().unwrap().tick, 1);
    assert_eq!(
        batch.frames.last().unwrap().tick,
        u64::try_from(MAX_BUFFERED_EVENTS_PER_CLIENT + 1).unwrap()
    );
    buffer.push(next).unwrap();
    let delivered = buffer.take().unwrap();
    let Some(ProtocolUpdate::TickBatch(batch)) = delivered.update else {
        panic!("following update must remain a tick batch");
    };
    assert_eq!(batch.frames[0].tick, next_tick);
    assert!(buffer.take().is_none());
}
