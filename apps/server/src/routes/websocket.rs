use super::*;

#[derive(Default)]
struct WsHeartbeat {
    sequence: u64,
    outstanding: Option<(Vec<u8>, tokio::time::Instant)>,
}

impl WsHeartbeat {
    fn ping(&mut self, now: tokio::time::Instant) -> Option<Vec<u8>> {
        if self.outstanding.is_some() {
            return None;
        }
        self.sequence = self.sequence.wrapping_add(1);
        let payload = self.sequence.to_be_bytes().to_vec();
        self.outstanding = Some((payload.clone(), now + Duration::from_secs(10)));
        Some(payload)
    }

    fn pong(&mut self, payload: &[u8]) {
        if self
            .outstanding
            .as_ref()
            .is_some_and(|(expected, deadline)| {
                expected == payload && tokio::time::Instant::now() < *deadline
            })
        {
            self.outstanding = None;
        }
    }

    fn deadline(&self) -> Option<tokio::time::Instant> {
        self.outstanding.as_ref().map(|(_, deadline)| *deadline)
    }
}

#[cfg(test)]
mod heartbeat_tests;

/// WebSocket 只驱动已注册的共享观察端，不缓存另一份行情队列。
struct WsPublisherConnection {
    observer_protocol_v2: bool,
    binary_ticks: bool,
    terminal: std::sync::Arc<std::sync::OnceLock<crate::actor::ObserverTerminal>>,
    terminal_delivery: engine::session::publication::lifecycle::TerminalDelivery,
    lifecycle: engine::session::publication::lifecycle::ObserverLifecycle,
    delivery: DeliveryMode,
    timeline_generation: u64,
    pump: ObserverPump<crate::actor::ScopedEngineUpdate>,
    initial_orders: Option<Vec<engine::session::protocol::PlayerWorkingOrder>>,
    awaiting_resync: bool,
    delivered_failure: Option<crate::actor::HostFailure>,
}

#[derive(Debug, PartialEq, Eq)]
enum TransportAcknowledgement {
    Accepted,
    StaleLease,
    InvalidOrdinal,
}

enum FrameAction {
    Frame {
        ordinal: u64,
        update: PublisherFrame,
    },
    Failure(u64, crate::actor::HostFailure),
    Terminal {
        failure: crate::actor::HostFailure,
        missing: Option<(u64, u64)>,
    },
    Resync(&'static str),
    Ignored,
    Empty,
    Closed,
}

impl WsPublisherConnection {
    fn attach(
        delivery: DeliveryMode,
        attachment: crate::actor::ObservationAttachment,
    ) -> (Self, crate::actor::PublicBaseline) {
        let crate::actor::ObservationAttachment {
            baseline,
            observer,
            initial_orders,
            terminal,
        } = attachment;
        let mut lifecycle = engine::session::publication::lifecycle::ObserverLifecycle::default();
        let lease = lifecycle.hold(baseline.timeline_generation);
        lifecycle.fence(lease, 0);
        lifecycle.release(lease);
        let connection = Self {
            observer_protocol_v2: false,
            binary_ticks: false,
            terminal,
            terminal_delivery: Default::default(),
            lifecycle,
            delivery,
            timeline_generation: baseline.timeline_generation,
            pump: ObserverPump::new(
                observer,
                engine::session::publication::OBSERVER_IN_FLIGHT_LIMIT,
            ),
            initial_orders,
            awaiting_resync: baseline
                .failure
                .as_ref()
                .is_some_and(|failure| !failure.recoverable),
            delivered_failure: baseline.failure.clone(),
        };
        (connection, baseline)
    }

    /// 换观察流保留租约计数，使同代旧 socket 完成回执不能归入新流。
    fn continue_lease_from(&mut self, previous: &mut Self) {
        self.observer_protocol_v2 = previous.observer_protocol_v2;
        self.binary_ticks = previous.binary_ticks;
        self.lifecycle = std::mem::take(&mut previous.lifecycle);
        let lease = self.lifecycle.hold(self.timeline_generation);
        assert!(self.lifecycle.fence(lease, 0));
        assert!(self.lifecycle.release(lease));
    }

    fn acknowledge_transport(
        &mut self,
        lease: engine::session::publication::lifecycle::ObserverLease,
        ordinal: u64,
    ) -> TransportAcknowledgement {
        if !self.lifecycle.is_current(lease) {
            return TransportAcknowledgement::StaleLease;
        }
        if !self.lifecycle.flushed(lease, ordinal) {
            return TransportAcknowledgement::InvalidOrdinal;
        }
        if matches!(self.pump.acknowledge(ordinal), Ok(true)) {
            TransportAcknowledgement::Accepted
        } else {
            TransportAcknowledgement::InvalidOrdinal
        }
    }

    fn release_fenced(
        &mut self,
        cut: &mut ObserverCutState,
        capture: u64,
        generation: u64,
        lease: u64,
        ordinal: u64,
    ) -> bool {
        let identity = engine::session::publication::lifecycle::ObserverLease { generation, lease };
        ordinal == 0
            && self.lifecycle.is_current(identity)
            && cut
                .lifecycle
                .current()
                .is_some_and(|value| value.generation == generation && value.lease == capture)
            && cut.release(capture)
    }

    fn take_terminal(&mut self, cannot_drain: bool) -> Option<FrameAction> {
        let terminal = self.terminal.get()?;
        let missing = self.terminal_delivery.take(
            self.pump.terminal_readiness(terminal.through),
            cannot_drain,
            self.lifecycle.evidence().sent,
            terminal.through,
        )?;
        Some(FrameAction::Terminal {
            failure: terminal.failure.clone(),
            missing,
        })
    }

    fn poll(&mut self) -> FrameAction {
        if let Some(action) = self.take_terminal(false) {
            return action;
        }
        match self.pump.poll() {
            PumpRead::Ready(PublicationRead::Item { ordinal, value }) => {
                let update = value.into_projected(&mut self.initial_orders);
                self.classify(ordinal, update)
            }
            PumpRead::Ready(PublicationRead::NeedsBaseline { .. }) => {
                if let Some(action) = self.take_terminal(true) {
                    return action;
                }
                self.awaiting_resync = true;
                FrameAction::Resync("event_stream_lagged")
            }
            PumpRead::Ready(PublicationRead::Empty) | PumpRead::CreditBlocked => FrameAction::Empty,
            PumpRead::Ready(PublicationRead::Closed) => FrameAction::Closed,
        }
    }

    fn classify(&mut self, ordinal: u64, update: PublisherFrame) -> FrameAction {
        if update.timeline_generation != self.timeline_generation {
            self.awaiting_resync = true;
            return FrameAction::Resync("timeline_changed");
        }
        if let Some(failure) = update.failure.as_ref() {
            if self
                .delivered_failure
                .as_ref()
                .is_some_and(|first| !first.recoverable)
            {
                return FrameAction::Ignored;
            }
            return FrameAction::Failure(ordinal, failure.clone());
        }
        if update.timeline_generation != self.timeline_generation {
            self.awaiting_resync = true;
            return FrameAction::Resync("timeline_changed");
        }
        if self.awaiting_resync || update.update.is_none() {
            return FrameAction::Ignored;
        }
        FrameAction::Frame { ordinal, update }
    }

    fn failure_delivered(&mut self, failure: crate::actor::HostFailure) {
        if self
            .delivered_failure
            .as_ref()
            .is_some_and(|first| !first.recoverable)
        {
            return;
        }
        self.awaiting_resync = !failure.recoverable;
        self.delivered_failure = Some(failure);
    }

    async fn wait_push_or_barrier(&mut self, held: bool) -> FrameAction {
        loop {
            let epoch = self.pump.signal().load();
            let observer_closed = self.pump.signal().is_closed();
            if let Some(action) = self.take_terminal(held || self.awaiting_resync) {
                return action;
            }
            if !held
                && !self.awaiting_resync
                && self.pump.should_poll(
                    self.delivery == DeliveryMode::Push || self.terminal.get().is_some(),
                )
            {
                match self.poll() {
                    FrameAction::Empty => {}
                    FrameAction::Ignored => continue,
                    action => return action,
                }
            }
            if observer_closed {
                // This observer can no longer wake us. Keep the socket receptive
                // to commands (including Resync) instead of polling a closed signal.
                return std::future::pending().await;
            }
            self.pump.signal().wait_for_change(epoch).await;
        }
    }

    async fn deliver(&mut self, sender: &mut WsSender, action: FrameAction) -> bool {
        match action {
            FrameAction::Frame { ordinal, update } => {
                if let Err(error) = self.pump.record_sent(ordinal) {
                    warn!(?error, "ws: invalid shared publisher ordinal");
                    return false;
                }
                let lease = self.lifecycle.current().expect("WS 观察流必须持有 lease");
                self.lifecycle.sent(lease, ordinal);
                if !send_publisher_frame(
                    sender,
                    &update,
                    self.observer_protocol_v2.then_some((lease.lease, ordinal)),
                    self.binary_ticks,
                )
                .await
                {
                    return false;
                }
                // socket flush 只释放传输 credit，不声称浏览器已经接纳。
                let acknowledged = self.acknowledge_transport(lease, ordinal)
                    == TransportAcknowledgement::Accepted;
                if !acknowledged {
                    warn!("ws: publisher transport did not confirm its current lease ordinal");
                }
                acknowledged
            }
            FrameAction::Terminal { failure, missing } => {
                let lease = self
                    .lifecycle
                    .current()
                    .expect("terminal 必须有真实观察租约");
                let delivered = if self.observer_protocol_v2 {
                    let payload = serde_json::json!({ "ObserverTerminal": { "timeline_generation": self.timeline_generation.to_string(),
                        "observer_lease": lease.lease.to_string(), "missing": missing.map(|(from, through)| serde_json::json!({"from":from.to_string(),"through":through.to_string()})), "failure": failure } });
                    sender
                        .send(axum::extract::ws::Message::Text(payload.to_string()))
                        .await
                        .is_ok()
                } else {
                    if missing.is_some()
                        && !send_resync_required(sender, "terminal_prefix_missing", None).await
                    {
                        return false;
                    }
                    send_host_failure(sender, failure.clone()).await
                };
                self.failure_delivered(failure);
                delivered
            }
            FrameAction::Failure(ordinal, failure) => {
                if self.pump.record_sent(ordinal).is_err() {
                    return false;
                }
                let lease = self.lifecycle.current().expect("有序故障必须持有观察租约");
                if !self.lifecycle.sent(lease, ordinal) {
                    return false;
                }
                let delivered = if self.observer_protocol_v2 {
                    let payload = serde_json::json!({"PublicationFailure": {"timeline_generation":lease.generation.to_string(),
                        "observer_lease":lease.lease.to_string(),"publication_ordinal":ordinal.to_string(),"failure":failure}});
                    sender
                        .send(axum::extract::ws::Message::Text(payload.to_string()))
                        .await
                        .is_ok()
                } else {
                    send_host_failure(sender, failure.clone()).await
                };
                if !delivered
                    || self.acknowledge_transport(lease, ordinal)
                        != TransportAcknowledgement::Accepted
                {
                    return false;
                }
                self.failure_delivered(failure);
                true
            }
            FrameAction::Resync(reason) => send_resync_required(sender, reason, None).await,
            FrameAction::Ignored => true,
            FrameAction::Closed => false,
            FrameAction::Empty => sender
                .send(axum::extract::ws::Message::Text(
                    serde_json::json!({ "FrameEmpty": {} }).to_string(),
                ))
                .await
                .is_ok(),
        }
    }
}

/// WS 切面是当前连接的租约；每条新观察流使用自己的 0 号基线。
#[derive(Default)]
struct ObserverCutState {
    lifecycle: engine::session::publication::lifecycle::ObserverLifecycle,
}

impl ObserverCutState {
    fn begin(&mut self, generation: u64) -> u64 {
        self.lifecycle.hold(generation).lease
    }
    fn matches(&self, id: u64, generation: u64, ordinal: u64) -> bool {
        ordinal == 0
            && self.lifecycle.is_held()
            && self
                .lifecycle
                .is_current(engine::session::publication::lifecycle::ObserverLease {
                    generation,
                    lease: id,
                })
    }
    fn accept(&mut self, id: u64, generation: u64, ordinal: u64, endpoint_accepted: bool) -> bool {
        self.matches(id, generation, ordinal)
            && endpoint_accepted
            && self.lifecycle.fence(
                engine::session::publication::lifecycle::ObserverLease {
                    generation,
                    lease: id,
                },
                ordinal,
            )
    }
    fn release(&mut self, id: u64) -> bool {
        let Some(lease) = self.lifecycle.current() else {
            return false;
        };
        lease.lease == id && self.lifecycle.release(lease)
    }
}

#[cfg(test)]
#[test]
fn observer_cut_requires_current_accepted_ticket_before_release() {
    let mut cut = ObserverCutState::default();
    let first = cut.begin(4);
    let second = cut.begin(4);
    assert!(!cut.accept(first, 4, 0, true), "旧切面不能覆盖当前围栏");
    assert!(!cut.accept(second, 3, 0, true), "错误世代不能续接");
    assert!(!cut.accept(second, 4, 1, true), "新观察流在 0 号基线取样");
    assert!(!cut.accept(second, 4, 0, false), "溢出后必须重取切面");
    assert!(!cut.release(second), "未确认的切面不能放行");
    assert!(cut.accept(second, 4, 0, true));
    assert!(!cut.release(first), "晚到释放不能越过新围栏");
    assert!(cut.release(second));
    assert!(!cut.release(second));
}

/// WS 本身由独立 I/O 任务执行；市场推进从不等待此 socket。
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_ws(
    socket: axum::extract::ws::WebSocket,
    handles: Arc<crate::actor::SessionHandles>,
    subject: engine::session::OpaqueSubjectId,
    delivery: DeliveryMode,
    advertising_observer_fence: bool,
    observer_protocol_v2: bool,
    binary_ticks: bool,
) {
    let (deadline_sender, mut deadline_receiver) = tokio::sync::watch::channel(None);
    let connection = run_ws_connection(
        socket,
        handles,
        subject,
        delivery,
        advertising_observer_fence,
        observer_protocol_v2,
        binary_ticks,
        deadline_sender,
    );
    supervise_ws_connection(connection, &mut deadline_receiver).await;
}

async fn supervise_ws_connection(
    connection: impl std::future::Future<Output = ()>,
    deadline_receiver: &mut tokio::sync::watch::Receiver<Option<tokio::time::Instant>>,
) {
    tokio::pin!(connection);
    loop {
        let deadline = *deadline_receiver.borrow_and_update();
        if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
            debug!("ws: expired pong deadline; refusing to poll connection");
            break;
        }
        tokio::select! {
            _ = &mut connection => break,
            changed = deadline_receiver.changed() => {
                if changed.is_err() { break; }
            }
            _ = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                debug!("ws: pong deadline expired; dropping connection transport");
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_ws_connection(
    socket: axum::extract::ws::WebSocket,
    handles: Arc<crate::actor::SessionHandles>,
    subject: engine::session::OpaqueSubjectId,
    delivery: DeliveryMode,
    advertising_observer_fence: bool,
    observer_protocol_v2: bool,
    binary_ticks: bool,
    deadline_sender: tokio::sync::watch::Sender<Option<tokio::time::Instant>>,
) {
    let (mut sender, mut receiver) = socket.split();

    let mut connection = match handles.observe_for(subject.clone()).await {
        Ok(attachment) => {
            let (mut connection, baseline) = WsPublisherConnection::attach(delivery, attachment);
            connection.observer_protocol_v2 = observer_protocol_v2;
            connection.binary_ticks = binary_ticks;
            let failed = baseline.failure.is_some();
            if !send_negotiated_baseline(
                &mut sender,
                baseline,
                advertising_observer_fence,
                observer_protocol_v2.then_some(1),
            )
            .await
                || (failed && !observer_protocol_v2)
            {
                return;
            }
            connection
        }
        Err(crate::actor::PublicBaselineError::Catalog(error)) => {
            let failure = crate::actor::HostFailure::catalog(
                &error,
                "public_baseline",
                "server.actor.public_baseline",
            );
            let _ = send_host_failure(&mut sender, failure).await;
            return;
        }
        Err(crate::actor::PublicBaselineError::Command(error)) => {
            warn!(%error, "ws: scoped observation attachment failed");
            return;
        }
    };
    let mut observer_cut = ObserverCutState::default();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let _ = heartbeat.tick().await; // 跳过首个立即到期。
    let mut heartbeat_state = WsHeartbeat::default();

    loop {
        tokio::select! {
            action = connection.wait_push_or_barrier(observer_cut.lifecycle.is_held()) => {
                if !connection.deliver(&mut sender, action).await { break; }
            }
            // 心跳：30s 发 Ping（防中间设备杀空闲连接）。
            _ = heartbeat.tick() => {
                let Some(payload) = heartbeat_state.ping(tokio::time::Instant::now()) else {
                    debug!("ws: previous ping remains unanswered; closing");
                    break;
                };
                deadline_sender.send_replace(heartbeat_state.deadline());
                if sender.send(axum::extract::ws::Message::Ping(payload)).await.is_err() {
                    debug!("ws: heartbeat ping failed; closing");
                    break;
                }
            }
            // 读客户端消息（Pong/Close/其它）：仅作存活探测与礼貌关闭，不解析业务消息。
            msg = receiver.next() => {
                match msg {
                    Some(Ok(m)) => {
                        if let axum::extract::ws::Message::Pong(payload) = &m {
                            heartbeat_state.pong(payload);
                            deadline_sender.send_replace(heartbeat_state.deadline());
                        }
                        if matches!(m, axum::extract::ws::Message::Close(_)) {
                            debug!("ws: client sent close");
                            break;
                        }
                        if let axum::extract::ws::Message::Text(text) = m {
                            let command = match serde_json::from_str::<ClientCommand>(&text) {
                                Ok(command) => command,
                                Err(error) => {
                                    if !send_gateway_error(&mut sender, None, "INVALID_CLIENT_COMMAND", format!("客户端命令不是合法协议消息：{error}")).await {
                                        break;
                                    }
                                    continue;
                                }
                            };
                            match command {
                                ClientCommand::Resync {} => {
                                    match handles.observe_for(subject.clone()).await {
                                        Ok(attachment) => {
                                            let (mut replacement, baseline) = WsPublisherConnection::attach(delivery, attachment);
                                            replacement.continue_lease_from(&mut connection);
                                            if !send_negotiated_baseline(&mut sender, baseline, advertising_observer_fence, observer_protocol_v2.then(|| replacement.lifecycle.current().unwrap().lease)).await { break; }
                                            connection = replacement;
                                            observer_cut.lifecycle.invalidate();
                                        }
                                        Err(crate::actor::PublicBaselineError::Catalog(error)) => {
                                            let failure = crate::actor::HostFailure::catalog(&error, "public_baseline", "server.actor.public_baseline");
                                            let _ = send_host_failure(&mut sender, failure).await;
                                            break;
                                        }
                                        Err(crate::actor::PublicBaselineError::Command(error)) => {
                                            if !send_gateway_error(&mut sender, None, "RESYNC_FAILED", error.to_string()).await { break; }
                                        }
                                    }
                                }
                                ClientCommand::CaptureObserver {} => {
                                    match handles.observe_for(subject.clone()).await {
                                        Ok(attachment) => {
                                            let (mut replacement, baseline) = WsPublisherConnection::attach(delivery, attachment);
                                            replacement.continue_lease_from(&mut connection);
                                            if baseline.failure.is_some() && !observer_protocol_v2 {
                                                let _ = send_baseline(&mut sender, baseline).await;
                                                break;
                                            }
                                            let id = observer_cut.begin(baseline.timeline_generation);
                                            connection = replacement;
                                            if !send_observer_cut(&mut sender, &baseline, id, observer_protocol_v2.then(|| connection.lifecycle.current().unwrap().lease)).await { break; }
                                        }
                                        Err(crate::actor::PublicBaselineError::Catalog(error)) => {
                                            let failure = crate::actor::HostFailure::catalog(&error, "public_baseline", "server.actor.public_baseline");
                                            let _ = send_host_failure(&mut sender, failure).await;
                                            break;
                                        }
                                        Err(crate::actor::PublicBaselineError::Command(error)) => {
                                            if !send_gateway_error(&mut sender, None, "RESYNC_FAILED", error.to_string()).await { break; }
                                        }
                                    }
                                }
                                ClientCommand::FenceObserver { capture_id, timeline_generation, publication_ordinal } => {
                                    let accepted = match (
                                        parse_host_parity_generation(&capture_id),
                                        parse_host_parity_generation(&timeline_generation),
                                        parse_host_parity_generation(&publication_ordinal),
                                    ) {
                                        (Ok(id), Ok(generation), Ok(ordinal)) if observer_cut.matches(id, generation, ordinal) => {
                                            let ready = !connection.pump.signal().is_closed() && connection.pump.resume_after(ordinal).is_ok();
                                            observer_cut.accept(id, generation, ordinal, ready)
                                        }
                                        _ => false,
                                    };
                                    let response = serde_json::json!({ "ObserverFenced": { "capture_id": capture_id, "accepted": accepted } });
                                    if sender.send(axum::extract::ws::Message::Text(response.to_string())).await.is_err() { break; }
                                }
                                ClientCommand::ReleaseObserverV2 { capture_id, timeline_generation, observer_lease, publication_ordinal } => {
                                    let accepted = observer_protocol_v2 && match (
                                        capture_id.parse::<u64>(), timeline_generation.parse::<u64>(), observer_lease.parse::<u64>(), publication_ordinal.parse::<u64>()) {
                                        (Ok(id), Ok(generation), Ok(lease), Ok(ordinal)) => {
                                            connection.release_fenced(&mut observer_cut, id, generation, lease, ordinal)
                                        }, _ => false,
                                    };
                                    let response = serde_json::json!({"ObserverReleased": {"capture_id":capture_id,
                                        "timeline_generation":timeline_generation,"observer_lease":observer_lease,"publication_ordinal":publication_ordinal,"accepted":accepted}});
                                    if sender.send(axum::extract::ws::Message::Text(response.to_string())).await.is_err() { break; }
                                }
                                #[cfg(all(feature = "host-parity", debug_assertions))]
                                ClientCommand::InspectObserver { request_id } => {
                                    let snapshot = connection.lifecycle.snapshot();
                                    let lease = snapshot.lease.expect("实际连接必须持有观察租约");
                                    let value = serde_json::json!({"ObserverEvidence": {"request_id":request_id,
                                        "generation":lease.generation.to_string(),"lease":lease.lease.to_string(),
                                        "sent":snapshot.delivery.sent.to_string(),"flushed":snapshot.delivery.flushed.to_string(),
                                        "accepted":snapshot.delivery.accepted.to_string()}});
                                    if sender.send(axum::extract::ws::Message::Text(value.to_string())).await.is_err() { break; }
                                }
                                ClientCommand::AcceptPublication { timeline_generation, observer_lease, publication_ordinal } => {
                                    let accepted = observer_protocol_v2 && match (timeline_generation.parse::<u64>(), observer_lease.parse::<u64>(), publication_ordinal.parse::<u64>()) {
                                        (Ok(generation), Ok(lease), Ok(ordinal)) => connection.lifecycle.accepted(
                                            engine::session::publication::lifecycle::ObserverLease { generation, lease }, ordinal),
                                        _ => false,
                                    };
                                    let response = serde_json::json!({"PublicationAccepted": {"timeline_generation":timeline_generation,
                                        "observer_lease":observer_lease,"publication_ordinal":publication_ordinal,"accepted":accepted}});
                                    if sender.send(axum::extract::ws::Message::Text(response.to_string())).await.is_err() { break; }
                                }
                                ClientCommand::ReleaseObserver { capture_id } => {
                                    let released = !observer_protocol_v2 && parse_host_parity_generation(&capture_id)
                                        .is_ok_and(|id| observer_cut.release(id));
                                    if !released && !send_gateway_error(&mut sender, None, "OBSERVER_CUT_STALE", "无已接受的同代观察切面").await { break; }
                                }
                                ClientCommand::GetFrame {} => {
                                    if observer_cut.lifecycle.is_held() || connection.awaiting_resync {
                                        if !send_gateway_error(&mut sender, None, "RESYNC_REQUIRED", "send Resync before requesting frames").await { break; }
                                    } else if delivery != DeliveryMode::Pull {
                                        if !send_gateway_error(&mut sender, None, "WRONG_DELIVERY_MODE", "GetFrame 只允许用于 pull 模式").await { break; }
                                    } else {
                                        let action = loop {
                                            match connection.poll() {
                                                FrameAction::Ignored => continue,
                                                action => break action,
                                            }
                                        };
                                        if !connection.deliver(&mut sender, action).await { break; }
                                    }
                                }
                                ClientCommand::SubmitIntent { request_id, generation, intent } => {
                                    let generation = match parse_host_parity_generation(&generation) {
                                        Ok(generation) => generation,
                                        Err(_) => {
                                            if !send_gateway_error(&mut sender, Some(request_id), "INVALID_CLIENT_COMMAND", "generation 必须是 canonical decimal u64").await { break; }
                                            continue;
                                        }
                                    };
                                    match handles.enqueue(generation, intent).await {
                                        Ok(()) => {
                                            let queued = serde_json::json!({ "CommandQueued": { "request_id": request_id } }).to_string();
                                            if sender.send(axum::extract::ws::Message::Text(queued)).await.is_err() {
                                                break;
                                            }
                                        }
                                        Err(error) => {
                                            if !send_gateway_error(&mut sender, Some(request_id), "INTENT_QUEUE_REJECTED", error.to_string()).await {
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some(Err(e)) => {
                        warn!(error = %e, "ws: receive error; closing");
                        break;
                    }
                    None => {
                        debug!("ws: client stream ended");
                        break;
                    }
                }
            }
        }
    }
    debug!("ws run loop exited");
}

type WsSender =
    futures_util::stream::SplitSink<axum::extract::ws::WebSocket, axum::extract::ws::Message>;

async fn send_publisher_frame(
    sender: &mut WsSender,
    frame: &PublisherFrame,
    identity: Option<(u64, u64)>,
    binary_ticks: bool,
) -> bool {
    if binary_ticks && frame.failure.is_none() {
        if let Some(engine::session::protocol::EngineUpdate::TickBatch(batch)) = &frame.update {
            #[derive(Serialize)]
            struct WsTickUpdateSkeleton<'a> {
                #[serde(rename = "TickBatch")]
                tick_batch: engine::session::protocol::binary::TickBatchSkeleton<'a>,
            }
            #[derive(Serialize)]
            struct WsPublisherFrameSkeleton<'a> {
                timeline_generation: u64,
                civil_date: &'a str,
                public_revision: u64,
                update: WsTickUpdateSkeleton<'a>,
                #[serde(skip_serializing_if = "Option::is_none")]
                observer_lease: Option<String>,
                #[serde(skip_serializing_if = "Option::is_none")]
                publication_ordinal: Option<String>,
            }
            #[derive(Serialize)]
            struct WsPublisherEnvelope<'a> {
                #[serde(rename = "PublisherFrame")]
                publisher_frame: WsPublisherFrameSkeleton<'a>,
            }
            let envelope = WsPublisherEnvelope {
                publisher_frame: WsPublisherFrameSkeleton {
                    timeline_generation: frame.timeline_generation,
                    civil_date: &frame.civil_date,
                    public_revision: frame.public_revision,
                    update: WsTickUpdateSkeleton {
                        tick_batch: engine::session::protocol::binary::TickBatchSkeleton(batch),
                    },
                    observer_lease: identity.map(|(lease, _)| lease.to_string()),
                    publication_ordinal: identity.map(|(_, ordinal)| ordinal.to_string()),
                },
            };
            let binary = match engine::session::protocol::binary::encode_tick_batch_envelope_with_meta(
                &envelope, batch,
            ) {
                Ok(bytes) => bytes,
                Err(error) => {
                    error!(%error, "二进制发布帧 SMG1 编码失败");
                    return false;
                }
            };
            return sender
                .send(axum::extract::ws::Message::Binary(binary))
                .await
                .is_ok();
        }
    }
    if let Some((lease, ordinal)) = identity {
        let mut value = match serde_json::to_value(frame) {
            Ok(value) => value,
            Err(error) => {
                error!(%error, "发布帧编码失败");
                return false;
            }
        };
        value["observer_lease"] = lease.to_string().into();
        value["publication_ordinal"] = ordinal.to_string().into();
        return sender
            .send(axum::extract::ws::Message::Text(
                serde_json::json!({"PublisherFrame":value}).to_string(),
            ))
            .await
            .is_ok();
    }
    #[derive(Serialize)]
    enum Wire<'a> {
        PublisherFrame(&'a PublisherFrame),
    }
    match serde_json::to_string(&Wire::PublisherFrame(frame)) {
        Ok(json) => sender
            .send(axum::extract::ws::Message::Text(json))
            .await
            .is_ok(),
        Err(error) => {
            error!(%error, "ws: serialize publisher frame failed");
            false
        }
    }
}

async fn send_observer_cut(
    sender: &mut WsSender,
    baseline: &crate::actor::PublicBaseline,
    capture_id: u64,
    lease: Option<u64>,
) -> bool {
    #[derive(Serialize)]
    struct Cut<'a> {
        #[serde(flatten)]
        baseline: &'a crate::actor::PublicBaseline,
        publication_ordinal: &'static str,
        capture_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        observer_lease: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        observer_protocol: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        failure: Option<&'a crate::actor::HostFailure>,
    }
    #[derive(Serialize)]
    enum Wire<'a> {
        ObserverCut(Cut<'a>),
    }
    let response = Wire::ObserverCut(Cut {
        baseline,
        publication_ordinal: "0",
        capture_id: capture_id.to_string(),
        observer_lease: lease.map(|value| value.to_string()),
        observer_protocol: lease.map(|_| 2),
        failure: baseline.failure.as_ref(),
    });
    match serde_json::to_string(&response) {
        Ok(json) => sender
            .send(axum::extract::ws::Message::Text(json))
            .await
            .is_ok(),
        Err(error) => {
            error!(%error, "ws: serialize observer cut failed");
            false
        }
    }
}

async fn send_baseline(
    sender: &mut futures_util::stream::SplitSink<
        axum::extract::ws::WebSocket,
        axum::extract::ws::Message,
    >,
    baseline: crate::actor::PublicBaseline,
) -> bool {
    send_ws_baseline(sender, baseline, false).await
}

async fn send_negotiated_baseline(
    sender: &mut WsSender,
    baseline: crate::actor::PublicBaseline,
    fencing: bool,
    lease: Option<u64>,
) -> bool {
    if let Some(lease) = lease {
        let mut value = match serde_json::to_value(&baseline) {
            Ok(value) => value,
            Err(error) => {
                error!(%error, "基线编码失败");
                return false;
            }
        };
        if let Some(failure) = &baseline.failure {
            value["failure"] = match serde_json::to_value(failure) {
                Ok(value) => value,
                Err(error) => {
                    error!(%error, "基线故障编码失败");
                    return false;
                }
            };
        }
        value["observer_fencing"] = true.into();
        value["observer_protocol"] = 2.into();
        value["observer_lease"] = lease.to_string().into();
        return sender
            .send(axum::extract::ws::Message::Text(
                serde_json::json!({"Baseline":value}).to_string(),
            ))
            .await
            .is_ok();
    }
    send_ws_baseline(sender, baseline, fencing).await
}

async fn send_ws_baseline(
    sender: &mut WsSender,
    baseline: crate::actor::PublicBaseline,
    observer_fencing: bool,
) -> bool {
    match baseline_wire_messages_inner(baseline, observer_fencing) {
        Ok(messages) => {
            for message in messages {
                if sender
                    .send(axum::extract::ws::Message::Text(message))
                    .await
                    .is_err()
                {
                    return false;
                }
            }
            true
        }
        Err(error) => {
            error!(%error, "ws: serialize public baseline failed");
            false
        }
    }
}

#[cfg(test)]
fn baseline_wire_messages(
    baseline: crate::actor::PublicBaseline,
) -> Result<Vec<String>, serde_json::Error> {
    baseline_wire_messages_inner(baseline, false)
}

fn baseline_wire_messages_inner(
    baseline: crate::actor::PublicBaseline,
    observer_fencing: bool,
) -> Result<Vec<String>, serde_json::Error> {
    if let Some(failure) = &baseline.failure {
        return Ok(vec![serde_json::to_string(
            &serde_json::json!({ "HostFailure": failure }),
        )?]);
    }
    if observer_fencing {
        #[derive(Serialize)]
        struct BaselineWithCapability {
            #[serde(flatten)]
            baseline: crate::actor::PublicBaseline,
            observer_fencing: bool,
        }
        #[derive(Serialize)]
        enum Wire {
            Baseline(BaselineWithCapability),
        }
        return Ok(vec![serde_json::to_string(&Wire::Baseline(
            BaselineWithCapability {
                baseline,
                observer_fencing,
            },
        ))?]);
    }
    Ok(vec![serde_json::to_string(
        &serde_json::json!({ "Baseline": baseline }),
    )?])
}

#[cfg(test)]
mod baseline_failure_tests;

async fn send_host_failure(
    sender: &mut futures_util::stream::SplitSink<
        axum::extract::ws::WebSocket,
        axum::extract::ws::Message,
    >,
    failure: crate::actor::HostFailure,
) -> bool {
    sender
        .send(axum::extract::ws::Message::Text(
            serde_json::json!({ "HostFailure": failure }).to_string(),
        ))
        .await
        .is_ok()
}

async fn send_gateway_error(
    sender: &mut futures_util::stream::SplitSink<
        axum::extract::ws::WebSocket,
        axum::extract::ws::Message,
    >,
    request_id: Option<u64>,
    code: &'static str,
    message: impl Into<String>,
) -> bool {
    let json = serde_json::json!({
        "GatewayError": {
            "request_id": request_id,
            "code": code,
            "message": message.into(),
        }
    })
    .to_string();
    sender
        .send(axum::extract::ws::Message::Text(json))
        .await
        .is_ok()
}

async fn send_resync_required(
    sender: &mut futures_util::stream::SplitSink<
        axum::extract::ws::WebSocket,
        axum::extract::ws::Message,
    >,
    reason: &'static str,
    missed: Option<u64>,
) -> bool {
    let json = serde_json::json!({
        "ResyncRequired": {
            "reason": reason,
            "missed": missed,
        }
    })
    .to_string();
    sender
        .send(axum::extract::ws::Message::Text(json))
        .await
        .is_ok()
}

#[cfg(test)]
mod publisher_connection_tests;

/// actor 合同测试使用真实发布队列；没有 socket 时不虚构 sent/flushed/accepted。
#[cfg(all(test, feature = "host-parity"))]
pub(crate) struct AuthorityTraceObserver {
    connection: WsPublisherConnection,
    cut: ObserverCutState,
    previous_lease: Option<(u64, u64)>,
    previous_transport_lease: Option<engine::session::publication::lifecycle::ObserverLease>,
}

#[cfg(all(test, feature = "host-parity"))]
impl AuthorityTraceObserver {
    pub(crate) fn attach(attachment: crate::actor::ObservationAttachment) -> Self {
        let (connection, _) = WsPublisherConnection::attach(DeliveryMode::Push, attachment);
        Self {
            connection,
            cut: ObserverCutState::default(),
            previous_lease: None,
            previous_transport_lease: None,
        }
    }

    pub(crate) fn snapshot(&self) -> serde_json::Value {
        let evidence = self.connection.lifecycle.evidence();
        let lease = self
            .cut
            .lifecycle
            .current()
            .or_else(|| self.connection.lifecycle.current());
        serde_json::json!({
            "generation": self.connection.timeline_generation.to_string(),
            "lease": lease.map_or("0".to_owned(), |identity| identity.lease.to_string()),
            "sent": evidence.sent.to_string(), "flushed": evidence.flushed.to_string(),
            "accepted": evidence.accepted.to_string(), "held": self.cut.lifecycle.is_held(),
        })
    }

    pub(crate) fn replace(&mut self, attachment: crate::actor::ObservationAttachment) {
        let generation = attachment.baseline.timeline_generation;
        self.previous_lease = self
            .cut
            .lifecycle
            .current()
            .map(|lease| (lease.lease, lease.generation));
        let id = self.cut.begin(generation);
        self.previous_transport_lease = self.connection.lifecycle.current();
        let (mut connection, _) = WsPublisherConnection::attach(DeliveryMode::Push, attachment);
        connection.continue_lease_from(&mut self.connection);
        self.connection = connection;
        let ready = !self.connection.pump.signal().is_closed()
            && self.connection.pump.resume_after(0).is_ok();
        assert!(
            self.cut.accept(id, generation, 0, ready),
            "真实新观察切面必须可安装"
        );
        assert!(self.cut.release(id), "应用安装后才能放行真实切面");
    }

    pub(crate) fn reject_old_lease(&mut self) -> bool {
        let Some((id, generation)) = self.previous_lease else {
            return false;
        };
        let Some(old_transport) = self.previous_transport_lease else {
            return false;
        };
        let before = self.connection.lifecycle.snapshot();
        let ack_rejected = self.connection.acknowledge_transport(old_transport, 1)
            == TransportAcknowledgement::StaleLease;
        ack_rejected
            && self.connection.lifecycle.snapshot() == before
            && !self.cut.accept(id, generation, 0, true)
            && !self.cut.release(id)
    }

    pub(crate) fn reject_old_generation(&mut self) -> bool {
        let Some(identity) = self.cut.lifecycle.current() else {
            return false;
        };
        let Some(transport) = self.connection.lifecycle.current() else {
            return false;
        };
        if identity.generation == 0 || transport.generation == 0 {
            return false;
        }
        let before = self.connection.lifecycle.snapshot();
        let old_transport = engine::session::publication::lifecycle::ObserverLease {
            generation: transport.generation - 1,
            lease: transport.lease,
        };
        self.connection.acknowledge_transport(old_transport, 1)
            == TransportAcknowledgement::StaleLease
            && self.connection.lifecycle.snapshot() == before
            && !self
                .cut
                .accept(identity.lease, identity.generation - 1, 0, true)
    }

    pub(crate) fn poll_kinds(&mut self) -> Vec<String> {
        let mut kinds = Vec::new();
        loop {
            match self.connection.poll() {
                FrameAction::Frame { .. } => kinds.push("prefix".to_owned()),
                FrameAction::Terminal { failure, .. } | FrameAction::Failure(_, failure) => {
                    kinds.push(failure.code.to_owned());
                    self.connection.failure_delivered(failure);
                }
                FrameAction::Resync(reason) => {
                    kinds.push(reason.to_owned());
                    break;
                }
                FrameAction::Ignored => continue,
                FrameAction::Empty | FrameAction::Closed => {
                    if let Some(FrameAction::Terminal { failure, .. }) =
                        self.connection.take_terminal(true)
                    {
                        kinds.push(failure.code.to_owned());
                        self.connection.failure_delivered(failure);
                    }
                    break;
                }
            }
        }
        kinds
    }
}
