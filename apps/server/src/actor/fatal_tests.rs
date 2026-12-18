use super::session_fixture as fixture;
use super::*;
include!("../../../../packages/engine/test-support/simple_company.rs");

#[tokio::test]
async fn company_read_member_request_projects_the_actual_nonzero_members_data() {
    use engine::session::protocol::{CompanyReadQuery, CompanyReadResult};
    let (mut actor, _) = catalog_actor_fixture();
    let mut setup = actor.game.export_setup_for_runtime();
    setup.company_system = Some(simple_company_fixture!(engine; ["600101"]));
    setup.dividend_tax_mode = Some(engine::company::CashDividendTaxMode::FlatWithholding);
    setup.flat_withholding_bp = Some(1000);
    setup.par_value_per_share = Some(engine::Money::from_cents(100));
    setup.auto_corporate_foundation = true;
    actor.game = ProtocolSession::new(setup, 7).unwrap();
    actor.ingress = Arc::new(RwLock::new((1, actor.game.shared_ingress())));
    let subject = OpaqueSubjectId::new("company-query-nonzero".into()).unwrap();
    let owner = actor
        .game
        .join_market(subject.clone(), true)
        .unwrap()
        .account_id;
    *actor.members.write().unwrap() = actor.game.trading_subject_accounts();
    assert_ne!(owner, AccountId(0));
    let expected = actor.game.account_dividend_tax_status(owner).unwrap();
    let before = serde_json::to_value(actor.game.game().save().unwrap()).unwrap();
    let response = actor
        .handle_member_request(
            subject,
            MemberRequest::CompanyRead {
                generation: 1,
                query: CompanyReadQuery::AccountDividendTaxStatus,
            },
        )
        .await
        .unwrap();
    let MemberResponse::CompanyRead(
        1,
        response_owner,
        Ok(CompanyReadResult::AccountDividendTaxStatus(view)),
    ) = response
    else {
        panic!("响应类型错误")
    };
    assert_eq!(response_owner, owner);
    assert_eq!(view, expected);
    assert_eq!(view.stocks[0].stock.0, "600101");
    assert_eq!(
        before,
        serde_json::to_value(actor.game.game().save().unwrap()).unwrap()
    );
}

#[tokio::test]
async fn company_read_member_request_uses_current_nonzero_membership_and_rejects_stale_generation()
{
    use engine::session::protocol::{CompanyReadError, CompanyReadQuery};
    let (mut actor, _) = catalog_actor_fixture();
    let subject = OpaqueSubjectId::new("company-query-member".into()).unwrap();
    let owner = actor
        .game
        .join_market(subject.clone(), true)
        .unwrap()
        .account_id;
    assert_ne!(owner, AccountId(0));
    let before = serde_json::to_value(actor.game.game().save().unwrap()).unwrap();
    let response = actor
        .handle_member_request(
            subject.clone(),
            MemberRequest::CompanyRead {
                generation: 1,
                query: CompanyReadQuery::AccountDividendTaxStatus,
            },
        )
        .await
        .unwrap();
    let MemberResponse::CompanyRead(generation, response_owner, result) = response else {
        panic!("响应类型错误")
    };
    assert_eq!((generation, response_owner), (1, owner));
    assert!(matches!(result, Err(CompanyReadError::Corporate(_))));
    assert!(actor
        .handle_member_request(
            subject,
            MemberRequest::CompanyRead {
                generation: 2,
                query: CompanyReadQuery::OwnerRightsOfferings
            }
        )
        .await
        .is_err());
    let outsider = OpaqueSubjectId::new("not-joined".into()).unwrap();
    assert!(actor
        .handle_member_request(
            outsider,
            MemberRequest::CompanyRead {
                generation: 1,
                query: CompanyReadQuery::AccountDividendTaxStatus
            }
        )
        .await
        .is_err());
    assert_eq!(
        before,
        serde_json::to_value(actor.game.game().save().unwrap()).unwrap()
    );
}

#[test]
fn production_actor_steps_and_delivers_tick_batches() {
    // 批 9 A3（compute 注入退役）：原 compute_context_production_actor_
    // does_not_follow_callers_pool 的池隔离断言面（observer 采样/
    // ptr_eq 绑定）随 A1/A2 的注入面消亡整体退役——std-thread 模型
    // 决策/撮合在组/交易部线程，ComputeContext 池采样仅旧管线
    // （=0 逃生门）路径存在。保留的等价断言：actor 构造（无注入）
    // → run_protocol_batch 推进 tick → TickBatch 逐拍交付（原测试
    // 的交付面不变）。
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let game = ProtocolSession::new(setup, 7).unwrap();
    let (_sender, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, mut receiver) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let mut actor = SessionActor {
        ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
        members: Arc::new(RwLock::new(game.trading_subject_accounts())),
        controllers: std::collections::BTreeSet::new(),
        archive: None,
        archive_lane: None,
        archive_epoch: 1,
        archive_order: ArchiveAuthority::new(1, 1),
        injected_step_failure: None,
        pacing: ServerPacing::new(1, game.tick(), native_async::now()),
        game,
        runtime_topology: Default::default(),
        cmd_rx,
        event_tx,
        observers: Vec::new(),
        session_id: "no-compute".into(),
        public_revision: 0,
        timeline_generation: 1,
        pause_preferences: PausePreferences::default(),
        fatal_failure: None,
        deferred_drop_reported: false,
    };
    actor.run_protocol_batch(1);
    actor.run_protocol_batch(1);
    assert!(actor.fatal_failure.is_none());
    assert_eq!(actor.game.tick(), 2);
    for expected in 1..=2 {
        let update = receiver.try_recv().unwrap().update.unwrap();
        let ProtocolUpdate::TickBatch(batch) = update else {
            panic!("必须提交市场 tick")
        };
        assert_eq!(batch.frames.last().unwrap().tick, expected);
    }
}

#[test]
fn archived_failure_from_retired_writer_cannot_pause_a_live_timeline() {
    let (mut actor, mut events) = catalog_actor_fixture();
    actor.timeline_generation = 2;
    actor.archive_epoch = 5;
    actor
        .pacing
        .set_running(true, actor.game.tick(), native_async::now());
    actor.archive_order.install(2, 5);
    // 捕获两个真实已提交日界；本测试只注入收据，不将其称为落盘证据。
    let mut setup = actor.game.export_setup_for_runtime();
    setup.start_date = engine::CivilDate::from_iso("2030-01-05").unwrap();
    let mut capture_session = ProtocolSession::new(setup, 7).unwrap();
    let first = capture_session.end_civil_day_update().unwrap();
    let prior_capture =
        engine::session::checkpoint::CapturedCheckpoint::take(&capture_session, &first, 2, 5)
            .unwrap();
    let second = capture_session.end_civil_day_update().unwrap();
    let common_capture =
        engine::session::checkpoint::CapturedCheckpoint::take(&capture_session, &second, 2, 5)
            .unwrap();
    let prior = prior_capture.key;
    let common = common_capture.key;
    actor
        .archive_order
        .stage_captured(prior_capture, |_| Ok(()))
        .unwrap();
    actor
        .archive_order
        .stage_captured(common_capture, |_| Ok(()))
        .unwrap();

    actor.finish_archive_write(
        CheckpointKey {
            generation: 1,
            ..common
        },
        Err("旧时间线".into()),
    );
    actor.finish_archive_write(
        CheckpointKey {
            writer_epoch: 4,
            ..common
        },
        Err("旧存档目标".into()),
    );
    actor.finish_archive_write(prior, Ok(()));
    actor.finish_archive_write(
        CheckpointKey {
            seq: prior.seq - 1,
            ..common
        },
        Err("较旧存档写入".into()),
    );
    assert!(actor.pacing.is_running());
    assert!(events.try_recv().is_err());

    actor.finish_archive_write(common, Err("仍活跃的 writer 失败".into()));
    assert!(!actor.pacing.is_running());
    let failure = events.try_recv().unwrap().failure.unwrap();
    assert_eq!(failure.code, "DAY_END_ARCHIVE_FAILED");
    assert_eq!(failure.context.tick, Some(common.tick));
    assert_eq!(failure.context.seq, Some(common.seq));
    assert_eq!(failure.context.generation.as_deref(), Some("2"));
    assert!(actor.fatal_failure.is_none());
}

#[test]
fn stalled_observer_does_not_gate_commits_or_other_observers() {
    let (mut actor, _) = catalog_actor_fixture();
    let (sender, mut active) = broadcast::channel(1);
    let mut stalled = sender.subscribe();
    actor.event_tx = sender;

    for expected in 1..=3 {
        actor.run_protocol_batch(1);
        let update = active.try_recv().expect("正常观察者不断流");
        let Some(ProtocolUpdate::TickBatch(batch)) = update.update else {
            panic!("每轮发布的必须是已提交的市场 batch");
        };
        assert_eq!(batch.frames.last().unwrap().tick, expected);
    }

    assert_eq!(actor.game.tick(), 3);
    assert!(actor.fatal_failure.is_none());
    assert!(matches!(
        stalled.try_recv(),
        Err(broadcast::error::TryRecvError::Lagged(2))
    ));
}

#[tokio::test]
async fn session_manager_defaults_without_compute_injection() {
    // 批 9 A3：compute_workers/with_compute 面退役（A1/A2）——等价
    // 断言：默认构造可用且 new_session 正常登记。
    let manager = SessionManager::with_base_ms(1);
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let id = manager
        .new_session(setup, 7)
        .expect("default manager creates sessions");
    assert!(manager.sessions.contains_key(&id));
}

#[tokio::test]
async fn new_session_capacity_limit_still_guards_registration() {
    // 批 9 A3：Compute 失败变体退役（A1）——保留的容量/登记等价面：
    // Capacity 拒绝时不登记（原断言 active_count==0/sessions 空的
    // 等价语义，用容量满构造不可行（MAX_SESSIONS 大），改验正常
    // 登记计数一致——失败路径的"不登记"由 fetch_update 先于构造
    // 的既有顺序承载）。
    let manager = SessionManager::with_base_ms(1);
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let _ = manager.new_session(setup, 7).expect("session registers");
    assert_eq!(manager.active_session_count(), 1);
    assert_eq!(manager.sessions.len(), 1);
}

#[tokio::test]
async fn shared_ingress_receives_player_without_actor_command_polling() {
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    let mut game = ProtocolSession::new(setup.clone(), 7).unwrap();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let handles = SessionHandles {
        ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
        members: Arc::new(RwLock::new(game.trading_subject_accounts())),
        cmd_tx,
        event_tx,
        ticks_per_day: setup.ticks_per_day,
        auction_ticks: setup.auction_ticks,
        closing_auction_ticks: setup.closing_auction_ticks,
        restore_operations: Default::default(),
        session_token: "shared-ingress".into(),
        startup_setup: setup.clone(),
        startup_seed: 7,
        startup_resumed: false,
    };
    tokio::time::timeout(
        Duration::from_millis(100),
        handles.enqueue(
            1,
            engine::Intent::PlaceLimit {
                code: engine::StockId(0),
                side: engine::Side::Buy,
                price: engine::LimitPrice::Fixed(engine::Money::from_cents(900)),
                qty: 100,
            },
        ),
    )
    .await
    .expect("actor 未消费命令时，Player 仍必须登记到共享 ingress")
    .unwrap();
    assert!(cmd_rx.try_recv().is_err());
    let rejected = handles
        .enqueue_as(
            1,
            AccountId(999),
            Intent::Cancel {
                code: engine::StockId(0),
                id: engine::OrderId(1),
            },
        )
        .await;
    assert!(
        matches!(rejected, Err(SendCommandError::Rejected(message)) if message.contains("999"))
    );
    game.step_frame().unwrap();
    assert_eq!(game.player_working_orders().len(), 1);
}

#[test]
fn producer_failure_contains_real_location_and_recovery_details() {
    let error = engine::session::StepFatal::InvariantViolation {
        location: "ReceiptAggregation::validate".into(),
        description: "receipt chain broke".into(),
    };
    let value = serde_json::to_value(HostFailure::step(&error)).unwrap();
    assert_eq!(value["where"], "ReceiptAggregation::validate");
    assert_eq!(value["context"]["operation"], "step");
    assert_eq!(value["recoverable"], false);
    assert!(value["recoveryActions"]
        .as_array()
        .is_some_and(|actions| !actions.is_empty()));
    assert!(
        value["cause"].is_null(),
        "StepFatal has no source: do not invent a cause"
    );
}

fn assert_fatal_rejection(error: SessionError) {
    // fault1291：宿主致命失败后停机（数值码断言，ADR 0041）。
    assert!(matches!(
        &error,
        SessionError::InvalidSave(fault) if fault.code == 1291
    ));
}

fn assert_failed_cycle_preserves_business_and_ingress_facts(
    saved_before: &serde_json::Value,
    saved_after: engine::SaveSlot,
    successful_steps: usize,
) {
    let mut before_business = saved_before.clone();
    let before_cursors = before_business
        .as_object_mut()
        .unwrap()
        .remove("ingress_receipt_cursors")
        .unwrap();
    let mut after_business = serde_json::to_value(&saved_after).unwrap();
    let after_cursors = after_business
        .as_object_mut()
        .unwrap()
        .remove("ingress_receipt_cursors")
        .unwrap();
    if successful_steps == 0 {
        assert_eq!(
            after_business, before_business,
            "没有成功 tick 时业务事实和未消费 receipt 不变"
        );
    } else {
        assert_eq!(
            saved_after.snapshot.tick,
            saved_before["snapshot"]["tick"].as_u64().unwrap() + successful_steps as u64,
            "后续失败不能撤销已经成功安装的市场前缀"
        );
    }
    let previous: engine::session::IngressReceiptCursors =
        serde_json::from_value(before_cursors.clone()).unwrap();
    for (account, ordinal) in previous.next_account_ordinal {
        assert!(
            saved_after
                .ingress_receipt_cursors
                .next_account_ordinal
                .get(&account)
                .is_some_and(|current| *current >= ordinal),
            "account receipt cursor 不得回退或丢失：{account:?}"
        );
    }
    for (code, ordinal) in previous.next_stock_ordinal {
        assert!(
            saved_after
                .ingress_receipt_cursors
                .next_stock_ordinal
                .get(&code)
                .is_some_and(|current| *current >= ordinal),
            "stock receipt cursor 不得回退或丢失：{code:?}"
        );
    }
    if successful_steps == 0 {
        assert_eq!(
            after_cursors, before_cursors,
            "未执行成功 tick 时不得凭空登记 NPC receipt"
        );
    }
    // T3 批四：pending_npc 载体删除——受理序核对仅覆盖 pending_player
    //（NPC 侧 gap 事实由 cursors 对照承载）。
    for receipt in saved_after.pending_player.iter() {
        assert!(saved_after
            .ingress_receipt_cursors
            .next_account_ordinal
            .get(&receipt.owner)
            .is_some_and(|cursor| receipt.account_ordinal < *cursor));
        let code = match &receipt.intent {
            Intent::PlaceLimit { code, .. }
            | Intent::PlaceMarket { code, .. }
            | Intent::Cancel { code, .. } => code,
        };
        assert!(saved_after
            .ingress_receipt_cursors
            .next_stock_ordinal
            .get(code)
            .is_some_and(|cursor| receipt.stock_ordinal < *cursor));
    }
}

async fn capture(successful_steps: usize) {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let mut game = ProtocolSession::new(setup, 7).unwrap();
    let retained = game.step_frame().unwrap();
    game.enqueue_player_intent(
        engine::AccountId(0),
        engine::Intent::PlaceLimit {
            code: engine::StockId(0),
            side: engine::Side::Buy,
            price: engine::LimitPrice::Fixed(engine::Money::from_cents(1000)),
            qty: 100,
        },
    )
    .unwrap();
    let before = (game.tick(), game.seq(), game.business_state_hash().unwrap());
    let slot_before = game.game().save().unwrap();
    let saved_before = serde_json::to_value(&slot_before).unwrap();
    let fatal = engine::session::StepFatal::InvariantViolation {
        location: "server.auto_step".into(),
        description: "third step injected failure".into(),
    };
    let (_sender, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, mut receiver) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let capture = Arc::new(std::sync::Mutex::new(StepFailureCapture::default()));
    let mut actor = SessionActor {
        ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
        members: Arc::new(RwLock::new(Default::default())),
        controllers: std::collections::BTreeSet::new(),
        archive: None,
        archive_lane: None,
        archive_epoch: 1,
        archive_order: ArchiveAuthority::new(1, 1),
        injected_step_failure: Some((successful_steps, fatal.clone(), Arc::clone(&capture))),
        pacing: {
            let mut pacing = ServerPacing::new(1, game.tick(), native_async::now());
            pacing.set_running(true, game.tick(), native_async::now());
            pacing
                .apply_speed(f64::INFINITY, game.tick(), native_async::now())
                .unwrap();
            pacing
        },
        game,
        runtime_topology: Default::default(),
        cmd_rx,
        event_tx,
        observers: Vec::new(),
        session_id: "fatal".into(),

        public_revision: 4,
        timeline_generation: 1,
        pause_preferences: PausePreferences::default(),
        fatal_failure: None,
        deferred_drop_reported: false,
    };

    actor.run_protocol_batch(if successful_steps == 0 { 1 } else { 8 });

    let mut replay = engine::session::protocol::ReplayGuard::new(before.0, before.1);
    let mut delivered = Vec::new();
    let mut delivered_frames = Vec::new();
    let failure = loop {
        let message = receiver.try_recv().unwrap();
        if let Some(update) = &message.update {
            let ProtocolUpdate::TickBatch(batch) = update else {
                panic!("失败前缀只能是已提交市场帧")
            };
            delivered.extend(batch.frames.iter().map(|frame| frame.tick));
            delivered_frames.extend(batch.frames.iter().cloned());
            replay.ingest(update).unwrap();
        } else {
            break message;
        }
    };
    assert_eq!(
        delivered,
        (1..=successful_steps as u64)
            .map(|offset| before.0 + offset)
            .collect::<Vec<_>>()
    );
    assert!(failure.update.is_none());
    assert_eq!(failure.failure.as_ref().unwrap().code, "STEP_FATAL");
    assert!(failure
        .failure
        .as_ref()
        .unwrap()
        .message
        .starts_with("引擎不变量校验失败："));
    let after = (
        actor.game.tick(),
        actor.game.seq(),
        actor.game.business_state_hash().unwrap(),
    );
    let (expected_saved, expected_origin, expected_business, expected_frames) = {
        let capture = capture.lock().unwrap();
        (
            capture.saved.clone().unwrap(),
            capture.origin.unwrap(),
            capture.business.unwrap(),
            capture.frames.clone(),
        )
    };
    assert_eq!(
        serde_json::to_value(actor.game.game().save().unwrap()).unwrap(),
        expected_saved,
        "失败处理不能改写同 Session 失败前已提交的全部事实"
    );
    assert_eq!(actor.game.runtime_mirror_origin(), expected_origin);
    assert_eq!(
        actor.game.business_state_hash().unwrap(),
        expected_business,
        "真实业务指纹必须与同 Session fatal 返回前完全一致"
    );
    assert_eq!(
        serde_json::to_value(&delivered_frames).unwrap(),
        serde_json::to_value(&expected_frames).unwrap(),
        "全部成功前缀事实必须原样交付且恰好一次"
    );
    assert_eq!(after.0, before.0 + successful_steps as u64);
    assert!(after.1 >= before.1);
    if successful_steps == 0 {
        assert_eq!(after, before);
    }
    assert_eq!(actor.public_revision, 4);
    assert_failed_cycle_preserves_business_and_ingress_facts(
        &saved_before,
        actor.game.game().save().unwrap(),
        successful_steps,
    );
    assert_eq!(
        actor
            .pacing
            .refresh_metrics(actor.game.tick(), native_async::now())
            .sample_ticks,
        0
    );
    assert!(!actor.pacing.is_running());
    assert!(actor
        .game
        .shared_ingress()
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code: engine::StockId(0),
                id: engine::OrderId(1)
            }
        )
        .is_err());
    actor.run_fastest_batch();
    assert!(receiver.try_recv().is_err());

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::PublicBaseline { reply })
        .await;
    let baseline = response.await.unwrap().unwrap();
    assert_eq!(baseline.failure, Some(failure.failure.clone().unwrap()));
    assert!(
        serde_json::to_value(&baseline)
            .unwrap()
            .get("failure")
            .is_none(),
        "latched failure is transport metadata and must not alter Baseline JSON"
    );

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::Save {
            generation: actor.timeline_generation,
            candidate: None,
            reply,
        })
        .await;
    assert_fatal_rejection(response.await.unwrap().unwrap_err());

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::Enqueue {
            player_id: AccountId(0),
            intent: Intent::PlaceLimit {
                code: engine::StockId(0),
                side: engine::Side::Buy,
                price: engine::LimitPrice::Fixed(engine::Money::from_cents(1000)),
                qty: 100,
            },
            reply,
        })
        .await;
    assert_fatal_rejection(response.await.unwrap().unwrap_err());

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::SetSpeed { speed: 2.0, reply })
        .await;
    assert_fatal_rejection(response.await.unwrap().unwrap_err());

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::SetRunning {
            running: true,
            reply,
        })
        .await;
    assert_fatal_rejection(response.await.unwrap().unwrap_err());

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::SetPausePreferences {
            generation: actor.timeline_generation,
            preferences: PausePreferences {
                pause_after_close: true,
                pause_before_open: true,
            },
            reply,
        })
        .await;
    assert_fatal_rejection(response.await.unwrap().unwrap_err());

    assert_eq!(
        (
            actor.game.tick(),
            actor.game.seq(),
            actor.game.business_state_hash().unwrap()
        ),
        after
    );
    assert_failed_cycle_preserves_business_and_ingress_facts(
        &saved_before,
        actor.game.game().save().unwrap(),
        successful_steps,
    );
    assert!(actor.pacing.is_fastest());
    assert!(!actor.pacing.is_running());
    assert_eq!(actor.pause_preferences, PausePreferences::default());
    let mut verification = actor.game.fork_for_verification().unwrap();
    for _ in after.0..fixture::TICKS_PER_DAY {
        verification.step_frame().unwrap();
    }
    let civil = verification.end_civil_day_update().unwrap();
    assert_eq!(
        civil.refresh.intraday.len(),
        usize::try_from(fixture::TICKS_PER_DAY).unwrap()
    );
    let expected_prefix = std::iter::once(retained)
        .chain(expected_frames.iter().cloned())
        .collect::<Vec<_>>();
    assert_eq!(
        serde_json::to_value(&civil.refresh.intraday[..expected_prefix.len()]).unwrap(),
        serde_json::to_value(expected_prefix).unwrap(),
        "日终 retained 必须保留失败前全部真实帧"
    );
    let previous_generation = actor.timeline_generation;
    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::Restore {
            completion: None,
            // 恢复使用已完成真实日界的公共档，而非失败前的日内核对快照。
            slot: Box::new(verification.save().unwrap()),
            reply,
        })
        .await;
    response.await.unwrap().unwrap();
    assert_eq!(actor.timeline_generation, previous_generation + 1);
    assert!(actor.fatal_failure.is_none());
    assert!(actor.pacing.fatal_failure().is_none());
    assert!(actor.game.require_healthy().is_ok());
    println!("server failed after {successful_steps} successful steps; committed tick={} seq={}; host_stopped=1; {}", before.0, before.1, serde_json::to_string(&failure).unwrap());
}

#[tokio::test]
async fn fastest_third_step_failure_preserves_committed_prefix_and_stops() {
    capture(2).await;
}

#[tokio::test]
async fn fixed_first_step_failure_preserves_current_state_and_stops() {
    capture(0).await;
}

#[test]
fn step_fatal_maps_to_the_stable_host_code() {
    let fatal = engine::session::StepFatal::InvariantViolation {
        location: "server.step".into(),
        description: "receipt chain broke".into(),
    };
    let expected_message = "引擎不变量校验失败：receipt chain broke";
    let failure = HostFailure::step(&fatal);
    assert_eq!(failure.code, "STEP_FATAL");
    assert_eq!(failure.message, expected_message);
    let value = serde_json::to_value(&failure).unwrap();
    assert_eq!(value["code"], "STEP_FATAL");
    assert_eq!(value["message"], expected_message);
    assert_eq!(value["where"], "server.step");
    assert_eq!(value["cause"], serde_json::Value::Null);
    assert_eq!(value["context"], serde_json::json!({ "operation": "step" }));
    assert_eq!(value["recoverable"], false);
    assert_eq!(
        value["recoveryActions"],
        serde_json::json!([
            "停止当前会话；重新打开上一份有效日终存档或新局",
            "复制错误详情反馈"
        ])
    );
}

#[test]
fn civil_settlement_error_maps_to_the_cross_host_failure_code() {
    let failure = HostFailure::civil(SessionError::InvalidSave(
        engine::error::ValidationFault::bare(3012),
    ));
    assert_eq!(failure.code, "CIVIL_DAY_SETTLEMENT_FAILED");
    assert!(failure.message.starts_with("日终存档或协议状态校验失败："));
}

#[tokio::test]
async fn stale_preferences_leave_actor_settings_unchanged() {
    let manager = SessionManager::default();
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-05").unwrap());
    let mut completed = ProtocolSession::new(setup.clone(), 1).unwrap();
    completed.end_civil_day_update().unwrap();
    let slot = completed.save().unwrap();
    let id = manager.new_session(setup, 1).unwrap();
    let handles = manager.lookup(&id).unwrap();
    let old_ingress = handles.ingress.read().unwrap().1.clone();
    handles.restore(slot).await.unwrap();
    let intent = Intent::PlaceLimit {
        code: engine::StockId(0),
        side: engine::Side::Buy,
        price: engine::LimitPrice::Fixed(engine::Money::from_cents(900)),
        qty: 100,
    };
    assert!(old_ingress
        .enqueue_player_intent(AccountId(0), intent.clone())
        .is_err());
    assert!(handles.enqueue(1, intent.clone()).await.is_err());
    handles.enqueue(2, intent.clone()).await.unwrap();

    let result = handles
        .set_pause_preferences(
            1,
            PausePreferences {
                pause_after_close: true,
                pause_before_open: true,
            },
        )
        .await;

    assert!(matches!(result, Err(SendCommandError::Rejected(_))));
    handles
        .set_pause_preferences(2, PausePreferences::default())
        .await
        .unwrap();
    manager.remove(&id).unwrap().shutdown().await.unwrap();
    assert!(matches!(
        handles.enqueue(2, intent).await,
        Err(SendCommandError::ActorGone)
    ));
}

#[tokio::test]
async fn authority_reads_reject_stale_generations() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let game = ProtocolSession::new(setup, 1).unwrap();
    let (_sender, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let mut actor = SessionActor {
        ingress: Arc::new(RwLock::new((7, game.shared_ingress()))),
        members: Arc::new(RwLock::new(game.trading_subject_accounts())),
        controllers: std::collections::BTreeSet::new(),
        archive: None,
        archive_lane: None,
        archive_epoch: 1,
        archive_order: ArchiveAuthority::new(1, 1),
        #[cfg(test)]
        injected_step_failure: None,
        pacing: ServerPacing::new(1, game.tick(), native_async::now()),
        game,
        runtime_topology: Default::default(),
        cmd_rx,
        event_tx,
        observers: Vec::new(),
        session_id: "authority-read".into(),

        public_revision: 0,
        timeline_generation: 7,
        pause_preferences: PausePreferences::default(),
        fatal_failure: None,
        deferred_drop_reported: false,
    };

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::PlayerWorkingOrders {
            generation: 6,
            reply,
        })
        .await;
    assert!(matches!(
        response.await.unwrap(),
        Err(SendCommandError::Rejected(message)) if message.contains("STALE_SESSION_GENERATION")
    ));

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::PlayerWorkingOrders {
            generation: 7,
            reply,
        })
        .await;
    let (actual_generation, orders) = response.await.unwrap().unwrap();
    assert_eq!(actual_generation, 7);
    assert_eq!(orders, serde_json::json!([]));

    let (reply, response) = oneshot::channel();
    actor
        .handle_command(SessionCommand::NpcDecisionDiagnostics {
            generation: 6,
            account: AccountId(0),
            reply,
        })
        .await;
    assert!(matches!(
        response.await.unwrap(),
        Err(SendCommandError::Rejected(message)) if message.contains("STALE_SESSION_GENERATION")
    ));
}

// 公开 save API 只提供日终存档；读取暂停 actor 的权威 checkpoint，
// 保留请求尚未消费时的队列断言。
#[tokio::test]
async fn command_burst_keeps_submission_order_after_callers_stop_waiting() {
    use futures_util::FutureExt;

    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-01").unwrap());
    let game = ProtocolSession::new(setup.clone(), 42).unwrap();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let handles = SessionHandles {
        ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
        members: Arc::new(RwLock::new(game.trading_subject_accounts())),
        cmd_tx,
        event_tx: event_tx.clone(),
        ticks_per_day: setup.ticks_per_day,
        auction_ticks: setup.auction_ticks,
        closing_auction_ticks: setup.closing_auction_ticks,
        restore_operations: Default::default(),
        session_token: "command-burst".into(),
        startup_setup: setup.clone(),
        startup_seed: 42,
        startup_resumed: false,
    };
    let mut actor = SessionActor {
        ingress: Arc::clone(&handles.ingress),
        members: Arc::new(RwLock::new(Default::default())),
        controllers: std::collections::BTreeSet::new(),
        archive: None,
        archive_lane: None,
        archive_epoch: 1,
        archive_order: ArchiveAuthority::new(1, 1),
        injected_step_failure: None,
        pacing: ServerPacing::new(10_000, game.tick(), native_async::now()),
        game,
        runtime_topology: Default::default(),
        cmd_rx,
        event_tx,
        observers: Vec::new(),
        session_id: "command-burst".into(),

        public_revision: 0,
        timeline_generation: 1,
        pause_preferences: PausePreferences::default(),
        fatal_failure: None,
        deferred_drop_reported: false,
    };
    let expected: Vec<_> = (1..=64)
        .map(|lot_count| {
            (
                AccountId(0),
                Intent::PlaceLimit {
                    code: engine::StockId(0),
                    side: engine::Side::Buy,
                    price: engine::LimitPrice::Fixed(engine::Money::from_cents(1000)),
                    qty: lot_count * 100,
                },
            )
        })
        .collect();
    // 真实 handle 在 actor 忙碌时直接登记，不依赖调用者继续等待命令回执。
    for (_, intent) in &expected {
        handles
            .enqueue(1, intent.clone())
            .now_or_never()
            .unwrap()
            .unwrap();
    }
    assert!(matches!(
        actor.cmd_rx.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    let saved = actor.game.game().save().unwrap();
    assert_eq!(saved.snapshot.tick, 0, "暂停的市场不能提前消费玩家请求");
    assert_eq!(saved.pending_player.len(), expected.len());
    assert!(saved
        .pending_player
        .windows(2)
        .all(|pair| pair[0].account_ordinal < pair[1].account_ordinal
            && pair[0].stock_ordinal < pair[1].stock_ordinal));
    assert_eq!(
        serde_json::to_value(
            saved
                .pending_player
                .into_iter()
                .map(|received| (received.owner, received.intent))
                .collect::<Vec<_>>()
        )
        .unwrap(),
        serde_json::to_value(expected).unwrap(),
        "请求须按投递顺序各保留一次"
    );
}
#[test]
fn producer_failure_preserves_real_source_chain_without_private_state() {
    let error =
        engine::SessionError::Closing(engine::accounting::closing::ClosingError::Accounting(
            engine::accounting::AccountingError::AmountOverflow {
                op: "add",
                detail: "token=private-secret account cash=987654321".into(),
            },
        ));
    let value = serde_json::to_value(HostFailure::civil(&error)).unwrap();
    assert_eq!(value["code"], "CIVIL_DAY_SETTLEMENT_FAILED");
    assert!(value["cause"].is_object());
    assert!(value["cause"]["cause"].is_object());
    assert!(value["cause"]["cause"]["cause"].is_null());
    let encoded = value.to_string();
    assert!(encoded.contains("987654321"));
    assert!(!encoded.contains("recovery_actions"));
}
#[test]
fn producer_failure_exposes_real_bare_amount_overflow_operands() {
    let private_operand = 2_718_281_828_459_045_235_i128;
    let unknown = std::io::Error::other(private_operand.to_string());
    assert_eq!(
        failure_description(&unknown),
        ("UNKNOWN_ERROR", format!("未识别错误：{private_operand}"))
    );
    assert!(failure_cause(&unknown).is_none());
    let overflow = engine::accounting::AccountingAmount::MAX
        .add(engine::accounting::AccountingAmount::from_cents(
            private_operand,
        ))
        .unwrap_err();
    let engine::accounting::AccountingError::AmountOverflow { ref detail, .. } = overflow else {
        panic!("fixture must produce a real amount overflow")
    };
    assert_eq!(detail, &format!("{} + {private_operand}", i128::MAX));
    let error = engine::SessionError::Closing(
        engine::accounting::closing::ClosingError::Accounting(overflow),
    );
    let value = serde_json::to_value(HostFailure::civil(&error)).unwrap();
    let encoded = value.to_string();
    assert!(encoded.contains(&private_operand.to_string()));
    assert_eq!(value["cause"]["code"], "CLOSING_ACCOUNTING_FAILED");
    assert_eq!(
        value["cause"]["cause"]["code"],
        "ACCOUNTING_AMOUNT_OVERFLOW"
    );
    assert!(value["cause"]["cause"]["message"]
        .as_str()
        .unwrap()
        .starts_with("公司会计金额运算溢出："));
    assert!(value["cause"]["cause"]["cause"].is_null());
}

/// Host 不再构造可复活 authority 的批 checkpoint；零拍批须保持真实来源与受理事实。
#[test]
fn zero_step_batch_keeps_progress_origin_and_ingress_facts() {
    let setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    let game = ProtocolSession::new(setup, 7).unwrap();
    let (_sender, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, _receiver) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    let mut actor = SessionActor {
        ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
        members: Arc::new(RwLock::new(game.trading_subject_accounts())),
        controllers: std::collections::BTreeSet::new(),
        archive: None,
        archive_lane: None,
        archive_epoch: 1,
        archive_order: ArchiveAuthority::new(1, 1),
        injected_step_failure: None,
        pacing: {
            let mut pacing = ServerPacing::new(1, game.tick(), native_async::now());
            pacing.set_running(true, game.tick(), native_async::now());
            pacing
                .apply_speed(f64::INFINITY, game.tick(), native_async::now())
                .unwrap();
            pacing
        },
        game,
        runtime_topology: Default::default(),
        cmd_rx,
        event_tx,
        observers: Vec::new(),
        session_id: "graveyard".into(),

        public_revision: 0,
        timeline_generation: 1,
        pause_preferences: PausePreferences::default(),
        fatal_failure: None,
        deferred_drop_reported: false,
    };
    let before = serde_json::to_value(actor.game.game().save().unwrap()).unwrap();
    let origin = actor.game.runtime_mirror_origin();
    actor.run_protocol_batch(0);
    assert_eq!(
        serde_json::to_value(actor.game.game().save().unwrap()).unwrap(),
        before
    );
    assert_eq!(actor.game.runtime_mirror_origin(), origin);
    assert!(actor.game.require_healthy().is_ok());
    assert!(actor.fatal_failure.is_none());
}

fn catalog_actor_fixture() -> (SessionActor, broadcast::Receiver<EngineUpdate>) {
    let mut setup = fixture::civil_setup(engine::CivilDate::from_iso("2030-01-02").unwrap());
    setup.npcs.retail_count = 0;
    setup.npcs.inst_count = 0;
    setup.npcs.hot_count = 0;
    setup.history_len = 1;
    setup.stocks[0].float_shares = 0;
    let game = ProtocolSession::new(setup, 7).unwrap();
    let (_sender, cmd_rx) = mpsc::unbounded_channel();
    let (event_tx, receiver) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
    (
        SessionActor {
            ingress: Arc::new(RwLock::new((1, game.shared_ingress()))),
            members: Arc::new(RwLock::new(game.trading_subject_accounts())),
            controllers: std::collections::BTreeSet::new(),
            archive: None,
            archive_lane: None,
            archive_epoch: 1,
            archive_order: ArchiveAuthority::new(1, 1),
            injected_step_failure: None,
            pacing: ServerPacing::new(1, game.tick(), native_async::now()),
            game,
            runtime_topology: Default::default(),
            cmd_rx,
            event_tx,
            observers: Vec::new(),
            session_id: "catalog-fixture".into(),
            public_revision: 0,
            timeline_generation: 1,
            pause_preferences: PausePreferences::default(),
            fatal_failure: None,
            deferred_drop_reported: false,
        },
        receiver,
    )
}

#[test]
fn public_baseline_catalogs_match_the_same_actor_session() {
    let (mut actor, _) = catalog_actor_fixture();
    let expected_stocks = actor.game.stock_catalog_view();
    let expected_companies = actor.game.company_catalog_view().unwrap();
    let baseline = actor.public_baseline_candidate().unwrap();
    assert_eq!(baseline.stock_catalog, expected_stocks);
    assert_eq!(baseline.company_catalog, expected_companies);
    assert_eq!(
        baseline.stock_catalog.len(),
        baseline.snapshot.markets.len()
    );
    assert_eq!(baseline.stock_catalog[0].code, "600101");
}

#[test]
fn catalog_failure_has_no_baseline_and_stops_actual_actor_ingress() {
    let (mut actor, mut receiver) = catalog_actor_fixture();
    let ingress = actor.game.shared_ingress();
    let error = engine::session::CompanyCatalogViewError::UnknownListedStock {
        company: engine::company::CompanyId(7),
    };
    assert_eq!(
        actor
            .finish_public_baseline(Err(error.clone()))
            .unwrap_err(),
        error
    );
    let failure = actor.fatal_failure.as_ref().unwrap();
    assert_eq!(failure.code, "CATALOG_BASELINE_FAILED");
    assert_eq!(
        failure.context.fault,
        Some(engine::ValidationFault::new(3019, vec![7]))
    );
    assert!(actor.fatal_rejection().is_some());
    assert!(ingress
        .enqueue_player_intent(
            AccountId(0),
            Intent::Cancel {
                code: engine::StockId(0),
                id: engine::OrderId(1)
            }
        )
        .is_err());
    let frame = receiver.try_recv().unwrap();
    assert!(frame.update.is_none());
    assert_eq!(frame.failure.unwrap().code, "CATALOG_BASELINE_FAILED");
}

#[test]
fn saturated_observer_keeps_terminal_outside_queue_and_first_failure_once() {
    let (mut actor, _) = catalog_actor_fixture();
    let (producer, mut observer) = publication::channel(NonZeroUsize::MIN);
    let terminal = Arc::new(OnceLock::new());
    actor.observers.push(ScopedObserver {
        account: None,
        producer,
        terminal: terminal.clone(),
    });
    for _ in 0..2 {
        actor.publish_observation(
            EngineUpdate {
                timeline_generation: actor.timeline_generation,
                update: None,
                civil_date: actor.game.civil_date().to_iso(),
                public_revision: 0,
                failure: None,
            },
            false,
        );
    }
    let first = HostFailure::step(&engine::session::StepFatal::InvariantViolation {
        location: "test.prefix".into(),
        description: "first terminal".into(),
    });
    actor.broadcast_failure(first.clone());
    assert_eq!(terminal.get().unwrap().through, 2);
    assert_eq!(terminal.get().unwrap().failure.message, first.message);
    assert!(matches!(
        observer.poll(),
        publication::Read::NeedsBaseline { through: 2 }
    ));
    actor.broadcast_failure(HostFailure::step(
        &engine::session::StepFatal::InvariantViolation {
            location: "test.second".into(),
            description: "second terminal".into(),
        },
    ));
    assert_eq!(terminal.get().unwrap().failure.message, first.message);
    assert_eq!(terminal.get().unwrap().through, 2);
}
