//! 只通过公开 API 验证客户端可以依赖的观察顺序与账户可见性。
#![cfg(feature = "host-parity")]

use engine::session::authority_contract::setup;
use engine::{AccountId, Intent, LimitPrice, Money, Side, StockId};
use native_host::actor::SessionManager;
use native_host::observer::{NativeEvent, NativeObserver};
use std::sync::Arc;
use std::time::Duration;

async fn receive(observer: &mut NativeObserver) -> NativeEvent {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(event) = observer.try_recv().unwrap() {
                return event;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("超时未收到市场事件")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_tick_exposes_the_current_account_even_when_nothing_changed() {
    let manager = SessionManager::default();
    let (mut observer, baseline) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    for tick in 1..=2 {
        handles.step_once(observer.generation()).await.unwrap();
        let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
            panic!("应收到一拍")
        };
        assert_eq!(batch.runtime.tick(), tick);
        assert_eq!(batch.frames.last().unwrap().tick, tick);
        assert_eq!(
            batch.runtime.account(),
            &baseline.snapshot.accounts[&AccountId(0)]
        );
        assert!(batch.runtime.working_orders().is_empty());
        observer.accept(cursor).unwrap();
    }
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_recovers_orders_and_intraday_before_returning_to_live_ticks() {
    let manager = SessionManager::default();
    let (mut observer, initial) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    let order = Intent::PlaceLimit {
        code: StockId(0),
        side: Side::Buy,
        price: LimitPrice::Fixed(Money::from_cents(1_000)),
        qty: 100,
    };
    handles.enqueue(observer.generation(), order).await.unwrap();
    handles.step_once(observer.generation()).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应收到一拍")
    };
    assert_eq!(batch.runtime.working_orders().len(), 1);
    observer.accept(cursor).unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("应收到基线")
    };
    assert_eq!(baseline.snapshot.tick, 1);
    assert_eq!(baseline.intraday.last().unwrap().tick, 1);
    assert_eq!(baseline.working_orders[0].remaining_qty, 100);
    assert_eq!(baseline.stock_catalog, initial.stock_catalog);
    assert_eq!(baseline.company_catalog, initial.company_catalog);
    assert_eq!(baseline.civil_date, initial.civil_date);
    assert_ne!(baseline.observer_lease, initial.observer_lease);
    handles.step_once(observer.generation()).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应收到续拍")
    };
    assert_eq!(batch.runtime.tick(), 2);
    assert_eq!(batch.runtime.working_orders().len(), 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_client_consumes_the_whole_prefix_then_the_civil_boundary() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    for _ in 0..3 {
        handles.step_once(1).await.unwrap();
    }
    let outcome = handles.complete_and_advance_civil_day(1).await.unwrap();
    let NativeEvent::Tick {
        batch: first,
        cursor: one,
    } = receive(&mut observer).await
    else {
        panic!("首拍缺失")
    };
    let NativeEvent::Tick {
        batch: second,
        cursor: two,
    } = receive(&mut observer).await
    else {
        panic!("次拍缺失")
    };
    assert_eq!((first.runtime.tick(), second.runtime.tick()), (1, 2));
    assert!(
        observer.try_recv().unwrap().is_none(),
        "交付不能替客户端确认消费"
    );
    assert!(
        observer.accept(two.clone()).is_err(),
        "不得越过未确认的前缀"
    );
    observer.accept(one).unwrap();
    observer.accept(two).unwrap();
    for tick in 3..=4 {
        let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
            panic!("日结前缀不完整")
        };
        assert_eq!(batch.runtime.tick(), tick);
        observer.accept(cursor).unwrap();
    }
    let NativeEvent::Civil { update, cursor } = receive(&mut observer).await else {
        panic!("未交付日界")
    };
    assert_eq!(*update, outcome);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_restore_keeps_running_and_replacement_ignores_queued_events() {
    let manager = SessionManager::default();
    let (mut observer, initial) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.complete_and_advance_civil_day(1).await.unwrap();
    let slot = handles.save(1, None).await.unwrap();
    assert!(handles.restore(0, slot.clone()).await.is_err());
    handles.step_once(1).await.unwrap();
    assert!(handles.runtime_snapshot().await.unwrap().tick > slot.snapshot.tick);
    let restored = handles.restore(1, slot).await.unwrap();
    assert_ne!(initial.timeline_id, restored.timeline_id);
    observer.install_baseline(&restored).await.unwrap();
    assert_eq!(observer.generation(), 2);
    handles.step_once(2).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("读档后只能消费新局首拍")
    };
    assert_eq!(batch.runtime.tick(), restored.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_real_gap_can_resume_without_replaying_the_dropped_prefix() {
    let manager = SessionManager::default();
    let mut market = setup();
    let saturate = engine::session::publication::OBSERVER_PACKET_LIMIT.get()
        + engine::session::publication::OBSERVER_IN_FLIGHT_LIMIT.get()
        + 1;
    market.ticks_per_day = (saturate + 5) as u64;
    let (mut observer, _) = NativeObserver::connect(&manager, market, 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    for _ in 0..saturate {
        handles.step_once(1).await.unwrap();
    }
    loop {
        match receive(&mut observer).await {
            NativeEvent::Tick { cursor, .. } => observer.accept(cursor).unwrap(),
            NativeEvent::Gap { through } => {
                assert!(through <= saturate as u64 && through > 0);
                break;
            }
            other => panic!("缺口前有意外事件 {other:?}"),
        }
    }
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("缺口后缺少基线")
    };
    assert_eq!(baseline.snapshot.tick, saturate as u64);
    assert_eq!(baseline.intraday.last().unwrap().tick, saturate as u64);
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("未恢复到新拍")
    };
    assert_eq!(batch.frames[0].seq_from, baseline.snapshot.seq);
    assert_eq!(batch.runtime.tick(), saturate as u64 + 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_is_delivered_once_after_the_successful_prefix() {
    let manager = SessionManager::default();
    let directory = std::env::temp_dir().join(format!("native-prefix-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    manager
        .initialize_archive(
            native_store::NativeDatabase::open(&directory.join("session.db")).unwrap(),
        )
        .unwrap();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("首错前的成功提交缺失")
    };
    assert_eq!(batch.runtime.tick(), 1);
    observer.accept(cursor).unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("应收到唯一终止通知")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.tick, Some(batch.runtime.tick()));
    assert_eq!(failure.context.seq, Some(batch.runtime.seq()));
    assert!(!failure.recoverable);
    handles
        .authority_contract_step(1, "terminal-repeat".into(), None)
        .await
        .unwrap();
    assert!(observer.try_recv().unwrap().is_none());
    handles.shutdown().await.unwrap();
    drop(observer);
    drop(handles);
    drop(manager);
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn baseline_delivery_does_not_acknowledge_the_reader_before_installation() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("应收到恢复基线")
    };
    let evidence = handles
        .authority_contract_snapshot(1, "manual".into())
        .await
        .unwrap();
    assert_eq!(
        evidence["observer"]["held"], true,
        "应用尚未安装基线，发送端必须保持挂起"
    );
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("安装基线后应续拍")
    };
    assert_eq!(batch.runtime.tick(), baseline.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_replaces_the_timeline_even_when_generation_and_lease_repeat() {
    let manager = SessionManager::default();
    let (mut observer, initial) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { cursor: before, .. } = receive(&mut observer).await else {
        panic!("缺少挂牌前一拍")
    };
    let mut issued = setup().stocks.remove(0);
    issued.code = engine::StockCode("605901".into());
    issued.float_shares = 0;
    let listed = handles.list_stock(1, issued, vec![]).await.unwrap();
    assert_eq!(listed.generation, initial.generation);
    assert_eq!(listed.observer_lease, initial.observer_lease);
    assert_ne!(listed.timeline_id, initial.timeline_id);
    observer.install_baseline(&listed).await.unwrap();
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick {
        batch,
        cursor: after,
    } = receive(&mut observer).await
    else {
        panic!("缺少挂牌后新一拍")
    };
    assert_eq!(
        batch
            .frames
            .last()
            .unwrap()
            .timeseries_payload
            .markets
            .len(),
        2
    );
    assert_eq!(
        (before.lease(), before.ordinal()),
        (after.lease(), after.ordinal())
    );
    assert!(observer.accept(before).is_err());
    observer.accept(after).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consecutive_restores_only_install_the_latest_baseline() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.complete_and_advance_civil_day(1).await.unwrap();
    let slot = handles.save(1, None).await.unwrap();
    let previous = handles.restore(1, slot.clone()).await.unwrap();
    let latest = handles.restore(2, slot).await.unwrap();
    observer.install_baseline(&latest).await.unwrap();
    assert!(observer.install_baseline(&previous).await.is_err());
    assert_eq!(observer.generation(), 3);
    handles.step_once(3).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应从最新读档继续")
    };
    assert_eq!(batch.runtime.tick(), latest.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejected_baseline_does_not_rewind_the_accepted_cursor() {
    let manager = SessionManager::default();
    let (mut observer, initial) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { cursor, .. } = receive(&mut observer).await else {
        panic!("应收到首拍")
    };
    observer.accept(cursor).unwrap();
    assert!(observer.install_baseline(&initial).await.is_err());
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应收到次拍")
    };
    assert_eq!(batch.runtime.tick(), 2);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fastest_and_explicit_wire_step_share_the_same_frame_sequence() {
    use engine::session::protocol::{EngineUpdate, PausePreferences};
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    let EngineUpdate::TickBatch(wire) = handles.step(1).await.unwrap() else {
        panic!("应返回单步回执")
    };
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应收到首拍")
    };
    assert!(Arc::ptr_eq(&batch.frames[0], &wire.frames[0]));
    assert_eq!(
        batch.runtime.account(),
        &wire.runtime_delta.unwrap().accounts[&AccountId(0)]
    );
    observer.accept(cursor).unwrap();
    handles
        .set_pause_preferences(PausePreferences {
            pause_after_close: true,
            pause_before_open: false,
        })
        .await
        .unwrap();
    handles.set_speed(f64::INFINITY).await.unwrap();
    handles.set_running(true).await.unwrap();
    let mut ticks = vec![1];
    let mut seq = batch.runtime.seq();
    loop {
        match receive(&mut observer).await {
            NativeEvent::Tick { batch, cursor } => {
                assert_eq!(batch.frames[0].seq_from, seq);
                seq = batch.runtime.seq();
                ticks.extend(batch.frames.iter().map(|frame| frame.tick));
                observer.accept(cursor).unwrap();
            }
            NativeEvent::Civil { update, cursor } => {
                assert_eq!(update.seq_from, seq);
                assert_eq!(update.tick, 4);
                observer.accept(cursor).unwrap();
                break;
            }
            other => panic!("自动推进期间收到异常事件 {other:?}"),
        }
    }
    assert_eq!(ticks, [1, 2, 3, 4]);
    assert!(!handles.pacing_status().await.unwrap().running);
    handles.shutdown().await.unwrap();
}
