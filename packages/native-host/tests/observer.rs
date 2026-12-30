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
async fn reinstalling_a_refresh_cut_does_not_block_the_next_tick() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("应收到主动刷新基线")
    };
    observer.install_baseline(&baseline).await.unwrap();
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("重复安装同一切点后，仍应按序收到后续行情")
    };
    assert_eq!(batch.runtime.tick(), baseline.snapshot.tick + 1);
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
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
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
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn baseline_delivery_does_not_acknowledge_the_reader_before_installation() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Tick { cursor, .. } = receive(&mut observer).await else {
        panic!("已提交的首拍必须在刷新基线之前交付")
    };
    assert!(observer.try_recv().unwrap().is_none());
    observer.accept(cursor).unwrap();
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
    assert!(observer.reject_and_refresh(before.clone()).is_err());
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_never_skips_a_rejection_or_an_unaccepted_civil_boundary() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles
        .enqueue(
            1,
            Intent::PlaceLimit {
                code: StockId(0),
                side: Side::Sell,
                price: LimitPrice::Fixed(Money::from_cents(1_000)),
                qty: 100,
            },
        )
        .await
        .unwrap();
    let boundary = handles.complete_and_advance_civil_day(1).await.unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Tick {
        batch,
        cursor: ticks,
    } = receive(&mut observer).await
    else {
        panic!("主动刷新不得越过玩家拒单")
    };
    assert!(batch
        .frames
        .iter()
        .flat_map(|frame| frame.events())
        .any(|event| matches!(
            event,
            engine::Event::IntentRejected {
                account: AccountId(0),
                ..
            }
        )));
    let NativeEvent::Civil {
        update,
        cursor: civil,
    } = receive(&mut observer).await
    else {
        panic!("主动刷新不得越过已提交的日界")
    };
    assert_eq!(*update, boundary);
    assert!(observer.try_recv().unwrap().is_none());
    let before = handles
        .authority_contract_snapshot(1, "manual".into())
        .await
        .unwrap();
    assert_eq!(before["observer"]["accepted"], "0");
    observer.accept(ticks).unwrap();
    observer.accept(civil).unwrap();
    let NativeEvent::Baseline(snapshot) = receive(&mut observer).await else {
        panic!("缺少日界后的基线")
    };
    assert_eq!(
        (snapshot.snapshot.tick, snapshot.snapshot.seq),
        (boundary.tick, boundary.seq_to)
    );
    handles.shutdown().await.unwrap();
}

struct ArchiveFixture(std::path::PathBuf);
impl ArchiveFixture {
    fn open(&self) -> SessionManager {
        std::fs::create_dir(&self.0).unwrap();
        let manager = SessionManager::default();
        manager
            .initialize_archive(
                native_store::NativeDatabase::open(&self.0.join("session.db")).unwrap(),
            )
            .unwrap();
        manager
    }
}
impl Default for ArchiveFixture {
    fn default() -> Self {
        Self(std::env::temp_dir().join(format!("native-refresh-{}", uuid::Uuid::new_v4())))
    }
}
impl Drop for ArchiveFixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_waits_for_the_archiving_failure_after_the_committed_close() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles
        .authority_contract_step(1, "archive-full".into(), None)
        .await
        .unwrap();
    observer.request_refresh().unwrap();
    for tick in 1..=4 {
        let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
            panic!("已提交交易前缀丢失")
        };
        assert_eq!(batch.runtime.tick(), tick);
        observer.accept(cursor).unwrap();
    }
    let NativeEvent::Civil { update, cursor } = receive(&mut observer).await else {
        panic!("应收到归档前已提交的日界")
    };
    observer.accept(cursor).unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: Some(cursor),
    } = receive(&mut observer).await
    else {
        panic!("刷新不得覆盖归档故障")
    };
    assert!(failure.recoverable);
    assert_eq!(failure.code, "DAY_END_ARCHIVE_FAILED");
    assert!(observer.reject_and_refresh(cursor.clone()).is_err());
    assert!(observer.try_recv().unwrap().is_none());
    observer.accept(cursor).unwrap();
    let NativeEvent::Baseline(snapshot) = receive(&mut observer).await else {
        panic!("应收到故障后的基线")
    };
    assert_eq!(snapshot.snapshot.seq, update.seq_to);
    assert_eq!(snapshot.failure.unwrap().code, failure.code);
    assert!(
        handles.shutdown().await.is_err(),
        "已阻塞的归档不能当作关闭成功"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_after_a_refresh_cut_keeps_the_successful_prefix_and_first_failure() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    observer.request_refresh().unwrap();
    assert!(matches!(
        receive(&mut observer).await,
        NativeEvent::Baseline(_)
    ));
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("基线放行前提交的一拍不可丢失")
    };
    assert_eq!(batch.runtime.tick(), 1);
    observer.accept(cursor).unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("应收到原始终止错误")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.seq, Some(batch.runtime.seq()));
    assert!(observer.try_recv().unwrap().is_none());
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_during_refresh_is_not_hidden_by_a_closed_control_channel() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    observer.request_refresh().unwrap();
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    for tick in 1..=2 {
        let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
            panic!("终止前的成功提交缺失")
        };
        assert_eq!(batch.runtime.tick(), tick);
        observer.accept(cursor).unwrap();
    }
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("刷新回执不可覆盖真实故障")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.tick, Some(2));
    assert!(observer.try_recv().unwrap().is_none());
    handles.shutdown().await.unwrap();
}

async fn overflow_while_holding_first_tick(
    manager: &SessionManager,
) -> (NativeObserver, Vec<native_host::observer::NativeCursor>) {
    let limit = engine::session::publication::OBSERVER_PACKET_LIMIT.get()
        + engine::session::publication::OBSERVER_IN_FLIGHT_LIMIT.get()
        + 1;
    let mut market = setup();
    market.ticks_per_day = (limit + 10) as u64;
    let (mut observer, _) = NativeObserver::connect(manager, market, 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { cursor, .. } = receive(&mut observer).await else {
        panic!("缺少首拍")
    };
    let mut unaccepted = vec![cursor];
    for _ in 1..limit {
        handles.step_once(1).await.unwrap();
    }
    loop {
        match receive(&mut observer).await {
            NativeEvent::Tick { cursor, .. } => unaccepted.push(cursor),
            NativeEvent::Gap { .. } => return (observer, unaccepted),
            event => panic!("出现缺口前不应收到 {event:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gap_does_not_accept_the_observations_the_client_still_holds() {
    let manager = SessionManager::default();
    let (mut observer, unaccepted) = overflow_while_holding_first_tick(&manager).await;
    assert!(
        observer.request_refresh().is_err(),
        "已交付但未接纳的前缀仍需调用方主动接纳"
    );
    for cursor in unaccepted {
        observer.accept(cursor).unwrap();
    }
    observer.request_refresh().unwrap();
    assert!(matches!(
        receive(&mut observer).await,
        NativeEvent::Baseline(_)
    ));
    observer.handles().shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gap_cannot_hide_a_later_successful_prefix_while_releasing_the_baseline() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, unaccepted) = overflow_while_holding_first_tick(&manager).await;
    let handles = Arc::clone(observer.handles());
    for cursor in unaccepted {
        observer.accept(cursor).unwrap();
    }
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("缺口恢复应拿到权威基线")
    };
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("缺口后的新提交不能被跨过")
    };
    assert_eq!(batch.runtime.tick(), baseline.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("缺少真实终止通知")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.tick, Some(batch.runtime.tick()));
    assert!(!observer.is_refreshing());
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_save_starts_paused_with_a_fresh_cursor_and_the_same_day_end() {
    let manager = SessionManager::default();
    let (mut first, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let old = Arc::clone(first.handles());
    old.step_once(1).await.unwrap();
    let NativeEvent::Tick {
        cursor: previous, ..
    } = receive(&mut first).await
    else {
        panic!("应先收到旧局首拍")
    };
    old.complete_and_advance_civil_day(1).await.unwrap();
    let slot = old.save(1, None).await.unwrap();
    let (mut opened, baseline) = NativeObserver::from_save(&manager, slot.clone())
        .await
        .unwrap();
    assert_ne!(opened.session_id(), first.session_id());
    assert_eq!(opened.generation(), 1);
    assert_eq!(baseline.timeline_id, opened.session_id());
    assert_eq!(baseline.publication_ordinal, "0");
    assert_eq!(baseline.observer_lease, "1");
    assert!(baseline.failure.is_none());
    assert!(baseline.intraday.is_empty());
    assert!(baseline.working_orders.is_empty());
    assert!(opened.try_recv().unwrap().is_none());
    let current = Arc::clone(opened.handles());
    assert!(!current.pacing_status().await.unwrap().running);
    let key = baseline.latest_checkpoint.unwrap();
    assert_eq!(key.seq, slot.snapshot.seq);
    assert_eq!(Some(key.settled_date), slot.civil_clock.settled_through);
    let captured = current.save(1, Some(key)).await.unwrap();
    assert_eq!(
        serde_json::to_value(&captured).unwrap(),
        serde_json::to_value(&slot).unwrap()
    );
    current.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut opened).await else {
        panic!("新局应从日终档下一拍开始")
    };
    assert_eq!(batch.frames[0].seq_from, slot.snapshot.seq);
    assert_eq!(batch.runtime.tick(), slot.snapshot.tick + 1);
    assert_eq!(
        (cursor.lease(), cursor.ordinal()),
        (previous.lease(), previous.ordinal())
    );
    assert!(opened.reject_and_refresh(previous.clone()).is_err());
    assert!(opened.accept(previous.clone()).is_err());
    first.accept(previous).unwrap();
    opened.accept(cursor).unwrap();
    current.shutdown().await.unwrap();
    old.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_open_does_not_replace_the_running_archive_writer() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let original = observer.handles();
    original
        .authority_contract_step(1, "without-observer".into(), None)
        .await
        .unwrap();
    let mut invalid = original.save(1, None).await.unwrap();
    let first = invalid.snapshot.seq;
    invalid.setup.ticks_per_day = 0;
    let expected = original
        .restore(1, invalid.clone())
        .await
        .unwrap_err()
        .to_string();
    let result = NativeObserver::from_save(&manager, invalid).await;
    assert_eq!(result.err().expect("非法日终档不能启动会话"), expected);
    original
        .authority_contract_step(1, "without-observer".into(), None)
        .await
        .unwrap();
    assert!(original.save(1, None).await.unwrap().snapshot.seq > first);
    original.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consumed_listing_fence_can_be_reissued_without_listing_again() {
    let manager = SessionManager::default();
    let (mut observer, initial) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    let mut issued = setup().stocks.remove(0);
    issued.code = engine::StockCode("605903".into());
    let listed = handles.list_stock(1, issued, vec![]).await.unwrap();
    assert_ne!(listed.timeline_id, initial.timeline_id);
    // 模拟围栏已被另一条控制请求使用，但应用尚未安装新收件箱。
    handles
        .resume_observer(
            1,
            listed.observer_lease.parse().unwrap(),
            listed.publication_ordinal.parse().unwrap(),
        )
        .await
        .unwrap();
    assert!(observer
        .install_baseline(&listed)
        .await
        .unwrap_err()
        .starts_with("OBSERVER_BASELINE_STALE"));
    let latest = handles.query_baseline(observer.generation()).await.unwrap();
    assert_eq!(latest.timeline_id, listed.timeline_id);
    assert_eq!(latest.generation, listed.generation);
    assert_eq!(latest.stock_catalog, listed.stock_catalog);
    assert_eq!(latest.stock_catalog.len(), 2);
    observer.install_baseline(&latest).await.unwrap();
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应从挂牌后的下一拍继续")
    };
    assert_eq!(batch.runtime.tick(), latest.snapshot.tick + 1);
    assert_eq!(batch.frames[0].timeseries_payload.markets.len(), 2);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[test]
fn an_owned_save_is_reused_as_the_latest_validated_candidate() {
    use engine::session::protocol::ProtocolSession;
    let mut first = ProtocolSession::new(setup(), 7).unwrap();
    for _ in 0..4 {
        first.step_frame().unwrap();
    }
    first.end_civil_day_update().unwrap();
    let slot = first.save().unwrap();
    let stocks = slot.setup.stocks.as_ptr();
    let resumed = ProtocolSession::restore_owned(slot).unwrap();
    let key = resumed.latest_day_end_key().unwrap();
    let candidate = resumed.take_save_candidate(&key).unwrap();
    assert_eq!(
        candidate.setup.stocks.as_ptr(),
        stocks,
        "日终档已经移交，无需再整份克隆"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reissued_listing_baseline_at_a_later_cut_does_not_block_the_next_refresh() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    let mut issued = setup().stocks.remove(0);
    issued.code = engine::StockCode("605904".into());
    let listed = handles.list_stock(1, issued, vec![]).await.unwrap();
    // 仅推进无委托的一拍，让另一次权威读取签发一个非零游标。
    handles.step_once(1).await.unwrap();
    let latest = handles.query_baseline(1).await.unwrap();
    assert_eq!(latest.timeline_id, listed.timeline_id);
    assert_eq!(latest.publication_ordinal, "1");
    assert!(observer.install_baseline(&listed).await.is_err());
    observer.install_baseline(&latest).await.unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(refreshed) = receive(&mut observer).await else {
        panic!("安装的切点不能再等待旧窗口的 ACK")
    };
    assert_eq!(refreshed.snapshot, latest.snapshot);
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("刷新后应收到正常续拍")
    };
    assert_eq!(batch.runtime.tick(), latest.snapshot.tick + 1);
    observer.accept(cursor).unwrap();
    handles.shutdown().await.unwrap();
}

#[path = "observer/rejection.rs"]
mod rejection;
