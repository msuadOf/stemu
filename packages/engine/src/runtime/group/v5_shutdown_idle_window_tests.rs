#[cfg(test)]
use super::{
    group_main, Arc, AtomicBool, DeskBatch, Entity, GroupAccount, GroupIn, GroupSetup,
    GroupState, Observed, Ordering, TickPlan, UpMsg,
};

/// 四审 A1 关停竞态的确定性回归：正常关停（Drain→Shutdown→Final
/// 消息协议）期间 **不置** worker_shutdown 永久标记——空闲 worker
/// 必须持续等待 Shutdown 消息（协议退出），且
/// Shutdown 处理 apply_staging 把在途回流实体落账。此前标记驱退
/// 会使空闲 worker 在 >50ms 窗内提前退出上交 Final，漏合入退款。
/// 构造：真实组线程通道；Batch（CashRefund 500）入 staging 未落账；
/// 闲置 120ms（覆盖历史提前退出窗口）；发 Shutdown；
/// 断言 Final 经协议上交且退款已落账（旧缺陷形态=提前 Final 且
/// 现金停留在 10_000_000）。
#[test]
fn v5_shutdown_over_50ms_idle_window_applies_staged_refunds() {
    let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
    let (desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
    let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
    let abort = Arc::new(AtomicBool::new(false));
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let capture = Arc::new(std::sync::Mutex::new(
        crate::verification_evidence::current_phase_timing_binding(),
    ));
    let mut state = GroupState::new(GroupSetup {
        group: 0,
        accounts: vec![GroupAccount::new(10_000_000, 1)],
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
        let abort = Arc::clone(&abort);
        let shutdown_flag = Arc::clone(&shutdown_flag);
        let capture = Arc::clone(&capture);
        std::thread::spawn(move || {
            group_main(
                state,
                vec![desk_tx],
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
    // 在途资源：退款实体入 staging（未落账——正常关停的典型在途面）。
    group_tx
        .send(GroupIn::Batch(DeskBatch {
            repurchase: Vec::new(),
            stock: 0,
            tick: 1,
            round: 0,
            entities: vec![Entity::CashRefund {
                local: 0,
                amount: 500,
            }],
            fills: Vec::new(),
            receipts: Vec::new(),
        }))
        .expect("Batch 入队");
    // 等过历史提前退出窗口，期间不能丢弃待结的回流。
    std::thread::sleep(std::time::Duration::from_millis(120));
    // 正常关停消息（协议路径——不置永久标记）。
    group_tx.send(GroupIn::Shutdown).expect("Shutdown 发送");
    let outcome = handle.join().expect("组线程退出");
    outcome.expect("正常关停协议成功（无失败）");
    // Final 必经协议上交；期末账户含在途回流落账。
    let final_state = match up_rx.recv_deadline(std::time::Duration::from_secs(5), false) {
        Ok(UpMsg::GroupFinal(f)) => *f,
        other => panic!("期望 GroupFinal，收到 {other:?}"),
    };
    assert_eq!(
        final_state.accounts[0].cash, 10_000_500,
        "在途退款实体在 Shutdown 处 apply_staging 落账（>50ms 空闲窗不丢回流）"
    );
    assert!(
        final_state
            .observed
            .iter()
            .any(|o| matches!(o, Observed::Shutdown)),
        "Shutdown 消息被协议处理（非标记驱退）"
    );
    // 永久标记全程未置位（正常关停不旁路协议）。
    assert!(
        !shutdown_flag.load(Ordering::SeqCst),
        "正常关停不置 worker_shutdown 永久标记"
    );
    assert!(!abort.load(Ordering::SeqCst), "无 Abort");
}

/// World 级正常关停协议回归（与上行循环级测试互补）：真实世界跑一拍
/// 后正常 shutdown——全部组的期末观察日志必须含 Shutdown（消息协议
/// 路径；重引"关停前置永久标记"的缺陷形态下，空闲组在标记驱退中
/// 提前退出、Shutdown 消息不被处理，observed 缺项即显红）。
#[test]
fn v5_world_shutdown_reaches_all_groups_via_message_protocol() {
    let spec = crate::runtime::skeleton_tests::basic_spec(
        2,
        1,
        1,
        Box::new(|_g| Box::new(|_t, _r| TickPlan::default())),
    );
    let mut world = crate::runtime::world::World::spawn(
        spec,
        crate::calendar::TradingCalendar::current_default_calendar()
            .expect("显式 raw Calendar 政策合法"),
    )
    .expect("世界构造");
    world.run_ticks(1).expect("首拍");
    let report = world.shutdown().expect("正常关停成功");
    assert_eq!(report.group_finals.len(), 2, "两组期末态齐");
    for final_state in &report.group_finals {
        assert!(
            final_state
                .observed
                .iter()
                .any(|o| matches!(o, Observed::Shutdown)),
            "组 {} 的 Shutdown 经消息协议处理（非标记驱退提前退出）",
            final_state.group
        );
    }
    for (who, result) in &report.worker_results {
        assert!(result.is_ok(), "worker {who:?} 正常退出：{result:?}");
    }
}
