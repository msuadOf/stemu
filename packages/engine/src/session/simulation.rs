//! 单进程市场调用。调用方安排线程和唤醒，节拍、成交顺序与故障策略由共享权威决定。
//! 只给本席提供输入能力和已提交的只读结果，远程入口继续在自己的发布点投影增量。
use super::{
    authority::{self, Authority, AuthorityPort, HostFailure, ManualOutcome, PacingStatus},
    baseline::CapturedBaseline,
    protocol::{
        CivilBoundary, CivilUpdate, NativeTickBatch, NativeTrade, PausePreferences,
        PlayerTradeTimes, ProtocolSession, SaveCandidateKey, TickBatch,
    },
    publication::scope_observer_snapshot,
    replacement::{ReplacementPlan, RestoreSettings},
    runner::{BatchError, CommittedFrames, DrivePort, WakePlan, BASE_TICK_MS, MAX_BATCH_TICKS},
    CompanyCatalogViewError, InputReceipt, PersonalTradeHistoryPage, PersonalTradeHistoryRequest,
    ProcessedInputs, SessionError, SessionSetup, SharedSessionIngress,
};
use crate::{
    AccountId, EtfMarketView, Intent, SaveSlot, StabilizationFundView, StockId, StockSpec,
};
use libos::clock::Instant;
use std::sync::{Arc, Weak};

const PLAYER: AccountId = AccountId(0);

/// 与同一拍公开行情配套的 ETF、平准基金和节拍。按需读取，不生成整份行情快照。
#[derive(Debug, PartialEq)]
pub struct MarketStatus {
    pub tick: u64,
    pub seq: u64,
    pub day: u32,
    pub day_start_tick: u64,
    pub pacing: PacingStatus,
    pub etf_market: Option<EtfMarketView>,
    pub stabilization_fund: Option<StabilizationFundView>,
}

/// 只允许本地席位向本时间线的共同 ingress 直接提交。不能读出其他账户或控制市场。
#[derive(Clone)]
pub struct PlayerInput {
    source: SharedSessionIngress,
    timeline: Weak<()>,
}

impl PlayerInput {
    pub fn submit(&self, intent: Intent) -> Result<InputReceipt, SessionError> {
        self.source.submit_in(PLAYER, intent, Some(&self.timeline))
    }
}

/// 每个批次保留全部原帧，账户只代表批末。日界与下一交易日的首拍分别交出。
#[derive(Debug)]
pub enum MarketCommit {
    Ticks(NativeTickBatch),
    Civil(Box<CivilUpdate>),
}

#[derive(Debug, thiserror::Error)]
pub enum SimulationError {
    #[error(transparent)]
    Rejected(#[from] SessionError),
    #[error("市场推进失败 [{}] {}（{}）", .0.code, .0.message, .0.r#where)]
    Failed(Box<HostFailure>),
    #[error("已切换到第 {generation} 代，旧会话关闭失败：{detail}")]
    Replaced { generation: u64, detail: String },
}

pub struct Simulation {
    session: ProtocolSession,
    authority: Authority,
    pause: PausePreferences,
    generation: u64,
    timeline: Arc<()>,
    times: PlayerTradeTimes,
}

impl Simulation {
    pub fn new(setup: SessionSetup, seed: u64) -> Result<Self, SessionError> {
        Ok(Self::start(ProtocolSession::new(setup, seed)?))
    }

    pub fn from_save(slot: SaveSlot) -> Result<Self, SessionError> {
        Ok(Self::start(ProtocolSession::restore_owned(slot)?))
    }

    fn start(session: ProtocolSession) -> Self {
        Self {
            authority: Authority::new(BASE_TICK_MS, session.tick(), Instant::now()),
            session,
            generation: 1,
            pause: PausePreferences::default(),
            timeline: Arc::new(()),
            times: PlayerTradeTimes::default(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn input(&self) -> PlayerInput {
        PlayerInput {
            source: self.session.shared_ingress(),
            timeline: Arc::downgrade(&self.timeline),
        }
    }

    pub fn processed_inputs(&self) -> &ProcessedInputs {
        self.session.processed_inputs()
    }

    pub fn baseline(&self) -> Result<CapturedBaseline, CompanyCatalogViewError> {
        CapturedBaseline::for_player(&self.session, self.authority.latest_failure().cloned())
    }

    pub fn at_open(&self) -> bool {
        self.session.game().is_at_pre_open_boundary()
    }

    pub fn pacing(&mut self) -> PacingStatus {
        self.authority
            .pacing_status(self.session.tick(), self.pause, Instant::now())
    }

    pub fn status(&mut self) -> MarketStatus {
        let (etf_market, stabilization_fund) = self.session.build_etf_and_stabilization_views();
        MarketStatus {
            tick: self.session.tick(),
            seq: self.session.seq(),
            day: self.session.day(),
            day_start_tick: self.session.day_start_tick(),
            pacing: self.pacing(),
            etf_market,
            stabilization_fund,
        }
    }

    pub fn recent_trades(&self) -> Vec<NativeTrade> {
        self.times.capture(&self.session)
    }

    pub fn player_trade_history(
        &self,
        request: PersonalTradeHistoryRequest,
    ) -> Result<PersonalTradeHistoryPage, SessionError> {
        self.session
            .game()
            .query_personal_trade_history(PLAYER, request)
    }

    /// 日结由管理端持有，存档包含全市场。只在显式保存或日结冻结时取不可变句柄。
    pub fn save_candidate(&self, key: &SaveCandidateKey) -> Result<Arc<SaveSlot>, SessionError> {
        self.session.take_save_candidate(key)
    }

    pub fn set_running(&mut self, running: bool) -> Result<(), SessionError> {
        self.authority
            .control_running(running, self.session.tick(), Instant::now(), None)
    }

    pub fn set_speed(&mut self, speed: f64) -> Result<(), SessionError> {
        self.authority
            .control_speed(speed, self.session.tick(), Instant::now(), None)
    }

    pub fn set_pause_preferences(&mut self, pause: PausePreferences) -> Result<(), SessionError> {
        self.pause = self.authority.control_pause(pause)?;
        Ok(())
    }

    pub fn wake_plan(&self) -> WakePlan {
        self.authority.cadence.wake_plan()
    }

    /// 只运行到期的一轮。固定倍速跳过已错过的时隙，MAX 继续沿用共享时间预算。
    pub fn drive(
        &mut self,
        accept: &mut impl FnMut(MarketCommit),
    ) -> Result<bool, SimulationError> {
        let Some(permit) = self.authority.cadence.begin_turn(Instant::now()) else {
            return Ok(false);
        };
        let pause = self.pause;
        let failure = authority::drive(
            &mut Turn {
                market: self,
                accept,
            },
            permit,
            pause,
        );
        if let Some(failure) = failure {
            return Err(self.stop(failure));
        }
        Ok(true)
    }

    pub fn step(&mut self, accept: &mut impl FnMut(MarketCommit)) -> Result<(), SimulationError> {
        let outcome = authority::manual_tick_without_update(&mut Turn {
            market: self,
            accept,
        });
        self.finish(outcome)
    }

    pub fn advance_day(
        &mut self,
        accept: &mut impl FnMut(MarketCommit),
    ) -> Result<CivilBoundary, SimulationError> {
        let pause = self.pause;
        let outcome = authority::complete_day(
            &mut Turn {
                market: self,
                accept,
            },
            pause,
            MAX_BATCH_TICKS,
            |update| update.boundary.clone(),
        );
        self.finish(outcome)
    }

    fn finish<T>(&mut self, outcome: ManualOutcome<T>) -> Result<T, SimulationError> {
        if let Some(failure) = outcome.failure {
            return Err(self.stop(failure));
        }
        outcome.result.map_err(SimulationError::Rejected)
    }

    fn stop(&mut self, failure: HostFailure) -> SimulationError {
        let failure = self
            .authority
            .fail(&self.session, self.generation, failure, Instant::now())
            .unwrap_or_else(|| {
                self.authority
                    .fatal_failure()
                    .expect("只有已锁存的永久故障不重复发布")
                    .clone()
            });
        SimulationError::Failed(Box::new(failure))
    }

    /// 先由调用者通过 advance_day 完成各日界玩法。成功后才撤销旧时间线的输入权。
    pub fn list_stock(
        &mut self,
        spec: StockSpec,
        founder_shares: u64,
    ) -> Result<StockId, SessionError> {
        self.authority.require_control(None)?;
        self.set_running(false)?;
        let id = self.session.list_stock(spec, &[(PLAYER, founder_shares)])?;
        self.timeline = Arc::new(());
        self.session.prepare_public_baseline();
        Ok(id)
    }

    /// 新局及新设置都准备好后才封存旧入口。清理失败也须明确报告已提交的代号。
    pub fn restore(&mut self, slot: SaveSlot) -> Result<(), SimulationError> {
        let plan = ReplacementPlan::prepare(self.generation)?;
        let next = ProtocolSession::restore_owned(slot)?;
        let mut settings = RestoreSettings::capture(&self.authority, self.pause);
        settings.running = false;
        let mut pacing = Authority::new(BASE_TICK_MS, next.tick(), Instant::now());
        settings.install(&mut pacing, next.tick(), Instant::now());
        next.prepare_public_baseline();
        plan.fence_retiring_ingress(self.generation, &self.session.shared_ingress())?;
        let retired = plan.commit(&mut self.session, &mut self.generation, next)?;
        self.authority = pacing;
        self.times = PlayerTradeTimes::default();
        self.timeline = Arc::new(());
        retired
            .shutdown()
            .map_err(|failure| SimulationError::Replaced {
                generation: self.generation,
                detail: format!("{failure:?}"),
            })?;
        Ok(())
    }

    pub fn shutdown(
        self,
    ) -> Result<super::SessionShutdownReport, crate::runtime::world::ShutdownFailure> {
        self.session.shutdown()
    }
}

/// 私有推进借用不向本席调用者泄露 ProtocolSession 的管理权限。
struct Turn<'a, F> {
    market: &'a mut Simulation,
    accept: &'a mut F,
}

impl<F: FnMut(MarketCommit)> DrivePort for Turn<'_, F> {
    type Error = Box<HostFailure>;

    fn session(&self) -> &ProtocolSession {
        &self.market.session
    }
    fn session_mut(&mut self) -> &mut ProtocolSession {
        &mut self.market.session
    }
    fn command_pending(&self) -> bool {
        false
    }

    fn stage_committed(&mut self, frames: CommittedFrames) -> Result<(), BatchError<Self::Error>> {
        let batch = frames
            .for_player(self.session())
            .map_err(BatchError::Projection)?;
        (self.accept)(MarketCommit::Ticks(batch));
        Ok(())
    }

    fn stage_tick_batch(&mut self, _: TickBatch) -> Result<(), Self::Error> {
        unreachable!("直接提交不经过远程增量编码")
    }

    fn stage_civil(&mut self, mut update: CivilUpdate, _: bool) -> Result<(), Self::Error> {
        self.market.times.record_day(&self.market.session, &update);
        scope_observer_snapshot(&mut update.refresh.snapshot, Some(PLAYER));
        (self.accept)(MarketCommit::Civil(Box::new(update)));
        Ok(())
    }
}

impl<F: FnMut(MarketCommit)> AuthorityPort for Turn<'_, F> {
    fn authority(&mut self) -> &mut Authority {
        &mut self.market.authority
    }
    fn archive_blocked(&self) -> bool {
        false
    }
}
