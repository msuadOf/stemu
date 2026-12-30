//! 进程内的本地席位。接收与确认分开，UI 线程不等待 actor，也无需重建传输增量。
//! 每次恢复或挂牌安装独立收件箱。旧投递任务即使晚到，也只能写入旧收件箱。

use crate::actor::delivery::{AckEndpoint, ControlReply, Packet, SessionOutput, Timeline};
use crate::actor::{HostFailure, RestoreResult, SessionHandles, SessionManager};
use engine::session::protocol::{
    CivilUpdate, NativeTickBatch, PlayerTradeTimes, ProtocolSession, TickBatch, TickFrame,
};
use engine::session::publication::{self, scope_observer_snapshot};
use engine::session::runner::CommittedFrames;
use engine::session::StepFatal;
use engine::{AccountId, SaveSlot, SessionSetup};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::{mpsc, oneshot};

/// 只能确认本收件箱按序交付的事件。挂牌会改变时间线，即使 generation 不变。
#[derive(Debug, Clone)]
pub struct NativeCursor {
    timeline: Arc<str>,
    lease: u64,
    ordinal: u64,
    rejectable: bool,
}

impl NativeCursor {
    pub fn ordinal(&self) -> u64 {
        self.ordinal
    }
    pub fn lease(&self) -> u64 {
        self.lease
    }
}

/// Tick、Civil 和可恢复故障消费成功后需要调用 [NativeObserver::accept]。
#[derive(Debug)]
pub enum NativeEvent {
    Tick {
        batch: NativeTickBatch,
        cursor: NativeCursor,
    },
    Civil {
        update: Box<CivilUpdate>,
        cursor: NativeCursor,
    },
    Failure {
        failure: Box<HostFailure>,
        cursor: Option<NativeCursor>,
    },
    Gap {
        through: u64,
    },
    Baseline(Box<RestoreResult>),
}

struct Message {
    lease: u64,
    event: NativeEvent,
}

struct Inbox {
    timeline: Arc<str>,
    endpoint: AckEndpoint,
    events: mpsc::Receiver<Message>,
}

// 只有启动、读档和挂牌会换收件箱。连续换代时保留最新一个，逐拍投递和 ACK 不接触此锁。
type Replacement = Arc<Mutex<Option<Inbox>>>;

#[derive(Clone, Default)]
struct LocalOutput {
    replacement: Replacement,
    sender: Option<mpsc::Sender<Message>>,
    // 仅权威端更新索引。投递任务使用独立的空值，绑定新时间线不会抹掉同局历史。
    trade_times: PlayerTradeTimes,
}

impl LocalOutput {
    fn send(&self, lease: u64, event: NativeEvent) -> Result<(), String> {
        self.sender
            .as_ref()
            .ok_or("观察端尚未绑定时间线")?
            .try_send(Message { lease, event })
            .map_err(|err| format!("原生观察端无法接收事件：{err}"))
    }
}

impl SessionOutput for LocalOutput {
    const DRAIN_AFTER_BASELINE: bool = true;
    type Batch = NativeTickBatch;

    fn scope_snapshot(snapshot: &mut engine::Snapshot) {
        scope_observer_snapshot(snapshot, Some(AccountId(0)));
    }

    #[cfg(feature = "host-parity")]
    fn scope_step_reply(update: &mut engine::session::protocol::EngineUpdate) {
        publication::scope_observer_update(update, Some(AccountId(0)));
    }

    fn trade_times(&mut self) -> Option<&mut PlayerTradeTimes> {
        Some(&mut self.trade_times)
    }

    fn bind(&self, source: &Timeline, endpoint: &AckEndpoint) -> Self {
        // 每条时间线的待确认消息受 ObserverPump 限制。另给 gap 和 terminal 各留一个位置。
        let (sender, events) = mpsc::channel(publication::OBSERVER_IN_FLIGHT_LIMIT.get() + 2);
        let inbox = Inbox {
            timeline: Arc::clone(&source.timeline_id),
            endpoint: endpoint.clone(),
            events,
        };
        let retired = self
            .replacement
            .lock()
            .expect("观察收件箱锁已中毒")
            .replace(inbox);
        drop(retired);
        Self {
            replacement: Arc::clone(&self.replacement),
            sender: Some(sender),
            trade_times: Default::default(),
        }
    }

    fn project(
        frames: CommittedFrames,
        session: &ProtocolSession,
    ) -> Result<Self::Batch, StepFatal> {
        frames.for_player(session)
    }

    fn from_wire(batch: TickBatch, session: &ProtocolSession) -> Result<Self::Batch, StepFatal> {
        // 仅显式要求兼容命令回执时同时有 wire 批次。观察仍复用该发布点的冻结版本。
        let runtime =
            session
                .published_player_runtime()
                .ok_or_else(|| StepFatal::InvariantViolation {
                    location: "native_host.observer".into(),
                    description: "已提交批次缺少对应的公开运行版本".into(),
                })?;
        Ok(NativeTickBatch {
            frames: batch.frames,
            runtime,
        })
    }

    fn frames(batch: &Self::Batch) -> &[Arc<TickFrame>] {
        &batch.frames
    }

    fn emit(
        &self,
        source: &Timeline,
        packet: Packet<Self::Batch>,
        ordinal: Option<u64>,
        lease: Option<u64>,
    ) -> Result<(), String> {
        let lease = lease.ok_or("原生投递缺少观察租约")?;
        let cursor = ordinal.map(|ordinal| NativeCursor {
            timeline: Arc::clone(&source.timeline_id),
            lease,
            ordinal,
            rejectable: !matches!(&packet, Packet::Failure(_)),
        });
        let event = match packet {
            Packet::Tick(batch) => NativeEvent::Tick {
                batch,
                cursor: cursor.ok_or("行情缺少发布序号")?,
            },
            Packet::Civil(mut update) => {
                Self::scope_snapshot(&mut update.refresh.snapshot);
                NativeEvent::Civil {
                    update,
                    cursor: cursor.ok_or("日界缺少发布序号")?,
                }
            }
            Packet::Failure(payload) => NativeEvent::Failure {
                failure: Box::new(payload.failure),
                cursor,
            },
        };
        self.send(lease, event)
    }

    fn gap(&self, _source: &Timeline, through: u64, lease: u64) -> Result<(), String> {
        self.send(lease, NativeEvent::Gap { through })
    }
}

struct BaselineCursor {
    generation: u64,
    lease: u64,
    ordinal: u64,
}

impl BaselineCursor {
    fn read(baseline: &RestoreResult) -> Result<Self, String> {
        let parse = |name: &str, value: &str| {
            value
                .parse::<u64>()
                .map_err(|err| format!("基线 {name} 无效：{value}，{err}"))
        };
        Ok(Self {
            generation: parse("generation", &baseline.generation)?,
            lease: parse("observer_lease", &baseline.observer_lease)?,
            ordinal: parse("publication_ordinal", &baseline.publication_ordinal)?,
        })
    }
}

type Refresh = oneshot::Receiver<Result<Box<RestoreResult>, String>>;

#[derive(Clone, Copy)]
enum Gap {
    // 通道溢出前已经交付的事件仍需逐一接纳。
    Overflow,
    // 本地确认无法应用的事件及其后续增量全部失效。
    Rejected { from: u64 },
}

/// 一个 NativeObserver 与一个会话绑定。运行时只移动事件，冷路径换代时切换收件箱及确认端点。
pub struct NativeObserver {
    session_id: String,
    handles: Arc<SessionHandles>,
    runtime: tokio::runtime::Handle,
    replacement: Replacement,
    inbox: Inbox,
    lease: u64,
    received: u64,
    accepted: u64,
    ack_error: Arc<OnceLock<String>>,
    release_pending: bool,
    release_reply: Option<ControlReply>,
    refresh: Option<Refresh>,
    gap: Option<Gap>,
    terminal: bool,
}

impl NativeObserver {
    /// 创建暂停中的会话，并返回已对齐观察游标的首个公开基线。
    pub async fn connect(
        manager: &SessionManager,
        setup: SessionSetup,
        seed: u64,
    ) -> Result<(Self, RestoreResult), String> {
        let game = ProtocolSession::new(setup, seed).map_err(|error| error.to_string())?;
        Self::open(manager, game).await
    }

    /// 在独立的新会话中打开日终档。初始状态为暂停，旧会话的观察游标与成交时间不沿用。
    pub async fn from_save(
        manager: &SessionManager,
        slot: SaveSlot,
    ) -> Result<(Self, RestoreResult), String> {
        let game = ProtocolSession::restore_owned(slot).map_err(|error| error.to_string())?;
        game.prepare_public_baseline();
        Self::open(manager, game).await
    }

    async fn open(
        manager: &SessionManager,
        game: ProtocolSession,
    ) -> Result<(Self, RestoreResult), String> {
        let output = LocalOutput::default();
        let replacement = Arc::clone(&output.replacement);
        let id = manager
            .start_session(game, output)
            .await
            .map_err(|e| e.to_string())?;
        let handles = manager
            .lookup(&id)
            .await
            .ok_or_else(|| format!("找不到新会话 {id}"))?;
        let open = async {
            let inbox = replacement
                .lock()
                .expect("观察收件箱锁已中毒")
                .take()
                .ok_or("启动时未绑定观察收件箱")?;
            let baseline = handles
                .query_baseline(inbox.endpoint.generation)
                .await
                .map_err(|e| e.to_string())?;
            let mut observer = Self {
                session_id: id.clone(),
                handles,
                runtime: tokio::runtime::Handle::current(),
                replacement,
                inbox,
                lease: 0,
                received: 0,
                accepted: 0,
                ack_error: Arc::new(OnceLock::new()),
                release_pending: false,
                release_reply: None,
                refresh: None,
                gap: None,
                terminal: false,
            };
            observer.install_baseline(&baseline).await?;
            Ok((observer, baseline))
        }
        .await;
        if let Err(error) = &open {
            if let Some(handles) = manager.remove(&id).await {
                if let Err(stop) = handles.shutdown().await {
                    return Err(format!("{error}；关闭未完成启动的会话失败：{stop}"));
                }
            }
        }
        open
    }

    pub fn handles(&self) -> &Arc<SessionHandles> {
        &self.handles
    }
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    pub fn generation(&self) -> u64 {
        self.inbox.endpoint.generation
    }
    pub fn is_refreshing(&self) -> bool {
        self.refresh.is_some()
    }

    /// restore 或 list_stock 成功后安装返回的基线。若围栏失效，保持暂停并按已提交的
    /// generation 重新 query_baseline，核对 timeline_id 和目录后重试本方法，不重复提交市场命令。
    pub async fn install_baseline(&mut self, baseline: &RestoreResult) -> Result<(), String> {
        let cursor = BaselineCursor::read(baseline)?;
        // 只有 authority 已接纳的围栏才能改动本地游标。重复提交旧基线不得回退已确认序号。
        let switching = self.inbox.timeline.as_ref() != baseline.timeline_id;
        let reinstalling = !switching && self.lease != 0;
        if reinstalling
            && (cursor.lease != self.lease
                || cursor.ordinal != self.accepted
                || self.received != self.accepted)
        {
            return Err("同一时间线不能跳过未接纳的事件，请使用 request_refresh".into());
        }
        let timeline = if switching {
            Arc::from(baseline.timeline_id.as_str())
        } else {
            Arc::clone(&self.inbox.timeline)
        };
        self.handles
            .resume_on_timeline(
                cursor.generation,
                Some(timeline),
                cursor.lease,
                cursor.ordinal,
            )
            .await?;
        // 同一切点已经安装。保留刷新控制状态，让下一次 try_recv 按约放行当前租约。
        if reinstalling {
            return Ok(());
        }
        if switching {
            let next = self
                .replacement
                .lock()
                .expect("观察收件箱锁已中毒")
                .take_if(|inbox| {
                    inbox.timeline.as_ref() == baseline.timeline_id
                        && inbox.endpoint.generation == cursor.generation
                })
                .ok_or("基线与最新观察收件箱的时间线或世代不符")?;
            self.inbox = next;
        }
        self.refresh = None;
        self.release_pending = false;
        self.release_reply = None;
        self.terminal = false;
        self.reset_position(&cursor);
        Ok(())
    }

    fn reset_position(&mut self, cursor: &BaselineCursor) {
        self.ack_error = Arc::new(OnceLock::new());
        self.lease = cursor.lease;
        self.received = cursor.ordinal;
        self.accepted = cursor.ordinal;
        self.gap = None;
    }

    fn release_baseline(&mut self) -> Result<(), String> {
        if self.release_pending {
            match self.inbox.endpoint.hold(self.lease, false) {
                Ok(reply) => self.release_reply = Some(reply),
                Err(_) if self.inbox.endpoint.terminated() => (),
                Err(error) => return Err(error),
            }
            self.release_pending = false;
        }
        Ok(())
    }

    /// 非阻塞按序取走一个事件。Tick、Civil 和可恢复故障应用后显式确认。
    /// 收到 Baseline 时先安装完整基线，再次调用本方法表示已安装，可以放行后续消息。
    pub fn try_recv(&mut self) -> Result<Option<NativeEvent>, String> {
        if self.terminal {
            return Ok(None);
        }
        self.release_baseline()?;
        self.check_replies()?;
        let ready = self
            .refresh
            .as_mut()
            .and_then(|refresh| match refresh.try_recv() {
                Ok(result) => Some(result),
                Err(oneshot::error::TryRecvError::Empty) => None,
                Err(oneshot::error::TryRecvError::Closed) => {
                    Some(Err("观察恢复任务异常结束".into()))
                }
            });
        if let Some(Gap::Rejected { from }) = self.gap {
            if matches!(ready, Some(Ok(_))) {
                // 新租约已经挂起且尚未放行。此时清空失效的旧队列，给新窗口腾出完整空间。
                // terminal 独立锁存在 endpoint，下面会连同不可用的发布范围一起报告。
                while let Ok(message) = self.inbox.events.try_recv() {
                    debug_assert!(
                        message.lease == self.lease
                            || matches!(message.event, NativeEvent::Failure { cursor: None, .. })
                    );
                }
            }
            if let Some(failure) = self.inbox.endpoint.rejected_terminal(from) {
                self.terminal = true;
                self.refresh = None;
                return Ok(Some(NativeEvent::Failure {
                    failure: Box::new(failure),
                    cursor: None,
                }));
            }
            if ready.is_none() {
                return Ok(None);
            }
        }
        if let Some(result) = ready {
            self.refresh = None;
            match result {
                Ok(baseline) => {
                    let cursor = BaselineCursor::read(&baseline)?;
                    if self.gap.is_none() && cursor.ordinal != self.accepted {
                        return Err("主动刷新切点与已接纳的事件不一致".into());
                    }
                    self.reset_position(&cursor);
                    self.release_pending = true;
                    return Ok(Some(NativeEvent::Baseline(baseline)));
                }
                // Gap 和 terminal 仍在原收件箱中，先交付成功前缀再报告对应事件。
                Err(error) if error == "OBSERVER_GAP" || self.inbox.endpoint.terminated() => {
                    if matches!(self.gap, Some(Gap::Rejected { .. })) {
                        return Ok(None);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        loop {
            let message = match self.inbox.events.try_recv() {
                Ok(message) => message,
                Err(mpsc::error::TryRecvError::Empty) => return Ok(None),
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    return Err("当前观察通道已断开".into())
                }
            };
            if matches!(message.event, NativeEvent::Failure { cursor: None, .. }) {
                self.terminal = true;
                self.refresh = None;
                return Ok(Some(message.event));
            }
            if message.lease != self.lease {
                continue;
            }
            match &message.event {
                NativeEvent::Tick { cursor, .. }
                | NativeEvent::Civil { cursor, .. }
                | NativeEvent::Failure {
                    cursor: Some(cursor),
                    ..
                } => {
                    if cursor.ordinal <= self.received {
                        continue;
                    }
                    if self.received.checked_add(1) != Some(cursor.ordinal) {
                        return Err(format!(
                            "观察序号不连续：{} 后收到 {}",
                            self.received, cursor.ordinal
                        ));
                    }
                    self.received = cursor.ordinal;
                }
                NativeEvent::Gap { .. } => {
                    self.refresh = None;
                    self.gap = Some(Gap::Overflow);
                }
                _ => (),
            }
            return Ok(Some(message.event));
        }
    }

    fn check_next(&self, cursor: &NativeCursor) -> Result<(), String> {
        if matches!(self.gap, Some(Gap::Rejected { .. })) {
            return Err("已拒收的观察序列不能继续接纳，请等待新基线".into());
        }
        if !Arc::ptr_eq(&cursor.timeline, &self.inbox.timeline) || cursor.lease != self.lease {
            return Err("观察游标不属于当前时间线或租约".into());
        }
        if cursor.ordinal != self.accepted.checked_add(1).ok_or("确认游标已耗尽")?
            || cursor.ordinal > self.received
        {
            return Err("只能按顺序确认已经收到的事件".into());
        }
        Ok(())
    }

    /// 只确认调用方已处理的事件。控制队列独立于市场命令，确认结果在下一次 try_recv 检查。
    pub fn accept(&mut self, cursor: NativeCursor) -> Result<(), String> {
        self.check_next(&cursor)?;
        match self
            .inbox
            .endpoint
            .ack(cursor.lease, cursor.ordinal, &self.ack_error)
        {
            Ok(()) => (),
            // terminal 交付后不再有额度等待者，已消费前缀仍可在本地完成确认。
            Err(error) if error == "OBSERVER_CLOSED" && self.inbox.endpoint.terminated() => (),
            Err(error) => return Err(error),
        }
        self.accepted = cursor.ordinal;
        Ok(())
    }

    fn check_replies(&mut self) -> Result<(), String> {
        if self.gap.is_none() && !self.inbox.endpoint.terminated() {
            if let Some(error) = self.ack_error.get() {
                return Err(error.clone());
            }
        }
        if let Some(reply) = &mut self.release_reply {
            let result = match reply.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => return Ok(()),
                Err(oneshot::error::TryRecvError::Closed) if self.inbox.endpoint.terminated() => {
                    Ok(())
                }
                Err(oneshot::error::TryRecvError::Closed) => Err("观察控制回执通道已关闭".into()),
            };
            self.release_reply = None;
            result?;
        }
        Ok(())
    }

    /// 仅当下一条未确认的 Tick 或 Civil 无法应用时调用。显式废弃其后所有旧增量，
    /// 取消等待旧 ACK 的主动刷新，从权威基线恢复。若挂起失败，可用 request_refresh 重试。
    pub fn reject_and_refresh(&mut self, cursor: NativeCursor) -> Result<(), String> {
        self.check_next(&cursor)?;
        if self.terminal || !cursor.rejectable {
            return Err("不能通过拒收行情跳过故障".into());
        }
        self.gap = Some(Gap::Rejected {
            from: cursor.ordinal,
        });
        self.refresh = None;
        self.request_refresh()
    }

    /// 主动刷新时继续取出并接纳切点前的所有事件，随后收到 Baseline。
    /// 仅在已交付 Gap 或显式拒收损坏的增量后，才跳到缺口后的权威快照。
    pub fn request_refresh(&mut self) -> Result<(), String> {
        if self.refresh.is_some() {
            return Ok(());
        }
        if self.terminal {
            return Err("终止后的观察只能通过换代恢复".into());
        }
        if self.inbox.endpoint.terminated() {
            // 已有终止首错等待交付，不能让刷新回执覆盖它。
            return Ok(());
        }
        if matches!(self.gap, Some(Gap::Overflow)) && self.received != self.accepted {
            return Err("恢复缺口前，需要先接纳已经收到的事件".into());
        }
        self.release_baseline()?;
        let lease = self
            .inbox
            .endpoint
            .lease()
            .checked_add(1)
            .ok_or("观察租约已耗尽")?;
        let endpoint = self.inbox.endpoint.clone();
        let held = if self.gap.is_some() {
            match endpoint.hold(lease, true) {
                Ok(reply) => Some(reply),
                Err(_) if endpoint.terminated() => return Ok(()),
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let generation = self.generation();
        let handles = Arc::clone(&self.handles);
        let timeline = Arc::clone(&self.inbox.timeline);
        let (tx, rx) = oneshot::channel();
        self.refresh = Some(rx);
        self.runtime.spawn(async move {
            let result = capture(&handles, generation, timeline, lease, &endpoint, held).await;
            // 接收端可能已完成换代，此时无需再安装旧收件箱的基线。
            let _ = tx.send(result);
        });
        Ok(())
    }
}

async fn capture(
    handles: &SessionHandles,
    generation: u64,
    timeline: Arc<str>,
    lease: u64,
    endpoint: &AckEndpoint,
    held: Option<ControlReply>,
) -> Result<Box<RestoreResult>, String> {
    let gap = held.is_some();
    if let Some(held) = held {
        held.await.map_err(|_| "挂起观察时通道已关闭")??;
    }
    // 捕获与安装之间市场仍在推进。若旧租约已经送出更晚的数据，换一个切点再试。
    for _ in 0..16 {
        let mut baseline = handles
            .query_baseline(generation)
            .await
            .map_err(|e| e.to_string())?;
        let cursor = BaselineCursor::read(&baseline)?;
        let expected = if gap { lease } else { lease - 1 };
        if cursor.generation != generation
            || baseline.timeline_id != timeline.as_ref()
            || cursor.lease != expected
        {
            return Err("恢复期间观察身份发生变化".into());
        }
        let result = if gap {
            handles
                .resume_on_timeline(
                    generation,
                    Some(Arc::clone(&timeline)),
                    lease,
                    cursor.ordinal,
                )
                .await
        } else {
            endpoint
                .pause_after(lease, cursor.ordinal)?
                .await
                .map_err(|_| "等待观察切点时通道已关闭")?
        };
        match result {
            Ok(()) => {
                baseline.observer_lease = lease.to_string();
                return Ok(Box::new(baseline));
            }
            Err(error) if error.starts_with("OBSERVER_BASELINE_STALE") => continue,
            Err(error) => return Err(error),
        }
    }
    Err("观察基线连续 16 次过期，请暂停市场后重试".into())
}
