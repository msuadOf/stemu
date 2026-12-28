use super::*;
// ═══ 组端 Seal Failed 路径注入（第 20 任登记项收口）═══
//
// 协调者侧 SealAck 收集失败已有合同（seal_ack_failure_aborts_then_
// retry_survives）；组端 Seal 相位自身的两条显式失败防御此前无注入
// 测试：①Seal tick/round 错位（5183 形态防御）；②Seal drain 期收到
// 非数据面消息（协议错位——Batch/AcceptedBatch 之外的消息属 Seal
// 相位不可达形态，显式失败不静默）。组线程直连形态（v5 同款真实
// 通道）承载。

/// 防御 ①：Seal tick 错位——组在（tick=1, round=0）收到 Seal{tick=2}。
#[test]
fn seal_mismatched_tick_fails_explicitly() {
    use super::GroupIn;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
    let (_desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
    let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
    let abort = Arc::new(AtomicBool::new(false));
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let capture = Arc::new(Mutex::new(
        crate::verification_evidence::current_phase_timing_binding(),
    ));
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(1_000_000, 1)],
        chunk: 8,
        lot: 100,
        config: Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    state.cur_tick = 1;
    state.cur_round = 0;
    let handle = {
        let (abort, shutdown_flag, capture) = (
            Arc::clone(&abort),
            Arc::clone(&shutdown_flag),
            Arc::clone(&capture),
        );
        std::thread::spawn(move || {
            group_main(
                state,
                vec![_desk_tx],
                group_rx,
                crate::runtime::worker_context::WorkerContext {
                    up_tx,
                    abort,
                    shutdown: shutdown_flag,
                    watchdog: crate::runtime::watchdog::WatchdogConfig {
                        normal: std::time::Duration::from_secs(30),
                        long: std::time::Duration::from_secs(120),
                    },
                    capture,
                },
            )
        })
    };
    // 错位 Seal（期望 (1,0)，发 (2,0)）——显式失败（ProtocolInvariant）。
    group_tx
        .send(GroupIn::Seal {
            tick: 2,
            round_final: 0,
        })
        .expect("错位 Seal 发送");
    let outcome = handle.join().expect("组线程退出");
    let err = outcome.expect_err("Seal 错位必须显式失败");
    assert!(
        matches!(err, RuntimeError::ProtocolInvariant { .. }),
        "错误面可辨识（ProtocolInvariant）：{err:?}"
    );
    // 线程退出后 Failed 上行到达（break 前已发送；单消费者按序收）。
    let mut saw_failed = false;
    while let Ok(msg) = up_rx.try_recv() {
        if matches!(msg, UpMsg::Failed { .. }) {
            saw_failed = true;
        }
    }
    assert!(saw_failed, "组端退出前 Failed 上行（不静默）");
    assert!(abort.load(Ordering::SeqCst), "abort 标记置位（通知对端）");
}

/// 防御 ②：Seal drain 期非数据面消息显式失败不静默吞。Sol 复核 P1-3
/// 起 Abort 是合法竞态例外（收集超时后 [Seal, Abort] 同队列——存活
/// 合同由 seal_tests 的真实路径测试承载）；本测试用真外来消息
///（EchoAttention 回声请求）锚定 drain 的协议错位面。两条消息在组
/// 线程启动**前**入队（FIFO——Seal 先处理、drain 确定性消费到回声
/// 请求，无调度竞态）。
#[test]
fn seal_drain_foreign_message_fails_explicitly() {
    use super::GroupIn;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
    let (_desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
    let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
    let abort = Arc::new(AtomicBool::new(false));
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let capture = Arc::new(Mutex::new(
        crate::verification_evidence::current_phase_timing_binding(),
    ));
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(1_000_000, 1)],
        chunk: 8,
        lot: 100,
        config: Arc::new(crate::config::GameConfig::proposed_defaults()),
        ticks_per_day: 240,
        decision: None,
        plans: Vec::new(),
        script: Box::new(|_t, _r| TickPlan::default()),
    });
    state.cur_tick = 1;
    state.cur_round = 0;
    // 先入队 Seal（匹配 cur_tick/cur_round——进入 drain），紧随真外来
    // 消息（EchoAttention——Seal 相位不可达的协议错位形态）。
    group_tx
        .send(GroupIn::Seal {
            tick: 1,
            round_final: 0,
        })
        .expect("Seal 入队");
    group_tx
        .send(GroupIn::EchoAttention)
        .expect("协议错位消息入队");
    let handle = {
        let (abort, shutdown_flag, capture) = (
            Arc::clone(&abort),
            Arc::clone(&shutdown_flag),
            Arc::clone(&capture),
        );
        std::thread::spawn(move || {
            group_main(
                state,
                vec![_desk_tx],
                group_rx,
                crate::runtime::worker_context::WorkerContext {
                    up_tx,
                    abort,
                    shutdown: shutdown_flag,
                    watchdog: crate::runtime::watchdog::WatchdogConfig {
                        normal: std::time::Duration::from_secs(30),
                        long: std::time::Duration::from_secs(120),
                    },
                    capture,
                },
            )
        })
    };
    let outcome = handle.join().expect("组线程退出");
    let err = outcome.expect_err("Seal drain 期非数据面消息必须显式失败");
    assert!(
        matches!(err, RuntimeError::ProtocolInvariant { .. }),
        "错误面可辨识（协议错位）：{err:?}"
    );
    assert!(
        err.to_string().contains("非数据面消息"),
        "失败须来自 drain 协议错位面（非 Seal 错位）：{err}"
    );
    let mut saw_failed = false;
    while let Ok(msg) = up_rx.try_recv() {
        if matches!(msg, UpMsg::Failed { .. }) {
            saw_failed = true;
        }
    }
    assert!(saw_failed, "组端退出前 Failed 上行（不静默）");
    assert!(abort.load(Ordering::SeqCst), "abort 标记置位");
}
