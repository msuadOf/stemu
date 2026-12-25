use super::*;

#[test]
fn first_terminal_survives_late_recoverable_failure_and_restore_clears_it() {
    let now = Instant::now();
    let mut authority = Authority::new(1_000, 0, now);
    let fatal = HostFailure::step(StepFatal::InvariantViolation {
        location: "authority.test".into(),
        description: "不得公开".into(),
    });
    assert!(authority.latch(fatal.clone(), now).is_some());
    assert!(authority
        .latch(HostFailure::archive("磁盘错误"), now)
        .is_some());
    assert_eq!(authority.fatal_failure(), Some(&fatal));
    assert_eq!(authority.latest_failure(), Some(&fatal));
    assert!(!authority.is_running());
    assert!(authority.require_control(None).is_err());
    authority.reset_after_restore(0, now);
    assert!(authority.fatal_failure().is_none());
    assert!(authority.require_control(None).is_ok());
}

#[test]
fn blocked_archive_cannot_be_resumed_or_mistaken_for_terminal() {
    let now = Instant::now();
    let mut authority = Authority::new(1_000, 0, now);
    let failure = HostFailure::archive("候选尚未耐久");
    assert!(failure.recoverable);
    authority.latch(failure, now);
    assert!(authority.fatal_failure().is_none());
    assert_eq!(
        authority.latest_failure().unwrap().code,
        "DAY_END_ARCHIVE_FAILED"
    );
    assert!(authority.require_control(Some("候选尚未耐久")).is_err());
    assert!(authority.require_control(None).is_ok());
}

#[test]
fn failure_mapping_preserves_committed_prefix_and_shared_recovery_policy() {
    let fatal = StepFatal::InvariantViolation {
        location: "fixture".into(),
        description: "私有事实".into(),
    };
    let range = super::super::runner::CommittedRange {
        tick_from: 1,
        tick_to: 3,
        seq_from: 1,
        seq_to: 6,
    };
    let failure = classify_cycle(CycleError::<HostFailure>::Batch {
        source: fatal,
        unpublished: range,
    });
    assert_eq!(failure.code, "STEP_FATAL");
    assert!(failure.message.contains("tick_from=1"));
    assert!(failure.message.contains("seq_to=6"));
    assert!(!failure.message.contains("私有事实"));
    let archive = HostFailure::archive("磁盘满");
    assert_eq!(archive.r#where, "session.authority.save_day_end");
    assert_eq!(archive.context.operation, "saveDayEnd");
    assert!(archive
        .recovery_actions
        .iter()
        .any(|action| action.contains("当前日终")));
}

struct Fixture {
    session: ProtocolSession,
    authority: Authority,
    blocked: bool,
    backpressured: bool,
    delivered: usize,
    staged: Vec<super::super::protocol::TickBatch>,
    staged_civils: Vec<(super::super::protocol::CivilUpdate, bool)>,
    staged_frames_ptr: Option<*const std::sync::Arc<super::super::protocol::TickFrame>>,
    stage_failure: Option<HostFailure>,
    fail_step_after: Option<usize>,
}
impl Fixture {
    fn new() -> Self {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.ticks_per_day = 1;
        Self::from_setup(setup)
    }

    fn with_trading_day(ticks_per_day: u64) -> Self {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.start_date = crate::CivilDate::from_iso("2030-01-02").unwrap();
        setup.ticks_per_day = ticks_per_day;
        Self::from_setup(setup)
    }

    fn from_setup(setup: crate::SessionSetup) -> Self {
        Self {
            session: ProtocolSession::new(setup, 7).unwrap(),
            authority: Authority::new(1_000, 0, Instant::now()),
            blocked: false,
            backpressured: false,
            delivered: 0,
            staged: Vec::new(),
            staged_civils: Vec::new(),
            staged_frames_ptr: None,
            stage_failure: None,
            fail_step_after: None,
        }
    }

    fn on_demand() -> Self {
        let mut setup = super::super::npc_working_quote_tests::quote_setup(0);
        setup.ticks_per_day = 4;
        setup.runtime_sync_policy = crate::RuntimeSyncPolicy::OnDemand;
        Self::from_setup(setup)
    }
}
impl DrivePort for Fixture {
    type Error = HostFailure;
    fn session(&self) -> &ProtocolSession {
        &self.session
    }
    fn session_mut(&mut self) -> &mut ProtocolSession {
        &mut self.session
    }
    fn command_pending(&self) -> bool {
        false
    }
    fn archive_backpressured(&self) -> bool {
        self.backpressured
    }
    fn step_frame(&mut self) -> Result<std::sync::Arc<super::super::protocol::TickFrame>, StepFatal> {
        if let Some(remaining) = &mut self.fail_step_after {
            if *remaining == 0 {
                let failure = StepFatal::InvariantViolation {
                    location: "authority.complete_day.test".to_owned(),
                    description: "模拟盘中步进致命故障".to_owned(),
                };
                return Err(self.session.game_mut().poison_runtime_step(failure));
            }
            *remaining -= 1;
        }
        self.session.step_frame()
    }
    fn stage_tick_batch(
        &mut self,
        batch: super::super::protocol::TickBatch,
    ) -> Result<(), HostFailure> {
        self.delivered += 1;
        self.staged_frames_ptr = Some(batch.frames.as_ptr());
        self.staged.push(batch);
        self.stage_failure.clone().map_or(Ok(()), Err)
    }
    fn stage_civil(
        &mut self,
        update: super::super::protocol::CivilUpdate,
        barrier_paused: bool,
    ) -> Result<(), HostFailure> {
        self.delivered += 1;
        self.staged_civils.push((update, barrier_paused));
        Ok(())
    }
}
impl AuthorityPort for Fixture {
    fn authority(&mut self) -> &mut Authority {
        &mut self.authority
    }
    fn archive_blocked(&self) -> bool {
        self.blocked
    }
}
#[test]
fn shared_manual_commands_reject_without_advancing_or_publishing() {
    let mut fixture = Fixture::new();
    let before = (fixture.session.tick(), fixture.session.seq());
    fixture.blocked = true;
    assert!(manual_tick(&mut fixture).result.is_err());
    assert!(manual_tick_without_update(&mut fixture).result.is_err());
    assert!(manual_civil(&mut fixture, Default::default())
        .result
        .is_err());
    fixture.blocked = false;
    let tick = fixture.session.tick();
    fixture.authority.set_running(true, tick, Instant::now());
    assert!(manual_tick(&mut fixture).result.is_err());
    assert!(manual_tick_without_update(&mut fixture).result.is_err());
    assert_eq!((fixture.session.tick(), fixture.session.seq()), before);
    assert_eq!(fixture.delivered, 0);
    assert!(fixture.staged.is_empty());
}

#[test]
fn shared_manual_tick_stages_the_observed_batch_without_cloning() {
    let mut fixture = Fixture::new();
    let mut observed_frames_ptr = None;
    let outcome = manual_tick_with(&mut fixture, |batch| {
        observed_frames_ptr = Some(batch.frames.as_ptr());
    });

    assert!(outcome.result.is_ok());
    assert_eq!(outcome.failure, None);
    assert_eq!(fixture.delivered, 1);
    assert_eq!(fixture.staged.len(), 1);
    assert_eq!(observed_frames_ptr, fixture.staged_frames_ptr);
}

#[test]
fn no_update_manual_tick_matches_manual_tick_stage_and_cursor() {
    let mut legacy = Fixture::new();
    let mut direct = Fixture::new();

    let legacy_outcome = manual_tick(&mut legacy);
    let direct_outcome = manual_tick_without_update(&mut direct);

    assert_eq!(legacy.session.tick(), direct.session.tick());
    assert_eq!(legacy.session.seq(), direct.session.seq());
    assert_eq!(legacy.delivered, 1);
    assert_eq!(direct.delivered, 1);
    assert_eq!(legacy.staged, direct.staged);
    assert_eq!(legacy_outcome.failure, direct_outcome.failure);
    let super::super::protocol::EngineUpdate::TickBatch(returned) = legacy_outcome.result.unwrap()
    else {
        panic!("manual_tick 必须继续返回 TickBatch");
    };
    assert_eq!(&*returned, &direct.staged[0]);
    assert!(direct_outcome.result.is_ok());
}

#[test]
fn no_update_manual_tick_preserves_stage_failure_classification() {
    let mut legacy = Fixture::new();
    let mut direct = Fixture::new();
    let failure = HostFailure::archive("测试 stage 失败");
    legacy.stage_failure = Some(failure.clone());
    direct.stage_failure = Some(failure.clone());

    let legacy_outcome = manual_tick(&mut legacy);
    let direct_outcome = manual_tick_without_update(&mut direct);

    assert!(legacy_outcome.result.is_ok());
    assert!(direct_outcome.result.is_ok());
    assert_eq!(legacy_outcome.failure, Some(failure.clone()));
    assert_eq!(direct_outcome.failure, Some(failure));
    assert_eq!(legacy.delivered, 1);
    assert_eq!(direct.delivered, 1);
    assert_eq!(legacy.staged, direct.staged);
}

#[test]
fn manual_flush_succeeds_while_running_or_paused_without_staging_or_advancing() {
    for running in [false, true] {
        let mut fixture = Fixture::new();
        fixture
            .authority
            .set_running(running, fixture.session.tick(), Instant::now());
        let before = (fixture.session.tick(), fixture.session.seq());
        let snapshot = manual_flush(&mut fixture).result.unwrap();
        assert_eq!((snapshot.tick, snapshot.seq), before);
        assert_eq!(fixture.authority.is_running(), running);
        assert_eq!(
            fixture.delivered, 0,
            "flush 不得 stage TickFrame 或 CivilUpdate"
        );
    }
}

#[test]
fn manual_flush_installs_on_demand_mirror_idempotently_without_publication() {
    let mut fixture = Fixture::on_demand();
    manual_tick(&mut fixture).result.unwrap();
    let before = (fixture.session.tick(), fixture.session.seq());
    let published = fixture.delivered;
    assert_eq!(
        fixture.session.game().runtime_mirror_origin().source_tick,
        0
    );

    let first = manual_flush(&mut fixture).result.unwrap();
    let second = manual_flush(&mut fixture).result.unwrap();

    assert_eq!((first.tick, first.seq), before);
    assert_eq!(first, second, "同一已提交来源的重复 flush 必须幂等");
    assert_eq!(first.mirror_origin.source_tick, before.0);
    assert_eq!((fixture.session.tick(), fixture.session.seq()), before);
    assert_eq!(
        fixture.delivered, published,
        "flush 不得增加 publication ordinal"
    );
}

#[test]
fn manual_flush_reuses_archive_terminal_and_poison_rejections() {
    let mut blocked = Fixture::new();
    blocked.blocked = true;
    let before = (blocked.session.tick(), blocked.session.seq());
    assert!(manual_flush(&mut blocked).result.is_err());
    assert_eq!((blocked.session.tick(), blocked.session.seq()), before);
    assert_eq!(blocked.delivered, 0);

    let mut terminal = Fixture::new();
    terminal.authority.latch(
        HostFailure::step(StepFatal::InvariantViolation {
            location: "authority.flush.test".into(),
            description: "terminal fixture".into(),
        }),
        Instant::now(),
    );
    assert!(manual_flush(&mut terminal).result.is_err());
    assert_eq!(terminal.delivered, 0);

    let mut poisoned = Fixture::new();
    poisoned
        .session
        .game_mut()
        .poison_runtime_step(StepFatal::InvariantViolation {
            location: "authority.flush.test".into(),
            description: "poison fixture".into(),
        });
    let outcome = manual_flush(&mut poisoned);
    assert!(outcome.result.is_err());
    assert_eq!(outcome.failure.unwrap().code, "STEP_FATAL");
    assert_eq!(poisoned.delivered, 0);
}

#[test]
fn manual_flush_does_not_clear_prior_correction_warning() {
    let mut fixture = Fixture::new();
    let source = SessionError::InvalidSave(crate::error::ValidationFault::bare(3009));
    fixture.authority.latch(
        HostFailure::correction_prepare_rejected(&source),
        Instant::now(),
    );
    let warning = fixture.authority.latest_failure().unwrap().clone();

    manual_flush(&mut fixture).result.unwrap();

    assert_eq!(fixture.authority.latest_failure(), Some(&warning));
}

#[test]
fn shutdown_never_turns_unconfirmed_queue_or_unknown_io_into_success() {
    assert!(finish_shutdown(Ok(()), Ok(()), Err("仅已排队".into()))
        .unwrap_err()
        .contains("仅已排队"));
    let failure = finish_shutdown(
        Err("入口关闭失败".into()),
        Err("写入结果未知".into()),
        Err("尚未确认耐久".into()),
    )
    .unwrap_err();
    assert!(failure.contains("入口关闭失败"));
    assert!(failure.contains("写入结果未知"));
    assert!(failure.contains("尚未确认耐久"));
    assert!(finish_shutdown(Ok(()), Ok(()), Ok(())).is_ok());
}

#[test]
fn successful_civil_commit_clears_correction_warning_but_resume_alone_does_not() {
    let mut fixture = Fixture::new();
    let source = SessionError::InvalidSave(crate::error::ValidationFault::bare(3009));
    fixture.authority.latch(
        HostFailure::correction_prepare_rejected(&source),
        Instant::now(),
    );
    fixture
        .authority
        .control_running(true, 0, Instant::now(), None)
        .unwrap();
    assert!(fixture.authority.latest_failure().is_some());
    fixture
        .authority
        .control_running(false, 0, Instant::now(), None)
        .unwrap();
    manual_tick(&mut fixture).result.unwrap();
    manual_civil(&mut fixture, Default::default())
        .result
        .unwrap();
    assert!(
        fixture.authority.latest_failure().is_none(),
        "成功日界后的baseline不再报告旧更正失败"
    );
}

#[test]
fn complete_and_advance_civil_day_from_open_midday_running_and_ready() {
    use super::super::protocol::PausePreferences;

    let mut fixture = Fixture::with_trading_day(20);
    let pause = PausePreferences {
        pause_after_close: false,
        pause_before_open: false,
    };

    // 确认既有 manual_civil 在未跑完当日时仍返回 3009（向后兼容）。
    let early_manual = manual_civil(&mut fixture, pause);
    assert!(matches!(
        early_manual.result,
        Err(SessionError::InvalidSave(ref fault)) if fault.code == 3009
    ));
    assert!(early_manual.failure.is_none());

    // 场景 1：09:15（tick 0，暂停态）一键完结当日并切到下一自然日。
    let outcome_open = complete_and_advance_civil_day(&mut fixture, pause);
    assert_eq!(outcome_open.failure, None);
    let update_open = outcome_open.result.unwrap();
    assert!(update_open.validate().is_ok());
    assert_eq!(update_open.tick, 20);
    assert_eq!(fixture.session.day(), 1);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-03");
    assert!(!fixture.authority.is_running());
    assert_eq!(fixture.staged.len(), 1);
    assert_eq!(
        fixture.staged[0]
            .frames
            .iter()
            .map(|f| f.tick)
            .collect::<Vec<_>>(),
        (1..=20).collect::<Vec<_>>()
    );
    assert_eq!(fixture.staged_civils.len(), 1);
    assert!(fixture.staged_civils[0].1);

    // 场景 2：盘中（推进 10 ticks 后，暂停态）一键完结剩余 10 ticks 并切日。
    for _ in 0..10 {
        manual_tick(&mut fixture).result.unwrap();
    }
    let staged_before = fixture.staged.len();
    let outcome_midday = complete_and_advance_civil_day(&mut fixture, pause);
    assert_eq!(outcome_midday.failure, None);
    let update_midday = outcome_midday.result.unwrap();
    assert!(update_midday.validate().is_ok());
    assert_eq!(update_midday.tick, 40);
    assert_eq!(fixture.session.day(), 2);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-04");
    assert!(!fixture.authority.is_running());
    assert_eq!(fixture.staged.len(), staged_before + 1);
    assert_eq!(
        fixture.staged[staged_before]
            .frames
            .iter()
            .map(|f| f.tick)
            .collect::<Vec<_>>(),
        (31..=40).collect::<Vec<_>>()
    );
    assert_eq!(fixture.staged_civils.len(), 2);
    assert!(fixture.staged_civils[1].1);

    // 场景 3：运行态（running == true）且已推进 5 ticks 时调用，原子暂停并跑完剩余时段切日。
    for _ in 0..5 {
        manual_tick(&mut fixture).result.unwrap();
    }
    let tick = fixture.session.tick();
    fixture.authority.set_running(true, tick, Instant::now());
    assert!(fixture.authority.is_running());
    let staged_before_running = fixture.staged.len();
    let outcome_running = complete_and_advance_civil_day(&mut fixture, pause);
    assert_eq!(outcome_running.failure, None);
    let update_running = outcome_running.result.unwrap();
    assert!(update_running.validate().is_ok());
    assert_eq!(update_running.tick, 60);
    assert_eq!(fixture.session.day(), 3);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-05");
    assert!(!fixture.authority.is_running());
    assert_eq!(fixture.staged.len(), staged_before_running + 1);
    assert_eq!(
        fixture.staged[staged_before_running]
            .frames
            .iter()
            .map(|f| f.tick)
            .collect::<Vec<_>>(),
        (46..=60).collect::<Vec<_>>()
    );

    // 场景 4：当日已就绪（civil_day_ready() == true，例如周末或已跑满收盘 ticks）时直接提交日界。
    assert!(fixture.session.civil_day_ready().unwrap());
    let staged_before_ready = fixture.staged.len();
    let outcome_ready = complete_and_advance_civil_day(&mut fixture, pause);
    assert_eq!(outcome_ready.failure, None);
    let update_ready = outcome_ready.result.unwrap();
    assert!(update_ready.validate().is_ok());
    assert_eq!(fixture.staged.len(), staged_before_ready);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-06");
    assert!(!fixture.authority.is_running());
}

#[test]
fn complete_and_advance_civil_day_when_trading_day_already_ready_commits_directly() {
    use super::super::protocol::PausePreferences;

    let mut fixture = Fixture::with_trading_day(6);
    for _ in 0..6 {
        manual_tick(&mut fixture).result.unwrap();
    }
    assert!(fixture.session.civil_day_ready().unwrap());
    let staged_before = fixture.staged.len();

    let outcome = complete_and_advance_civil_day(&mut fixture, PausePreferences::default());
    assert_eq!(outcome.failure, None);
    let update = outcome.result.unwrap();
    assert!(update.validate().is_ok());
    assert_eq!(update.tick, 6);
    assert_eq!(fixture.staged.len(), staged_before);
    assert_eq!(fixture.staged_civils.len(), 1);
    assert!(fixture.staged_civils[0].1);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-03");
    assert!(!fixture.authority.is_running());
}

#[test]
fn complete_and_advance_civil_day_preserves_committed_prefix_on_step_fatal() {
    use super::super::protocol::PausePreferences;

    // 场景 A：前缀冻结并成功交接，不丢失已提交 3 帧。
    let mut fixture = Fixture::with_trading_day(10);
    fixture.fail_step_after = Some(3);
    let outcome = complete_and_advance_civil_day(&mut fixture, PausePreferences::default());
    assert!(matches!(outcome.result, Err(SessionError::Step(_))));
    let failure = outcome.failure.expect("StepFatal 必须返回权威故障");
    assert_eq!(failure.code, "STEP_FATAL");
    assert!(!failure.message.contains("尚未交付"));
    assert_eq!(fixture.staged.len(), 1);
    assert_eq!(
        fixture.staged[0]
            .frames
            .iter()
            .map(|f| f.tick)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(fixture.staged[0].validate().is_ok());
    assert!(fixture.staged_civils.is_empty());

    // 场景 B：前缀交接也失败时，保留原首错并在消息中报告未交付成功前缀范围。
    let mut unstageable = Fixture::with_trading_day(10);
    unstageable.fail_step_after = Some(2);
    unstageable.stage_failure = Some(HostFailure::archive("模拟暂存失败"));
    let outcome = complete_and_advance_civil_day(&mut unstageable, PausePreferences::default());
    assert!(matches!(outcome.result, Err(SessionError::Step(_))));
    let failure = outcome.failure.expect("StepFatal 必须返回权威故障");
    assert_eq!(failure.code, "STEP_FATAL");
    assert!(failure.message.contains("tick_from=1"));
    assert!(failure.message.contains("tick_to=2"));
    assert!(unstageable.staged_civils.is_empty());
}

#[test]
fn complete_and_advance_civil_day_respects_archive_block_backpressure_and_stage_error() {
    use super::super::protocol::PausePreferences;

    // 归档阻塞与背压返回 1291，不推进、不修改状态。
    let mut blocked = Fixture::with_trading_day(5);
    blocked.blocked = true;
    let outcome = complete_and_advance_civil_day(&mut blocked, PausePreferences::default());
    assert!(matches!(
        outcome.result,
        Err(SessionError::InvalidSave(ref fault)) if fault.code == 1291
    ));
    assert!(outcome.failure.is_none());
    assert_eq!(blocked.session.tick(), 0);

    let mut pressured = Fixture::with_trading_day(5);
    pressured.backpressured = true;
    let outcome = complete_and_advance_civil_day(&mut pressured, PausePreferences::default());
    assert!(matches!(
        outcome.result,
        Err(SessionError::InvalidSave(ref fault)) if fault.code == 1291
    ));
    assert!(outcome.failure.is_none());
    assert_eq!(pressured.session.tick(), 0);

    // stage_tick_batch 失败时停止切日并显式返回 stage 故障。
    let mut stage_err = Fixture::with_trading_day(5);
    let expected_failure = HostFailure::archive("tick 批交接失败");
    stage_err.stage_failure = Some(expected_failure.clone());
    let outcome = complete_and_advance_civil_day(&mut stage_err, PausePreferences::default());
    assert!(outcome.result.is_err());
    assert_eq!(outcome.failure, Some(expected_failure));
    assert!(stage_err.staged_civils.is_empty());
    assert_eq!(stage_err.session.civil_date().to_string(), "2030-01-02");
}

#[test]
fn complete_and_advance_civil_day_chunks_batches_beyond_limit_and_handles_hot_timing() {
    use super::super::protocol::{EngineUpdate, PausePreferences, ReplayGuard};

    // 场景 A：当日剩余 ticks 超过单批上限时，按批分段冻结并暂存多个 TickBatch 后完成切日，绝不半途报 3009 或丢帧。
    let mut fixture = Fixture::with_trading_day(20);
    let pause = PausePreferences::default();
    let outcome = complete_and_advance_civil_day_with_batch_limit(&mut fixture, pause, 7);
    assert_eq!(outcome.failure, None);
    let civil = outcome
        .result
        .expect("超过单批上限的交易日必须分段跑完并切日");
    assert!(civil.validate().is_ok());
    assert_eq!(civil.tick, 20);
    assert_eq!(fixture.session.civil_date().to_string(), "2030-01-03");
    assert!(!fixture.authority.is_running());
    assert_eq!(fixture.staged.len(), 3);
    let batch_ticks: Vec<Vec<u64>> = fixture
        .staged
        .iter()
        .map(|batch| batch.frames.iter().map(|f| f.tick).collect())
        .collect();
    assert_eq!(
        batch_ticks,
        vec![
            (1..=7).collect::<Vec<_>>(),
            (8..=14).collect::<Vec<_>>(),
            (15..=20).collect::<Vec<_>>(),
        ]
    );
    let mut guard = ReplayGuard::new(0, 0);
    for batch in &fixture.staged {
        guard
            .ingest(&EngineUpdate::TickBatch(Box::new(batch.clone())))
            .expect("分段 TickBatch 序列与 runtime_delta 必须严格连续");
    }
    guard
        .ingest(&EngineUpdate::CivilUpdate(Box::new(civil)))
        .expect("分段 TickBatch 后的 CivilUpdate 游标必须严格连续");

    // 场景 B：分段推进中后续批次发生 StepFatal 时，前序已暂存批次与当前批次成功前缀均完整保留。
    let mut mid_chunk_fatal = Fixture::with_trading_day(20);
    mid_chunk_fatal.fail_step_after = Some(9);
    let fatal_outcome =
        complete_and_advance_civil_day_with_batch_limit(&mut mid_chunk_fatal, pause, 7);
    assert!(matches!(fatal_outcome.result, Err(SessionError::Step(_))));
    let failure = fatal_outcome.failure.expect("StepFatal 必须返回权威故障");
    assert_eq!(failure.code, "STEP_FATAL");
    assert!(!failure.message.contains("尚未交付"));
    let fatal_batches: Vec<Vec<u64>> = mid_chunk_fatal
        .staged
        .iter()
        .map(|batch| batch.frames.iter().map(|f| f.tick).collect())
        .collect();
    assert_eq!(fatal_batches, vec![(1..=7).collect::<Vec<_>>(), vec![8, 9]]);
    assert!(mid_chunk_fatal.staged_civils.is_empty());

    // 场景 C：日内热切换（255 -> 1530 ticks/day）中途扩大当日总 tick 数时，预算不被旧 ticks_per_day 截断。
    let mut hot_fixture = Fixture::with_trading_day(15_300);
    for _ in 0..120 {
        manual_tick_without_update(&mut hot_fixture).result.unwrap();
    }
    hot_fixture
        .session
        .schedule_next_day_timing(crate::DayTickTiming {
            ticks_per_day: 255,
            auction_ticks: 0,
            closing_auction_ticks: 0,
        })
        .unwrap();
    manual_tick_without_update(&mut hot_fixture).result.unwrap();
    assert_eq!(hot_fixture.session.snapshot_day_timing().ticks_per_day, 255);
    hot_fixture
        .session
        .schedule_next_day_timing(crate::DayTickTiming {
            ticks_per_day: 1_530,
            auction_ticks: 0,
            closing_auction_ticks: 0,
        })
        .unwrap();
    let staged_before = hot_fixture.staged.len();
    let hot_outcome = complete_and_advance_civil_day_with_batch_limit(&mut hot_fixture, pause, 500);
    assert_eq!(hot_outcome.failure, None);
    let hot_civil = hot_outcome
        .result
        .expect("日内热切换扩容后必须完整跑完当日并切日");
    assert!(hot_civil.validate().is_ok());
    assert_eq!(
        hot_fixture.session.snapshot_day_timing().ticks_per_day,
        1_530
    );
    assert_eq!(hot_fixture.session.day(), 1);
    assert_eq!(hot_fixture.session.civil_date().to_string(), "2030-01-03");
    assert_eq!(hot_fixture.staged.len() - staged_before, 4);
}
