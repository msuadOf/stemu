//! 经真实 SessionHandles 和 Tauri 事件测试远端观察合同，使用 mock_app 避免创建窗口。
#![cfg(feature = "host-parity")]

use engine::session::{
    authority_contract::setup,
    protocol::{EngineUpdate, PausePreferences, ReplayGuard},
    publication::{OBSERVER_IN_FLIGHT_LIMIT, OBSERVER_PACKET_LIMIT},
};
use engine::SessionSetup;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use stock_market_game_lib::{
    actor::{SessionHandles, SessionManager},
    TauriEventSink, ENGINE_EVENT_NAME, ENGINE_FAILURE_NAME,
};
use tauri::Listener;
use tokio::sync::mpsc;

struct Desktop {
    _app: tauri::App<tauri::test::MockRuntime>,
    host: Arc<SessionHandles>,
    events: mpsc::UnboundedReceiver<Value>,
}

impl Desktop {
    async fn open(market: SessionSetup) -> Self {
        let app = tauri::test::mock_app();
        let (sender, events) = mpsc::unbounded_channel();
        for name in [ENGINE_EVENT_NAME, ENGINE_FAILURE_NAME] {
            let output = sender.clone();
            app.listen(name, move |event| {
                output
                    .send(serde_json::from_str(event.payload()).unwrap())
                    .unwrap();
            });
        }
        let manager = SessionManager::default();
        manager
            .initialize_archive(native_store::NativeDatabase::open_in_memory().unwrap())
            .unwrap();
        let id = manager
            .new_session(market, 7, TauriEventSink::new(app.handle().clone()))
            .await
            .unwrap();
        Self {
            _app: app,
            host: manager.remove(&id).await.unwrap(),
            events,
        }
    }

    async fn next(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(3), self.events.recv())
            .await
            .expect("等待 Tauri 事件超时")
            .expect("Tauri 观察流提前关闭")
    }

    async fn accept(&self, generation: u64, event: &Value) {
        let cursor = |name: &str| event[name].as_str().unwrap().parse().unwrap();
        self.host
            .acknowledge_observer(
                generation,
                cursor("observer_lease"),
                cursor("publication_ordinal"),
            )
            .await
            .unwrap();
    }
}

fn update(event: &Value) -> EngineUpdate {
    serde_json::from_value(event["update"].clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_client_consumes_the_whole_prefix_then_the_civil_boundary() {
    let mut client = Desktop::open(setup()).await;
    let mut expected = Vec::new();
    for _ in 0..4 {
        expected.push(client.host.step(1).await.unwrap());
    }
    let civil = client.host.advance_civil_day(1).await.unwrap();
    expected.push(EngineUpdate::CivilUpdate(Box::new(civil)));
    let first = client.next().await;
    let second = client.next().await;
    assert_eq!(first["publication_ordinal"], "1");
    assert_eq!(second["publication_ordinal"], "2");
    assert!(client
        .host
        .acknowledge_observer(1, 1, 2)
        .await
        .unwrap_err()
        .starts_with("OBSERVER_ACK_INVALID"));
    assert!(client.events.try_recv().is_err());
    assert_eq!(update(&first), expected[0]);
    assert_eq!(update(&second), expected[1]);
    client.accept(1, &first).await;
    client.accept(1, &second).await;
    for item in &expected[2..] {
        let event = client.next().await;
        assert_eq!(&update(&event), item);
        client.accept(1, &event).await;
    }
    client.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_real_gap_can_resume_without_replaying_the_dropped_prefix() {
    let count = OBSERVER_PACKET_LIMIT.get() + OBSERVER_IN_FLIGHT_LIMIT.get() + 1;
    let mut market = setup();
    market.ticks_per_day = count as u64 + 5;
    let mut client = Desktop::open(market).await;
    for _ in 0..count {
        client.host.step(1).await.unwrap();
    }
    loop {
        let event = client.next().await;
        if let Some(gap) = event.get("gap") {
            let through = gap["through"].as_str().unwrap().parse::<usize>().unwrap();
            assert!((1..=count).contains(&through));
            break;
        }
        client.accept(1, &event).await;
    }

    client.host.set_observer_held(1, 2, true).await.unwrap();
    let cut = client.host.query_baseline(1).await.unwrap();
    assert_eq!(cut.observer_lease, "2");
    assert_eq!(cut.snapshot.tick, count as u64);
    assert_eq!(cut.intraday.last().unwrap().tick, cut.snapshot.tick);
    let ordinal = cut.publication_ordinal.parse().unwrap();
    assert_eq!(ordinal, count as u64);
    client.host.resume_observer(1, 2, ordinal).await.unwrap();
    client.host.step(1).await.unwrap();
    assert!(client.events.try_recv().is_err());
    assert_eq!(
        client
            .host
            .set_observer_held(1, 1, false)
            .await
            .unwrap_err(),
        "STALE_OBSERVER_LEASE"
    );
    client.host.set_observer_held(1, 2, false).await.unwrap();
    let live = client.next().await;
    let EngineUpdate::TickBatch(batch) = update(&live) else {
        panic!("基线之后须收到新拍")
    };
    assert_eq!(batch.frames[0].seq_from, cut.snapshot.seq);
    assert_eq!(batch.frames[0].tick, cut.snapshot.tick + 1);
    client.accept(1, &live).await;
    client.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_restore_keeps_running_and_replacement_ignores_stale_acks() {
    let mut client = Desktop::open(setup()).await;
    let host = &client.host;
    let timeline = host.query_baseline(1).await.unwrap().timeline_id;
    // 暂挂旧代，令真实的旧输出留在队列中。
    host.set_observer_held(1, 2, true).await.unwrap();
    for _ in 0..4 {
        host.step(1).await.unwrap();
    }
    host.advance_civil_day(1).await.unwrap();
    let slot = host.save(1, None).await.unwrap();
    assert!(host.restore(0, slot.clone()).await.is_err());
    host.step(1).await.unwrap();
    assert_eq!(
        host.runtime_snapshot().await.unwrap().tick,
        slot.snapshot.tick + 1
    );
    let first = host.restore(1, slot.clone()).await.unwrap();
    let last = host.restore(2, slot).await.unwrap();
    assert_ne!(first.timeline_id, timeline);
    assert_ne!(last.timeline_id, first.timeline_id);
    assert_eq!(last.generation, "3");
    assert_eq!(
        host.resume_observer(2, 1, 0).await.unwrap_err(),
        "STALE_SESSION_GENERATION"
    );
    assert_eq!(
        host.acknowledge_observer(1, 2, 1).await.unwrap_err(),
        "STALE_SESSION_GENERATION"
    );
    host.step(3).await.unwrap();
    let current = client.next().await;
    assert_eq!(current["timeline_id"], last.timeline_id);
    assert_eq!(current["publication_ordinal"], "1");
    let EngineUpdate::TickBatch(batch) = update(&current) else {
        panic!("读档后应收到新时间线首拍")
    };
    assert_eq!(batch.frames[0].tick, last.snapshot.tick + 1);
    client.accept(3, &current).await;
    client.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fastest_and_explicit_wire_step_share_the_same_frame_sequence() {
    let mut client = Desktop::open(setup()).await;
    let first = client.host.step(1).await.unwrap();
    let event = client.next().await;
    assert_eq!(update(&event), first);
    client.accept(1, &event).await;
    let mut replay = ReplayGuard::new(0, 0);
    replay.ingest(&first).unwrap();
    client
        .host
        .set_pause_preferences(PausePreferences {
            pause_after_close: true,
            pause_before_open: false,
        })
        .await
        .unwrap();
    client.host.set_speed(f64::INFINITY).await.unwrap();
    client.host.set_running(true).await.unwrap();
    let mut ticks = vec![1];
    loop {
        let event = client.next().await;
        let item = update(&event);
        replay.ingest(&item).unwrap();
        client.accept(1, &event).await;
        match item {
            EngineUpdate::TickBatch(batch) => {
                ticks.extend(batch.frames.iter().map(|frame| frame.tick))
            }
            EngineUpdate::CivilUpdate(update) => {
                assert_eq!(update.tick, 4);
                break;
            }
        }
    }
    assert_eq!(ticks, [1, 2, 3, 4]);
    assert!(!client.host.speed_metrics().await.unwrap().running);
    client.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_is_delivered_once_after_the_successful_prefix() {
    let mut client = Desktop::open(setup()).await;
    client
        .host
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let first = client.next().await;
    let EngineUpdate::TickBatch(batch) = update(&first) else {
        panic!("缺少首错前的成功提交")
    };
    assert_eq!(batch.frames[0].tick, 1);
    let failure = client.next().await;
    assert_eq!(failure["code"], "STEP_FATAL");
    assert_eq!(failure["context"]["tick"], batch.frames[0].tick);
    assert_eq!(failure["context"]["seq"], batch.frames[0].seq_to);
    assert_eq!(failure["recoverable"], false);
    assert!(failure.get("publication_ordinal").is_none());
    client
        .host
        .authority_contract_step(1, "terminal-repeat".into(), None)
        .await
        .unwrap();
    client.host.shutdown().await.unwrap();
    assert!(client.events.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn committed_close_precedes_archiving_failure_and_failure_survives_a_refresh() {
    let mut client = Desktop::open(setup()).await;
    client
        .host
        .authority_contract_step(1, "archive-full".into(), None)
        .await
        .unwrap();
    for tick in 1..=4 {
        let event = client.next().await;
        let EngineUpdate::TickBatch(batch) = update(&event) else {
            panic!("已提交交易前缀丢失")
        };
        assert_eq!(batch.frames[0].tick, tick);
        client.accept(1, &event).await;
    }
    let boundary = client.next().await;
    let EngineUpdate::CivilUpdate(civil) = update(&boundary) else {
        panic!("归档失败前缺少日界")
    };
    client.accept(1, &boundary).await;
    let error = client.next().await;
    assert_eq!(error["code"], "DAY_END_ARCHIVE_FAILED");
    assert_eq!(error["recoverable"], true);
    client.accept(1, &error).await;
    let snapshot = client.host.query_baseline(1).await.unwrap();
    assert_eq!(snapshot.snapshot.seq, civil.seq_to);
    assert_eq!(snapshot.failure.unwrap().code, "DAY_END_ARCHIVE_FAILED");
    assert!(client.host.shutdown().await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reissued_cut_rejects_the_old_cursor_and_keeps_the_new_suffix() {
    let mut client = Desktop::open(setup()).await;
    client.host.step(1).await.unwrap();
    let rejected = client.next().await;
    let host = &client.host;
    host.set_observer_held(1, 2, true).await.unwrap();
    let old = host.query_baseline(1).await.unwrap();
    host.step(1).await.unwrap();
    let new = host.query_baseline(1).await.unwrap();
    assert_eq!(old.publication_ordinal, rejected["publication_ordinal"]);
    assert_eq!(new.snapshot.tick, 2);
    assert_eq!(new.observer_lease, "2");
    assert_eq!(
        host.acknowledge_observer(1, 1, 1).await.unwrap_err(),
        "STALE_OBSERVER_LEASE"
    );
    assert!(host
        .resume_observer(1, 2, 1)
        .await
        .unwrap_err()
        .starts_with("OBSERVER_BASELINE_STALE"));
    let view = host
        .authority_contract_snapshot(1, "manual".into())
        .await
        .unwrap();
    assert_eq!(view["observer"]["held"], true);
    assert_eq!(view["observer"]["accepted"], "0");
    host.resume_observer(1, 2, 2).await.unwrap();
    host.step(1).await.unwrap();
    assert!(client.events.try_recv().is_err());
    host.set_observer_held(1, 2, false).await.unwrap();
    let event = client.next().await;
    let EngineUpdate::TickBatch(batch) = update(&event) else {
        panic!("应收到新切点的后续行情")
    };
    assert_eq!(batch.frames[0].seq_from, new.snapshot.seq);
    assert_eq!(batch.frames[0].tick, 3);
    client.accept(1, &event).await;
    client.host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_during_a_held_refresh_reports_the_missing_prefix_once() {
    let mut client = Desktop::open(setup()).await;
    client.host.set_observer_held(1, 2, true).await.unwrap();
    let baseline = client.host.query_baseline(1).await.unwrap();
    assert!(baseline.failure.is_none());
    client
        .host
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let terminal = client.next().await;
    assert_eq!(terminal["code"], "STEP_FATAL");
    assert_eq!(terminal["observer_lease"], "2");
    assert!(terminal["message"].as_str().unwrap().contains("1–1"));
    let failed = client.host.query_baseline(1).await.unwrap();
    assert_eq!(failed.failure.unwrap().code, "STEP_FATAL");
    assert_eq!(failed.snapshot.tick, baseline.snapshot.tick + 1);
    client.host.shutdown().await.unwrap();
    assert!(client.events.try_recv().is_err());
}
