//! 拒收表示该投递及后续增量无法用于本地状态。不会生成 ACK，也不应吞掉终止首错。
use super::*;
use native_host::observer::NativeCursor;

async fn next_tick(observer: &mut NativeObserver) -> NativeCursor {
    let NativeEvent::Tick { cursor, .. } = receive(observer).await else {
        panic!("应收到行情")
    };
    cursor
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejecting_a_tick_invalidates_the_unaccepted_suffix_and_resumes_at_a_held_baseline() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    for _ in 0..3 {
        handles.step_once(1).await.unwrap();
    }
    let bad = next_tick(&mut observer).await;
    let next = next_tick(&mut observer).await;
    assert!(observer.reject_and_refresh(next.clone()).is_err());
    assert!(!observer.is_refreshing());
    observer.reject_and_refresh(bad.clone()).unwrap();
    assert!(observer.is_refreshing());
    assert!(observer.reject_and_refresh(bad.clone()).is_err());
    assert!(observer.accept(bad.clone()).is_err());
    assert!(observer.accept(next.clone()).is_err());
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("拒收后不能继续应用旧增量")
    };
    assert_eq!(baseline.snapshot.tick, 3);
    assert_eq!(baseline.intraday.last().unwrap().tick, 3);
    assert_eq!(baseline.publication_ordinal, "3");
    assert_ne!(baseline.observer_lease, bad.lease().to_string());
    let evidence = handles
        .authority_contract_snapshot(1, "manual".into())
        .await
        .unwrap();
    assert_eq!(evidence["observer"]["held"], true);
    assert_eq!(evidence["observer"]["accepted"], "0");
    assert!(observer.reject_and_refresh(next).is_err());
    handles.step_once(1).await.unwrap();
    let NativeEvent::Tick { batch, cursor } = receive(&mut observer).await else {
        panic!("应从权威基线继续")
    };
    assert_eq!(batch.frames[0].seq_from, baseline.snapshot.seq);
    assert_eq!(cursor.ordinal(), 4);
    observer.accept(cursor.clone()).unwrap();
    assert!(observer.reject_and_refresh(cursor).is_err());
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejecting_while_a_refresh_waits_for_ack_replaces_its_cut_and_discards_queued_ticks() {
    let manager = SessionManager::default();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let bad = next_tick(&mut observer).await;
    observer.request_refresh().unwrap();
    handles.step_once(1).await.unwrap();
    observer.reject_and_refresh(bad).unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("已被拒收的切点不能再等待 ACK 或交付旧租约的续包")
    };
    assert_eq!(baseline.snapshot.tick, 2);
    assert_eq!(baseline.observer_lease, "2");
    handles.step_once(1).await.unwrap();
    let resumed = next_tick(&mut observer).await;
    assert_eq!((resumed.lease(), resumed.ordinal()), (2, 3));
    observer.accept(resumed).unwrap();
    observer.request_refresh().unwrap();
    let NativeEvent::Baseline(snapshot) = receive(&mut observer).await else {
        panic!("旧切点不得影响新一轮主动刷新")
    };
    assert_eq!(
        (snapshot.snapshot.tick, snapshot.observer_lease.as_str()),
        (3, "3")
    );
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_window_after_rejection_cannot_hide_the_terminal_failure() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let bad = next_tick(&mut observer).await;
    handles.step_once(1).await.unwrap();
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    observer.reject_and_refresh(bad).unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("坏包不能掩盖终止首错")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.tick, Some(3));
    assert!(
        failure.message.contains("1–3"),
        "拒收后的不可用范围必须可见"
    );
    assert!(observer.try_recv().unwrap().is_none());
    assert!(!observer.is_refreshing());
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejecting_the_civil_boundary_keeps_the_archiving_failure_in_the_baseline() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles
        .authority_contract_step(1, "archive-full".into(), None)
        .await
        .unwrap();
    for _ in 0..4 {
        let cursor = next_tick(&mut observer).await;
        observer.accept(cursor).unwrap();
    }
    let NativeEvent::Civil { cursor, update } = receive(&mut observer).await else {
        panic!("应收到日界")
    };
    observer.reject_and_refresh(cursor).unwrap();
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("拒收后应通过基线恢复日界和故障")
    };
    assert_eq!(baseline.snapshot.seq, update.seq_to);
    let failure = baseline.failure.unwrap();
    assert_eq!(failure.code, "DAY_END_ARCHIVE_FAILED");
    assert!(failure.recoverable);
    assert!(observer.try_recv().unwrap().is_none());
    assert!(handles.shutdown().await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_latched_during_rejection_is_not_overwritten_by_the_refresh_reply() {
    let fixture = ArchiveFixture::default();
    let manager = fixture.open();
    let (mut observer, _) = NativeObserver::connect(&manager, setup(), 7).await.unwrap();
    let handles = Arc::clone(observer.handles());
    handles.step_once(1).await.unwrap();
    let bad = next_tick(&mut observer).await;
    observer.reject_and_refresh(bad).unwrap();
    handles
        .authority_contract_step(1, "prefix-failure".into(), None)
        .await
        .unwrap();
    let NativeEvent::Failure {
        failure,
        cursor: None,
    } = receive(&mut observer).await
    else {
        panic!("未安装基线前发生的首错不能被刷新回执掩盖")
    };
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.context.tick, Some(2));
    assert!(failure.message.contains("1–2"));
    assert!(observer.try_recv().unwrap().is_none());
    handles.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejecting_an_unaccepted_prefix_after_an_overflow_can_still_repair_the_view() {
    let manager = SessionManager::default();
    let (mut observer, cursors) = overflow_while_holding_first_tick(&manager).await;
    let handles = Arc::clone(observer.handles());
    assert!(observer.request_refresh().is_err());
    observer.reject_and_refresh(cursors[0].clone()).unwrap();
    for cursor in cursors {
        assert!(observer.accept(cursor).is_err());
    }
    let NativeEvent::Baseline(baseline) = receive(&mut observer).await else {
        panic!("显式拒收后仍需从真实缺口恢复")
    };
    handles.step_once(1).await.unwrap();
    let resumed = next_tick(&mut observer).await;
    assert_eq!(
        resumed.ordinal(),
        baseline.publication_ordinal.parse::<u64>().unwrap() + 1
    );
    observer.accept(resumed).unwrap();
    handles.shutdown().await.unwrap();
}
