//! 市场会话推进的共同规则。宿主只搬运命令、等候唤醒，并把已冻结结果交给独立的发布任务。
use super::{
    protocol::{
        CivilDayEndFailure, CivilRecovery, CivilUpdate, NativeTickBatch, PausePreferences,
        ProtocolSession, TickBatch, TickFrame,
    },
    SessionError, StepFatal,
};
use libos::clock::Instant;
use std::time::Duration;
pub mod manual;
mod pacing;
pub use pacing::{
    validate_speed, Pacing, RequestedSpeed, SpeedError, SpeedMetrics, BASE_TICK_MS,
    MAX_SPEED_MULTIPLIER,
};

pub const MAX_BATCH_BUDGET: Duration = Duration::from_millis(14);
pub const MAX_BATCH_TICKS: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Fixed(Duration),
    Fastest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakePlan {
    Idle,
    At(Instant),
    Immediate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPeriod;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permit {
    limit: usize,
}

impl Permit {
    pub const fn single_step() -> Self {
        Self { limit: 1 }
    }

    /// 用于宿主注入测试或明确受控的兼容入口；0 只推进待处理的日界。
    #[doc(hidden)]
    pub const fn for_explicit_limit(limit: usize) -> Self {
        assert!(limit <= MAX_BATCH_TICKS, "验证许可不得超过生产批次上限");
        Self { limit }
    }

    pub const fn limit(self) -> usize {
        self.limit
    }
}

pub struct Cadence {
    running: bool,
    speed: Speed,
    fixed_period: Duration,
    deadline: Option<Instant>,
}

impl Cadence {
    pub fn new(period: Duration) -> Self {
        assert!(!period.is_zero(), "市场调度的固定周期必须为正");
        Self {
            running: false,
            speed: Speed::Fixed(period),
            fixed_period: period,
            deadline: None,
        }
    }

    pub fn set_speed(&mut self, speed: Speed, now: Instant) -> Result<(), InvalidPeriod> {
        if let Speed::Fixed(period) = speed {
            if period.is_zero() {
                return Err(InvalidPeriod);
            }
            self.fixed_period = period;
        }
        self.speed = speed;
        self.reanchor(now);
        Ok(())
    }

    pub fn set_running(&mut self, running: bool, now: Instant) {
        if self.running != running {
            self.running = running;
            self.reanchor(now);
        }
    }

    pub const fn is_running(&self) -> bool {
        self.running
    }

    pub const fn is_fastest(&self) -> bool {
        matches!(self.speed, Speed::Fastest)
    }

    pub const fn period(&self) -> Duration {
        self.fixed_period
    }

    pub fn reanchor(&mut self, now: Instant) {
        self.deadline = match (self.running, self.speed) {
            (true, Speed::Fixed(period)) => Some(add_period(now, period)),
            _ => None,
        };
    }

    pub fn wake_plan(&self) -> WakePlan {
        match (self.running, self.speed) {
            (false, _) => WakePlan::Idle,
            (true, Speed::Fastest) => WakePlan::Immediate,
            (true, Speed::Fixed(_)) => {
                WakePlan::At(self.deadline.expect("运行中的固定节拍缺少 deadline"))
            }
        }
    }

    pub fn begin_turn(&mut self, now: Instant) -> Option<Permit> {
        match self.wake_plan() {
            WakePlan::Idle => None,
            WakePlan::Immediate => Some(Permit {
                limit: MAX_BATCH_TICKS,
            }),
            WakePlan::At(due) => {
                let late = now.checked_duration_since(due)?;
                let period = self.fixed_period;
                // 跳过已错过的时隙，不追补；保留原绝对节拍避免累积漂移。
                let remainder = late.as_nanos() % period.as_nanos();
                let elapsed_slot = Duration::new(
                    (remainder / 1_000_000_000) as u64,
                    (remainder % 1_000_000_000) as u32,
                );
                self.deadline = Some(add_period(now, period - elapsed_slot));
                Some(Permit::single_step())
            }
        }
    }
}

fn add_period(now: Instant, duration: Duration) -> Instant {
    now.checked_add(duration).expect("市场调度 deadline 溢出")
}

/// 仅供既有宿主断言测试的便携周期；生产命令经有错误返回的 validate_speed。
#[doc(hidden)]
pub fn fixed_tick_duration(base_ms: u64, multiplier: f64) -> Duration {
    match validate_speed(base_ms, multiplier, Instant::now()) {
        Ok(Speed::Fixed(period)) => period,
        _ => panic!("测试必须提供有效的固定周期"),
    }
}

/// 已经提交但没有交接的成功前缀。适配器只能报告这个范围，不能重放交易。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedRange {
    pub tick_from: u64,
    pub tick_to: u64,
    pub seq_from: u64,
    pub seq_to: u64,
}

impl CommittedRange {
    pub(super) fn from_frames(frames: &[std::sync::Arc<TickFrame>]) -> Option<Self> {
        frames.first().zip(frames.last()).map(|(first, last)| Self {
            tick_from: first.tick,
            tick_to: last.tick,
            seq_from: first.seq_from,
            seq_to: last.seq_to,
        })
    }

    pub fn describe(self, message: &mut String) {
        use std::fmt::Write;
        write!(
            message,
            "；本批已提交但尚未交付的成功前缀：tick_from={}, tick_to={}, seq_from={}, seq_to={}",
            self.tick_from, self.tick_to, self.seq_from, self.seq_to
        )
        .expect("写 String 不会失败");
    }
}

#[derive(Debug)]
pub enum CycleError<E> {
    Advance {
        source: Box<SessionError>,
        unpublished: Option<CommittedRange>,
    },
    Batch {
        source: StepFatal,
        unpublished: CommittedRange,
    },
    Civil {
        source: CivilDayEndFailure,
        retryable: bool,
    },
    Stage(E),
}

/// 恢复资格归权威会话所有，不因某个观察者或控制连接断开而改变。
pub fn civil_is_retryable(session: &ProtocolSession, failure: &CivilDayEndFailure) -> bool {
    failure.recovery() == CivilRecovery::CorrectionPrepareRejected
        && session.game().require_healthy().is_ok()
        && session.civil_day_ready().is_ok_and(|ready| ready)
}

/// 首错为不可恢复时，所有宿主停止继续受理；观察和传输故障不得调用此入口。
pub fn apply_authority_failure(session: &ProtocolSession, retryable: bool, message: &mut String) {
    if !retryable {
        if let Err(error) = session.shared_ingress().close() {
            use std::fmt::Write;
            write!(message, "；关闭 ingress 失败：{error}").expect("写 String 不会失败");
        }
    }
}

/// 自动推进、日界暂停与错误停止均遵守同一采样合同。
pub fn apply_cycle_pacing<E>(
    pacing: &mut Pacing,
    tick: u64,
    now: Instant,
    result: Result<CycleOutcome, CycleError<E>>,
) -> Result<(), CycleError<E>> {
    match result {
        Ok(outcome) => {
            if outcome.paused {
                pacing.pause_at_civil_boundary(tick, now);
            }
            pacing.refresh_metrics(tick, now);
            Ok(())
        }
        Err(failure) => {
            pacing.stop_after_failure(now);
            Err(failure)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CycleOutcome {
    pub paused: bool,
}

/// 只由推进循环交出的已提交帧。包含故障前的成功前缀，投影不能再读取可变会话。
pub struct CommittedFrames(Vec<std::sync::Arc<TickFrame>>);

#[derive(Debug)]
pub enum BatchError<E> {
    Projection(StepFatal),
    Stage(E),
}

impl CommittedFrames {
    pub fn for_player(self, session: &ProtocolSession) -> Result<NativeTickBatch, StepFatal> {
        session.freeze_native_frames(self.0)
    }

    pub fn for_transport(self, session: &ProtocolSession) -> Result<TickBatch, StepFatal> {
        session.freeze_committed_frames(self.0)
    }
}

/// 只提供局部操作与无阻塞交接；这里的交接不能同步写盘、编码、等待浏览器或网络。
pub trait DrivePort {
    type Error;

    fn session(&self) -> &ProtocolSession;
    fn session_mut(&mut self) -> &mut ProtocolSession;
    fn command_pending(&self) -> bool;
    /// 需要同拍账户做决策时在本帧收束。普通远端批次仍按时间预算合并。
    fn finish_batch(&self, _frame: &TickFrame) -> bool {
        false
    }
    /// 日终归档暂时没有空位时，等待收据后再提交下一自然日。
    fn archive_backpressured(&self) -> bool {
        false
    }
    /// 远端兼容入口沿用增量；同进程消费者在这里选择直接移交冻结视图。
    fn stage_committed(&mut self, frames: CommittedFrames) -> Result<(), BatchError<Self::Error>> {
        let batch = frames
            .for_transport(self.session())
            .map_err(BatchError::Projection)?;
        self.stage_tick_batch(batch).map_err(BatchError::Stage)
    }
    fn stage_tick_batch(&mut self, batch: TickBatch) -> Result<(), Self::Error>;
    fn stage_civil(&mut self, update: CivilUpdate, barrier_paused: bool)
        -> Result<(), Self::Error>;

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn step_frame(&mut self) -> Result<std::sync::Arc<TickFrame>, StepFatal> {
        self.session_mut().step_frame()
    }

    /// 用于已有宿主故障注入，生产实现不得覆盖。
    fn enforce_budget(&self) -> bool {
        true
    }
}

/// 在权威会话上冻结完整批次后交接，而不是由异步消费者重读或修改会话。
pub fn run_cycle<P: DrivePort>(
    port: &mut P,
    permit: Permit,
    pause: PausePreferences,
) -> Result<CycleOutcome, CycleError<P::Error>> {
    port.session()
        .game()
        .require_healthy()
        .map_err(|error| CycleError::Advance {
            source: Box::new(error.into()),
            unpublished: None,
        })?;
    let started = port.now();
    let mut frames = Vec::with_capacity(permit.limit.min(64));
    for _ in 0..permit.limit {
        if port.command_pending() {
            break;
        }
        match port.session().civil_day_ready() {
            Ok(true) => break,
            Ok(false) => (),
            Err(source) => return Err(fault_with_prefix(port, source, frames)),
        }
        match port.step_frame() {
            Ok(frame) => {
                let finish = port.finish_batch(&frame);
                frames.push(frame);
                if finish {
                    break;
                }
            }
            Err(error) => return Err(fault_with_prefix(port, error.into(), frames)),
        }
        // 最少提交一个不可分割的 tick，然后才比较时间预算。
        if port.enforce_budget()
            && port.now().saturating_duration_since(started) >= MAX_BATCH_BUDGET
        {
            break;
        }
    }
    if !frames.is_empty() {
        let unpublished = CommittedRange::from_frames(&frames).expect("批次至少包含一个 tick");
        publish_frames(port, frames).map_err(|error| match error {
            BatchError::Projection(source) => CycleError::Batch {
                source,
                unpublished,
            },
            BatchError::Stage(error) => CycleError::Stage(error),
        })?;
    }

    while !port.command_pending() && !port.archive_backpressured() {
        match port.session().civil_day_ready() {
            Ok(false) => break,
            Ok(true) => (),
            Err(error) => {
                return Err(CycleError::Civil {
                    source: error.into(),
                    retryable: false,
                })
            }
        }
        let (update, paused) = match manual::commit_civil(port.session_mut(), pause) {
            Ok(outcome) => outcome,
            Err(source) => {
                let retryable = civil_is_retryable(port.session(), &source);
                return Err(CycleError::Civil { source, retryable });
            }
        };
        // 每个静点的稳定候选必须在继续下一自然日之前由 port 捕获并入队。
        port.stage_civil(update, paused)
            .map_err(CycleError::Stage)?;
        if paused {
            return Ok(CycleOutcome { paused: true });
        }
    }
    Ok(CycleOutcome::default())
}

pub(super) fn publish_frames<P: DrivePort>(
    port: &mut P,
    frames: Vec<std::sync::Arc<TickFrame>>,
) -> Result<(), BatchError<P::Error>> {
    port.session()
        .game()
        .require_healthy()
        .map_err(BatchError::Projection)?;
    port.stage_committed(CommittedFrames(frames))
}

/// 后续 step 可能已使会话失效。仅尝试发布本轮已冻结的成功前缀，首错不能被覆盖。
pub(super) fn publish_prefix<P: DrivePort>(
    port: &mut P,
    frames: Vec<std::sync::Arc<TickFrame>>,
) -> Option<CommittedRange> {
    let range = CommittedRange::from_frames(&frames)?;
    port.stage_committed(CommittedFrames(frames))
        .err()
        .map(|_| range)
}

fn fault_with_prefix<P: DrivePort>(
    port: &mut P,
    source: SessionError,
    frames: Vec<std::sync::Arc<TickFrame>>,
) -> CycleError<P::Error> {
    let unpublished = publish_prefix(port, frames);
    CycleError::Advance {
        source: Box::new(source),
        unpublished,
    }
}

#[cfg(test)]
mod tests;
