use super::*;

/// Sol 五轮修复：commit_from 游标/镜像交接——shadow 期间演进的
/// runtime 缓存域（desk 序号游标、簿镜像）提交时不得丢弃（此前
/// 只解构不赋回，authority 保留旧值；runtime step 原地安装不经此
/// 边界故未显红——shadow 边界的直接锚）。镜像缺席（瞬态缺席拍）
/// 时游标缓存仍须跨 shadow/commit 保留。
#[test]
#[cfg(all(test, libos_native))]
fn sol5r_commit_from_transfers_runtime_cache_domains() {
    let mut session = GameSession::new(npc_working_quote_tests::retail_quote_setup(), 4242)
        .expect("会话构造");
    // 基线：缓存游标=5，镜像缺席（瞬态缺席静止点形态）。
    session.state.runtime_desk_serial_cursors = vec![5];
    assert!(session.state.desk_book_mirror.is_empty());
    let mut shadow = session.state.clone_for_shadow().expect("shadow 克隆");
    // shadow 期间游标演进到 9、镜像建立（install 段形态）。
    shadow.runtime_desk_serial_cursors = vec![9];
    shadow.desk_book_mirror.insert(
        StockId(0),
        std::sync::Arc::new(DeskBookMirror {
            orders: Vec::new(),
            last_price: crate::money::Money::from_cents(1000),
            public_cutoff_serial: 0,
            next_serial: 9,
        }),
    );
    session.state.commit_from(shadow);
    assert_eq!(
        session.state.runtime_desk_serial_cursors,
        vec![9],
        "游标缓存必须跨 shadow/commit 交接（不丢弃 shadow 新值）"
    );
    assert_eq!(
        session.state.desk_book_mirror[&StockId(0)].next_serial,
        9,
        "镜像（含 next_serial）必须跨 shadow/commit 交接"
    );
    // save 静止点游标=缓存值（镜像缺席场景的兜底链）。
    let save = session.save().expect("存档");
    assert_eq!(
        save.book_next_sequences[&StockId(0)],
        9,
        "镜像缺席时 save 游标由会话缓存承载"
    );
}

/// Sol 复核阻断 P1-1：在途快照生命周期——shadow/commit 边界。
/// runtime_resting_snapshot 是 P2-4 起 envelope 派生的唯一现势源
///（ledger 已停逐拍维护）：shadow 克隆必须**携带**权威快照（瞬态
/// 缓存域随 shadow——与 desk_book_mirror/游标先例同式），commit_from
/// 必须**移交** shadow 值（shadow 期间演进的快照不得丢弃——丢弃后
/// envelope 查询/save 读 stale ledger，新挂单消失/旧单复活）。
#[test]
fn sol_r22_commit_from_carries_and_transfers_resting_snapshot() {
    let mut session = GameSession::new(npc_working_quote_tests::retail_quote_setup(), 4242)
        .expect("会话构造");
    // 权威在途快照在位（上一成功拍发布版本句柄形态——Arc 廉价）。
    let fact = |order_serial: u64| crate::runtime::RestingFact {
        owner: (0, 0),
        side: crate::orderbook::Side::Sell,
        price: 2000,
        qty: 100,
        purse: 0,
        filled_value: 0,
        filled_qty: 0,
        charged_commission: 0,
        charged_stamp_tax: 0,
        charged_transfer_fee: 0,
        order_serial,
    };
    session.state.runtime_resting_snapshot = Some(RuntimeRestingSnapshot {
        facts: vec![std::sync::Arc::new(vec![fact(7)])],
        id_map: std::sync::Arc::new(vec![AccountId(1)]),
        accounts_per_group: 1,
        projection_cache: None,
    });
    let mut shadow = session.state.clone_for_shadow().expect("shadow 克隆");
    assert!(
        shadow.runtime_resting_snapshot.is_some(),
        "shadow 必须携带权威快照（瞬态缓存域随 shadow——清空使 shadow 边界的查询/save 读 stale ledger）"
    );
    // shadow 期间快照演进（新拍发布版本形态——order_serial 前进）。
    shadow.runtime_resting_snapshot = Some(RuntimeRestingSnapshot {
        facts: vec![std::sync::Arc::new(vec![fact(9)])],
        id_map: std::sync::Arc::new(vec![AccountId(1)]),
        accounts_per_group: 1,
        projection_cache: None,
    });
    session.state.commit_from(shadow);
    let committed = session
        .state
        .runtime_resting_snapshot
        .as_ref()
        .expect("commit 后快照必须在位（shadow 值移交——不丢弃）");
    assert!(
        committed
            .facts
            .iter()
            .any(|book| book.iter().any(|f| f.order_serial == 9)),
        "移交的是 shadow 期间演进的快照（新值），非旧值"
    );
}

fn fatal(description: &str) -> StepFatal {
    StepFatal::InvariantViolation {
        description: description.to_owned(),
        location: "committable_state_tests".to_owned(),
    }
}

/// 观察真实成功 step 的移交值与实际 Job，不依赖其他实例的累计计数。
/// 裁决 (d)（逐字段 defer_swap）形态：旧状态以完整字段 Job 集离开 commit 关键路径。
/// 原 #23 断言「恰一个完整 CommittableSessionState Job（携带 (tick,cash)）」属被
/// 否决的 replace 形态，随该形态失效（leader 裁决 2026-10-10 登记项）；本版以字段
/// Job 等价覆盖其意图：字段集完整（≥30 Job）、旧状态真实（旧 AccountBook 携带步前
/// 现金）、Arc lease 恰一次释放、drain 后无残留。
/// 覆盖局限（Astra 登记）：Job 在测试线程手动执行（受控 backend），本测试自身
/// 不能证明执行线程在池外——池外专用线程路径由 deferred_drop 测试组的
/// defer_runs_on_dedicated_thread_and_counts（真实 backend）覆盖。
#[test]
#[cfg(all(test, libos_native))]
fn successful_step_transfers_one_complete_old_state_and_releases_it_once() {
    // D5 pin+登记（旧管线专有机制）：defer_swap/Job 计数=旧管线关键
    // 路径的旧状态转移机制（runtime 无对应面——std-thread 所有权
    // 模型无 tick shadow 交换）。等价锚：翻转批 batch1-5 的 tick/
    // 账户/事件对拍承载权威等价；本机制面在 runtime 不存在，非
    // 未迁移缺口。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 719).unwrap();
    let before_tick = session.state.tick;
    let before_cash = session.state.accounts[&AccountId(0)].cash();
    let owners = Arc::strong_count(
        &session
            .state
            .companies
            .legacy()
            .expect("此调用仅用于 Legacy 公司状态")
            .registry,
    );
    let observed = Rc::new(RefCell::new(Vec::new()));
    let evidence = observed.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    deferred_drop::controlled::with_backend(
        sender,
        move |value| {
            evidence.borrow_mut().push((
                value.downcast_ref::<CommittableSessionState>().is_some(),
                value
                    .downcast_ref::<AccountBook>()
                    .map(|old| old[&AccountId(0)].cash()),
            ));
        },
        || session.step().unwrap(),
    );
    let observed = observed.borrow();
    assert!(
        observed.len() >= 29,
        "旧状态必须以完整字段集离开关键路径（当前字段表 32 个 defer_swap；批四删除 PendingNpc），实际 {} 个 Job",
        observed.len()
    );
    assert!(
        observed.iter().all(|(whole, _)| !*whole),
        "裁决 (d)：移交单位是字段 Job，不得出现整状态 Job"
    );
    let old_cash_jobs: Vec<_> = observed.iter().filter_map(|&(_, cash)| cash).collect();
    assert_eq!(
        old_cash_jobs,
        vec![before_cash],
        "恰一个旧 AccountBook Job，且必须携带步前现金"
    );
    assert_eq!(session.state.tick, before_tick + 1);
    assert_eq!(
        Arc::strong_count(
            &session
                .state
                .companies
                .legacy()
                .expect("此调用仅用于 Legacy 公司状态")
                .registry
        ),
        owners + 1,
        "未执行的 company_registry 字段 Job 必须仍持有真实旧状态 Arc"
    );
    let jobs: Vec<_> = receiver.try_iter().collect();
    assert_eq!(jobs.len(), observed.len(), "全部字段 Job 必须成功入队");
    for job in jobs {
        job();
    }
    assert_eq!(
        Arc::strong_count(
            &session
                .state
                .companies
                .legacy()
                .expect("此调用仅用于 Legacy 公司状态")
                .registry
        ),
        owners,
        "旧状态的 Arc lease 必须恰一次释放"
    );
    assert!(matches!(
        receiver.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
}

#[test]
#[cfg(all(test, libos_native))]
fn failed_step_does_not_transfer_authority_to_drop_backend() {
    // D5 pin+登记（旧管线专有机制）：defer_swap/Job 计数=旧管线关键
    // 路径的旧状态转移机制（runtime 无对应面——std-thread 所有权
    // 模型无 tick shadow 交换）。等价锚：翻转批 batch1-5 的 tick/
    // 账户/事件对拍承载权威等价；本机制面在 runtime 不存在，非
    // 未迁移缺口。
    if crate::runtime::step_runtime_enabled() {
        return;
    }
    use std::cell::RefCell;
    use std::rc::Rc;
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 720).unwrap();
    let before = session.business_state_hash().unwrap();
    let revision = session.external_revision();
    session.post_shadow_failure = Some(fatal("controlled post-shadow failure"));
    let attempts = Rc::new(RefCell::new(0));
    let evidence = attempts.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    let result = deferred_drop::controlled::with_backend(
        sender,
        move |_| *evidence.borrow_mut() += 1,
        || session.step(),
    );
    assert!(result.is_err());
    assert_eq!(*attempts.borrow(), 0);
    assert!(matches!(
        receiver.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    assert_eq!(session.business_state_hash().unwrap(), before);
    assert_eq!(session.external_revision(), revision);
    assert!(session.poison.is_some());
}

/// 64 条是 Job 数上限而不是字节上限；用 65 次连续 commit 实测受控 backlog 与 drain。
/// 裁决 (d) 形态：每次 commit 移交一个完整字段 Job 集（K≥30），队列容量语义不变。
/// 原 #23 的「每旧 State 恰一个 Job + State 本体字节记账」断言属被否决的 replace
/// 形态，随该形态失效（leader 裁决 2026-10-10 登记项）；字节证据改为最重字段
/// （npc_order_lifecycles，4096 条/次）容量记账 + 全字段 Job 计数。
/// 覆盖局限（Astra 登记）：Job 在测试线程手动 drain，本测试自身不能证明执行
/// 线程在池外——同上，由真实 backend 的专用线程测试覆盖。
#[test]
#[cfg(all(test, libos_native))]
fn complete_state_backlog_is_bounded_and_full_queue_releases_inline() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 721).unwrap();
    session.state.npc_order_lifecycles = (0..4096)
        .map(|id| NpcOrderLifecycle {
            account: AccountId(1),
            code: StockId(0),
            order_id: OrderId(id),
            placed_market_minute: 0,
            expires_market_minute: 100,
        })
        .collect();
    let baseline_owners = Arc::strong_count(
        &session
            .state
            .companies
            .legacy()
            .expect("此调用仅用于 Legacy 公司状态")
            .registry,
    );
    let observed_jobs = Rc::new(RefCell::new(0_usize));
    let counter = observed_jobs.clone();
    let lifecycle_bytes = Rc::new(RefCell::new(Vec::<usize>::new()));
    let lifecycles = lifecycle_bytes.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    deferred_drop::controlled::with_backend(
        sender,
        move |value| {
            *counter.borrow_mut() += 1;
            if let Some(old) = value.downcast_ref::<Vec<NpcOrderLifecycle>>() {
                lifecycles
                    .borrow_mut()
                    .push(old.capacity() * std::mem::size_of::<NpcOrderLifecycle>());
            }
        },
        || {
            for _ in 0..65 {
                let shadow = session.clone_for_tick_shadow().unwrap();
                session.commit_tick_shadow(shadow);
            }
        },
    );
    let total = *observed_jobs.borrow();
    assert_eq!(total % 65, 0, "每次 commit 的字段 Job 数必须一致");
    let per_commit = total / 65;
    assert!(
        per_commit >= 29,
        "每次 commit 必须移交完整字段集（≥29 Job；字段表 32——批四删除 PendingNpc），实际 {per_commit}"
    );
    assert_eq!(
        lifecycle_bytes.borrow().len(),
        65,
        "65 次 commit 每次恰一个 lifecycle 字段 Job"
    );
    assert!(
        lifecycle_bytes
            .borrow()
            .iter()
            .all(|&bytes| bytes >= 4096 * std::mem::size_of::<NpcOrderLifecycle>()),
        "旧 lifecycle 容器必须完整移交（4096 条容量）"
    );
    let jobs: Vec<_> = receiver.try_iter().collect();
    assert_eq!(
        jobs.len(),
        64,
        "积压上界=队列容量：65×{per_commit} 个 Job 中只有 64 个留在队列"
    );
    let enqueued = jobs.len();
    let inline_released = total - enqueued;
    assert!(inline_released >= 1, "满队列后其余 Job 必须就地释放");
    let before_drain = Arc::strong_count(
        &session
            .state
            .companies
            .legacy()
            .expect("此调用仅用于 Legacy 公司状态")
            .registry,
    );
    assert!(
        before_drain > baseline_owners && before_drain <= baseline_owners + 64,
        "未析构旧 Arc 有界（≤队列容量 64）且非空"
    );
    // Astra 小修 a)：65 次尝试的 lifecycle 容量总计是"移交总量"而非"队列保留量"
    // （受控队列只持有最先入队的 64 个字段 Job，其中含 ~2 份 lifecycle Job）。
    let lifecycle_transferred_bytes_total: usize = lifecycle_bytes.borrow().iter().sum();
    let drain_start = std::time::Instant::now();
    for job in jobs {
        job();
    }
    let drain_ns = drain_start.elapsed().as_nanos();
    assert_eq!(
        Arc::strong_count(
            &session
                .state
                .companies
                .legacy()
                .expect("此调用仅用于 Legacy 公司状态")
                .registry
        ),
        baseline_owners,
        "drain 后旧状态必须完全析构，无残留"
    );
    println!(
        "{}",
        serde_json::json!({"commits":65,"jobs_per_commit":per_commit,"attempted_jobs":total,"enqueued":enqueued,"inline":inline_released,"pending_before_drain":enqueued,"pending_after_drain":0,"lifecycle_transferred_bytes_total":lifecycle_transferred_bytes_total,"transferred_bytes_scope":"65 次 lifecycle 尝试容量总计（非队列保留量：队列仅持最先入队的 64 个字段 Job，含 ~2 份 lifecycle）","drain_ns":drain_ns})
    );
}

/// 修复1（Luna：CommitField 生产路径可达性）+ 修复2升级（Astra：字段集合级
/// 完整性，取代纯计数绊线）。走真实 commit_from→defer_swap 路径断言：
/// ①JobKind 分类为 CommitField 且计数 == COMMIT_FIELD_EXPECTED 全集大小；
/// ②per-FieldId 计数的**集合相等**：一次 commit 的观测字段多重集恰为期望全集
/// 每项一次——任何单字段 defer_swap→直接赋值的回退（反例：把 markets 改回
/// `self.markets = markets;`，重容器回 commit 路径同步析构）必然红：Markets
/// 的 per-FieldId 增量为 0 ≠ 1；纯计数绊线可被"删一个+换一个"绕过，集合
/// 相等不能（被删字段的计数缺失即红）。给结构体加字段而不更新
/// COMMIT_FIELD_EXPECTED 同样红（新字段观测到、期望集没有）。红绿反例
/// 证据见 logs/red-green-astra-counterexample-{red,green}.log。
/// ③CommitState 增量必须为 0（裁决 (d)：逐字段形态不存在整状态移交）。
/// 期望集随 cfg 条件化，与 commit_from 的条件 swap 对齐。已知盲区见 FieldId
/// 注释 b/c：自报标签可被错标绕过、绕过 defer_swap 的直接赋值新字段不被拦。
/// native 的 step() 缺省走 runtime 原地安装，不经过 commit_from；这里使用
/// 仍受支持的 step_with_commit_evidence() 真实事务入口，覆盖
/// PreparedCandidateCommit→commit_tick_shadow→commit_from→defer_swap。
/// 运行口径：本测试读全局 METRICS 的 snapshot（ledger 派生 by_kind），
/// 必须以独立过滤运行（cargo test -p engine --lib --features
/// verification-harness verify_metrics_classifies）：同模块的
/// producer_registration_pairs_and_underflow_exit_faults_explicitly 会按
/// 预期语义对全局台账落 sticky fault（code=5，加固冻结 limits 登记项），
/// 同进程并发/先后运行都会使 snapshot 永久 Err，与本测试的正确性无关。
#[test]
#[cfg(all(test, feature = "verification-harness", libos_native))]
fn verify_metrics_classifies_real_defer_swap_fields_as_commit_field() {
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 723).unwrap();
    let before = verify_metrics::snapshot().expect("计量台账一致");
    let before_tick = session.tick();
    session.step_with_commit_evidence().unwrap();
    let after = verify_metrics::snapshot().expect("计量台账一致");
    assert_eq!(session.tick(), before_tick + 1, "真实事务必须提交一个 tick");
    assert_eq!(
        after.commit_from_calls - before.commit_from_calls,
        1,
        "真实事务必须恰好执行一次 commit_from"
    );
    let classified = after.by_kind[JobKind::CommitField as usize].registered
        - before.by_kind[JobKind::CommitField as usize].registered;
    assert_eq!(
        classified,
        COMMIT_FIELD_EXPECTED.len() as u64,
        "修复1：真实 defer_swap 路径必须全部计量为 CommitField"
    );
    let whole_states = after.by_kind[JobKind::CommitState as usize].registered
        - before.by_kind[JobKind::CommitState as usize].registered;
    assert_eq!(whole_states, 0, "裁决 (d)：不得出现整状态 Job");
    for expected in COMMIT_FIELD_EXPECTED {
        let delta = after.by_field[expected as usize] - before.by_field[expected as usize];
        assert_eq!(
            delta, 1,
            "修复2升级：字段 {expected:?} 的移交计数必须恰为 1（集合级完整性绊线）"
        );
    }
}

#[test]
fn shadow_keeps_the_complete_save_projection_and_resets_facade_hooks() {
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 717).unwrap();
    session
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code: StockId(0),
                id: OrderId(101),
            },
        )
        .unwrap();
    let expected = serde_json::to_value(session.save().unwrap()).unwrap();
    session.poison = Some(fatal("authority poison"));
    session.injected_failure = Some(fatal("authority injection"));
    session.post_shadow_failure = Some(fatal("authority post-shadow"));

    let shadow = session.clone_for_tick_shadow().unwrap();

    assert_eq!(
        serde_json::to_value(shadow.save().unwrap()).unwrap(),
        expected
    );
    assert_eq!(shadow.poison, None);
    assert_eq!(shadow.injected_failure, None);
    assert_eq!(shadow.post_shadow_failure, None);
    assert_eq!(session.state.pending_player.len(), 1);
    assert_eq!(session.poison, Some(fatal("authority poison")));
}

#[test]
fn state_commit_installs_candidate_facts_and_keeps_authority_hooks() {
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 718).unwrap();
    session.shared_ingress();
    session
        .revision
        .store(17, std::sync::atomic::Ordering::Relaxed);
    let original_allocation = session.fresh_initial_allocation;
    let mut shadow = session.clone_for_tick_shadow().unwrap();
    shadow
        .revision
        .store(99, std::sync::atomic::Ordering::Relaxed);
    shadow.fresh_initial_allocation = !original_allocation;
    shadow
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code: StockId(0),
                id: OrderId(102),
            },
        )
        .unwrap();
    shadow.state.rng.next_u64();
    shadow
        .state
        .last_retail_order_events
        .push(RetailOrderDiagnosticEvent::Canceled {
            account: AccountId(1),
            code: StockId(0),
            order_id: OrderId(103),
            remaining_qty: 100,
        });
    let expected = serde_json::to_value(shadow.save().unwrap()).unwrap();
    let expected_rng = shadow.state.rng.state;
    session.poison = Some(fatal("preserved poison"));
    session.injected_failure = Some(fatal("preserved injection"));
    session.post_shadow_failure = Some(fatal("preserved post-shadow"));

    session.commit_tick_shadow(shadow);

    // ingress 的具体 fork/cutoff/receipt 不重不丢由 shared_ingress 的真实输入
    // 测试验证；这里只断言外层 authority 的 revision/生命周期/故障钩子未被替换。
    assert_eq!(session.external_revision(), 17);
    assert_eq!(session.fresh_initial_allocation, original_allocation);
    assert_eq!(session.poison, Some(fatal("preserved poison")));
    assert_eq!(session.injected_failure, Some(fatal("preserved injection")));
    assert_eq!(
        session.post_shadow_failure,
        Some(fatal("preserved post-shadow"))
    );
    assert_eq!(session.state.rng.state, expected_rng);
    assert_eq!(session.state.last_retail_order_events.len(), 1);
    session.poison = None;
    assert_eq!(
        serde_json::to_value(session.save().unwrap()).unwrap(),
        expected
    );
}

/// 后台创建失败是性能退化，不是交易提交失败：真实 step 成功、authority 安装完整。
#[test]
#[cfg(all(test, libos_native))]
fn real_step_commits_successfully_when_drop_thread_cannot_spawn() {
    let mut session =
        GameSession::new(npc_working_quote_tests::retail_quote_setup(), 720).unwrap();
    let before_tick = session.tick();
    let before_cash = session.state.accounts[&AccountId(0)].cash();
    let (result, degradation) =
        deferred_drop::controlled::with_failed_backend(Some(11), || session.step());
    assert!(result.is_ok(), "defer 退化不能把已提交 tick 变成失败");
    assert_eq!(session.tick(), before_tick + 1);
    assert_eq!(session.state.accounts[&AccountId(0)].cash(), before_cash);
    assert!(session.poison.is_none());
    assert_eq!(
        degradation,
        Some(DeferredDropDegradation::SpawnFailed { os_errno: Some(11) })
    );
}
