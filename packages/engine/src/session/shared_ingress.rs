use super::{GameSession, IngressReceiptCursors, ReceiptBearingIntent, SessionError, StepFatal};
use crate::{AccountId, AccountKind, Intent};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, MutexGuard, Weak,
};

#[derive(Clone)]
pub struct SharedSessionIngress {
    inner: Arc<Mutex<IngressState>>,
}

/// 入队回执不代表受理。弱引用仅用于区分会话，不延长队列和账户的寿命。
#[derive(Clone, Debug)]
pub struct InputReceipt {
    source: Weak<Mutex<IngressState>>,
    input: u64,
}

/// 同一 ingress 每次冻结 [上次截止, 本次截止) 的完整前缀，失败保留原输入。
/// 只有成功提交交易的会话可以发布该前缀；日界、快照、传输确认都不会推进它。
#[derive(Clone, Debug, Default)]
pub struct ProcessedInputs(Option<InputReceipt>);

impl ProcessedInputs {
    pub fn includes(&self, receipt: &InputReceipt) -> bool {
        self.0.as_ref().is_some_and(|last| {
            last.source.ptr_eq(&receipt.source) && receipt.input <= last.input
        })
    }
}

struct IngressState {
    closed: bool,
    suspended: bool,
    terminal: Option<StepFatal>,
    policy: crate::RuntimeSyncPolicy,
    runtime_tick: u64,
    runtime_generation: u64,
    accounts: BTreeMap<AccountId, AccountKind>,
    receipts: IngressReceiptCursors,
    next_input: u64,
    inputs: VecDeque<(u64, ReceiptBearingIntent)>,
    readers: Vec<Weak<AtomicU64>>,
}

pub(super) struct IngressBinding {
    pub(super) source: SharedSessionIngress,
    consumed: Arc<AtomicU64>,
}

impl IngressState {
    fn require_player_policy(&self) -> Result<(), SessionError> {
        if let Some(first) = &self.terminal {
            return Err(SessionError::Step(first.clone()));
        }
        if !self.policy.allows_player_ingress() {
            return Err(SessionError::SyncPolicyViolation(
                crate::error::ValidationFault::new(
                    crate::error::RUNTIME_SYNC_POLICY_VIOLATION,
                    vec![1, self.runtime_tick, self.runtime_generation],
                ),
            ));
        }
        Ok(())
    }
}

impl SharedSessionIngress {
    /// B3 远程登录：join_market 为新成员账户登记共享收件入口。已关闭或
    /// 账户已登记时显式拒绝（防御式，不静默覆盖）。
    pub(super) fn register_player(&self, account: AccountId) -> Result<(), SessionError> {
        let mut state = self.lock()?;
        if state.closed || state.suspended || state.accounts.contains_key(&account) {
            // 1253：共享收件入口已关闭或新玩家账户身份已存在；ctx[0]=AccountId。
            return Err(SessionError::ResourceLimit(
                crate::error::ValidationFault::new(1253, vec![account.0]),
            ));
        }
        state.accounts.insert(account, AccountKind::Player);
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, IngressState>, SessionError> {
        self.inner.lock().map_err(|poison| {
            if let Some(first) = &poison.get_ref().terminal {
                return SessionError::Step(first.clone());
            }
            // 1250：ingress 元数据锁中毒（防御式显式暴露）。
            SessionError::ResourceLimit(crate::error::ValidationFault::bare(1250))
        })
    }

    /// T3·失败位置见证（cfg(test)，Astra 四发现裁定·发现 2）：共享 receiver
    /// 的**当前**回执游标——失败 tick 的永久 gap 事实在此读取（权威
    /// `state.ingress_receipt_cursors` 只在成功 commit 时同步，读不到失败
    /// attempt 已分配的 ordinal）。
    #[cfg(test)]
    pub(crate) fn receipts_probe(&self) -> super::IngressReceiptCursors {
        self.lock()
            .expect("共享 receiver 锁被 poison")
            .receipts
            .clone()
    }

    pub fn enqueue_player_intent(
        &self,
        account: AccountId,
        intent: Intent,
    ) -> Result<(), SessionError> {
        self.register(account, intent, None).map(|_| ())
    }

    /// 直接在实际接收点登记，回执沿用同一把入口锁内分配的输入位置。
    pub fn submit(&self, account: AccountId, intent: Intent) -> Result<InputReceipt, SessionError> {
        self.submit_in(account, intent, None)
    }

    pub(super) fn submit_in(
        &self,
        account: AccountId,
        intent: Intent,
        timeline: Option<&Weak<()>>,
    ) -> Result<InputReceipt, SessionError> {
        let input = self.register(account, intent, timeline)?;
        Ok(InputReceipt {
            source: Arc::downgrade(&self.inner),
            input,
        })
    }

    fn register(
        &self,
        account: AccountId,
        intent: Intent,
        timeline: Option<&Weak<()>>,
    ) -> Result<u64, SessionError> {
        let mut state = self.lock()?;
        // 在真实接收位置校验本地时间线。挂牌或读档成功时旧输入能力失效。
        if timeline.is_some_and(|key| key.strong_count() == 0) {
            return Err(SessionError::InvalidSave(
                crate::error::ValidationFault::bare(1290),
            ));
        }
        state.require_player_policy()?;
        if state.suspended && !state.closed {
            // 1291：权威当前拒绝业务写入；可恢复阻塞不永久关闭 generation。
            return Err(SessionError::InvalidSave(
                crate::error::ValidationFault::bare(1291),
            ));
        }
        if state.closed {
            // 1251：ingress 世代已关闭。
            return Err(SessionError::ResourceLimit(
                crate::error::ValidationFault::bare(1251),
            ));
        }
        match state.accounts.get(&account) {
            None => return Err(SessionError::UnknownPlayer(account)),
            Some(AccountKind::Player) => {}
            Some(_) => return Err(SessionError::NotPlayer(account)),
        }
        let input = state.next_input;
        let next = input.checked_add(1).ok_or_else(|| {
            // 1252：输入游标溢出。
            SessionError::ResourceLimit(crate::error::ValidationFault::bare(1252))
        })?;
        let receipt = state.receipts.receive(account, intent)?;
        state.next_input = next;
        state.inputs.push_back((input, receipt));
        Ok(input)
    }

    pub(super) fn update_runtime_progress(
        &self,
        tick: u64,
        generation: u64,
    ) -> Result<(), SessionError> {
        let mut state = self.lock()?;
        state.runtime_tick = tick;
        state.runtime_generation = generation;
        Ok(())
    }

    pub(super) fn publish_terminal(&self, fatal: StepFatal) {
        // lock poison 只允许封存首错并关闭，不恢复入队能力。
        let mut state = match self.inner.lock() {
            Ok(state) => state,
            Err(poison) => poison.into_inner(),
        };
        if state.terminal.is_none() {
            state.terminal = Some(fatal);
        }
        state.closed = true;
    }

    /// 暂停共享生产入口，不消费 receipt，也不销毁可恢复的会话。
    pub fn suspend(&self) -> Result<(), SessionError> {
        self.lock()?.suspended = true;
        Ok(())
    }

    /// 仅明确解除权威阻塞时使用；永久关闭的 generation 不能被重开。
    pub fn resume(&self) -> Result<(), SessionError> {
        let mut state = self.lock()?;
        if state.closed || state.terminal.is_some() {
            return Err(SessionError::ResourceLimit(
                crate::error::ValidationFault::bare(1251),
            ));
        }
        state.suspended = false;
        Ok(())
    }

    /// 替换提交的单向封口不读取业务数据，不允许旧锁中毒阻止新 owner 提交。
    /// 不清除 poison：旧入口仍保留原始故障诊断，绝不重新放行。
    pub(super) fn close_for_replacement(&self) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.closed = true;
    }

    pub fn close(&self) -> Result<(), SessionError> {
        match self.inner.lock() {
            Ok(mut state) => {
                state.closed = true;
                Ok(())
            }
            Err(_) => Err(SessionError::ResourceLimit(
                crate::error::ValidationFault::bare(1250),
            )),
        }
    }

    pub(super) fn receive_private(
        &self,
        account: AccountId,
        intent: Intent,
    ) -> Result<ReceiptBearingIntent, SessionError> {
        let mut state = self.lock()?;
        if state.suspended && !state.closed {
            // 1291：权威当前拒绝业务写入；可恢复阻塞不永久关闭 generation。
            return Err(SessionError::InvalidSave(
                crate::error::ValidationFault::bare(1291),
            ));
        }
        if state.closed {
            // 1251：ingress 世代已关闭。
            return Err(SessionError::ResourceLimit(
                crate::error::ValidationFault::bare(1251),
            ));
        }
        state.receipts.receive(account, intent)
    }
}

impl IngressBinding {
    /// 在交易已提交且整段输入已处理后读取。冻结时读取会错误确认失败的候选。
    pub(super) fn committed_prefix(&self) -> ProcessedInputs {
        let cutoff = self.consumed.load(Ordering::Relaxed);
        ProcessedInputs(cutoff.checked_sub(1).map(|input| InputReceipt {
            source: Arc::downgrade(&self.source.inner),
            input,
        }))
    }

    pub(super) fn fork(&self) -> Result<Self, SessionError> {
        let consumed = Arc::new(AtomicU64::new(self.consumed.load(Ordering::Relaxed)));
        self.source.lock()?.readers.push(Arc::downgrade(&consumed));
        Ok(Self {
            source: self.source.clone(),
            consumed,
        })
    }

    fn snapshot(
        &self,
    ) -> Result<(Vec<ReceiptBearingIntent>, IngressReceiptCursors, u64), SessionError> {
        let mut state = self.source.lock()?;
        let mut minimum = state.next_input;
        state.readers.retain(|reader| match reader.upgrade() {
            Some(reader) => {
                minimum = minimum.min(reader.load(Ordering::Relaxed));
                true
            }
            None => false,
        });
        while state
            .inputs
            .front()
            .is_some_and(|(input, _)| *input < minimum)
        {
            state.inputs.pop_front();
        }
        let consumed = self.consumed.load(Ordering::Relaxed);
        let inputs = state
            .inputs
            .iter()
            .filter(|(input, _)| *input >= consumed)
            .map(|(_, receipt)| receipt.clone())
            .collect();
        Ok((inputs, state.receipts.clone(), state.next_input))
    }
}

impl GameSession {
    pub fn shared_ingress(&mut self) -> SharedSessionIngress {
        if let Some(binding) = &self.ingress {
            return binding.source.clone();
        }
        let consumed = Arc::new(AtomicU64::new(0));
        let source = SharedSessionIngress {
            inner: Arc::new(Mutex::new(IngressState {
                closed: false,
                suspended: false,
                terminal: self.poison_reason().cloned(),
                policy: self.state.setup.runtime_sync_policy,
                runtime_tick: self.tick(),
                runtime_generation: self.runtime_publication_generation,
                accounts: self
                    .state
                    .accounts
                    .values()
                    .map(|account| (account.id(), account.kind()))
                    .collect(),
                receipts: self.state.ingress_receipt_cursors.clone(),
                next_input: 0,
                inputs: VecDeque::new(),
                readers: vec![Arc::downgrade(&consumed)],
            })),
        };
        self.ingress = Some(IngressBinding {
            source: source.clone(),
            consumed,
        });
        source
    }

    pub(super) fn freeze_shared_ingress(&mut self) -> Result<(), StepFatal> {
        #[cfg(all(test, libos_native))]
        crate::session::calendar_entry_cache_tests::record_entry_call(
            crate::session::calendar_entry_cache_tests::EntryCall::Freeze,
        );
        if let Some(binding) = &self.ingress {
            let (inputs, cursors, cutoff) = binding.snapshot().map_err(ingress_fatal)?;
            self.state.pending_player.extend(inputs);
            self.state.ingress_receipt_cursors = cursors;
            binding.consumed.store(cutoff, Ordering::Relaxed);
        }
        Ok(())
    }

    pub(super) fn receive_private_intent(
        &mut self,
        owner: AccountId,
        intent: Intent,
    ) -> Result<ReceiptBearingIntent, SessionError> {
        match &self.ingress {
            Some(binding) => {
                let received = binding.source.receive_private(owner, intent)?;
                self.state
                    .ingress_receipt_cursors
                    .next_account_ordinal
                    .insert(owner, received.account_ordinal + 1);
                let code = match &received.intent {
                    Intent::PlaceLimit { code, .. }
                    | Intent::PlaceMarket { code, .. }
                    | Intent::Cancel { code, .. } => *code,
                };
                self.state
                    .ingress_receipt_cursors
                    .next_stock_ordinal
                    .insert(code, received.stock_ordinal + 1);
                Ok(received)
            }
            None => self.state.ingress_receipt_cursors.receive(owner, intent),
        }
    }

    pub(super) fn project_shared_ingress_save(
        &self,
        save: &mut super::SaveSlot,
    ) -> Result<(), StepFatal> {
        if let Some(binding) = &self.ingress {
            let (inputs, cursors, _) = binding.snapshot().map_err(ingress_fatal)?;
            save.pending_player.extend(inputs);
            save.ingress_receipt_cursors = cursors;
        }
        Ok(())
    }
}

pub(super) fn ingress_fatal(error: SessionError) -> StepFatal {
    StepFatal::InvariantViolation {
        location: "session::shared_ingress".to_owned(),
        description: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LimitPrice, Money, Side};

    #[test]
    #[cfg(all(test, libos_native))]
    fn shutdown_ingress_close_failure_still_consumes_real_driver() {
        let mut game = game();
        game.construct_runtime_driver_lazy_for_test()
            .expect("真实 driver 已构造");
        let source = game.shared_ingress();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = source.inner.lock().expect("首次 ingress 加锁正常");
            panic!("shutdown-ingress-poison-fixture");
        }))
        .is_err());
        let failure = game
            .shutdown()
            .expect_err("ingress close 失败不能回成功 ack");
        assert_eq!(failure.primary.stage, "ingress_close");
        assert!(
            failure.primary.detail.contains("1250"),
            "保留真实 ingress poison fault"
        );
        let completion = failure
            .completion
            .expect("close 失败不能提前跳过原 driver 清理");
        assert_eq!(completion.owned_workers, 3);
        assert_eq!(completion.joined_workers, 3);
        assert_eq!(completion.worker_results.len(), 3);
    }

    #[test]
    #[cfg(all(test, libos_native))]
    fn shutdown_retains_session_primary_and_ingress_secondary_after_real_cleanup() {
        let mut game = game();
        game.construct_runtime_driver_lazy_for_test()
            .expect("真实 driver 已构造");
        game.poison = Some(StepFatal::InvariantViolation {
            location: "shutdown-original-primary".to_owned(),
            description: "活动 session 首错".to_owned(),
        });
        let source = game.shared_ingress();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = source.inner.lock().expect("首次 ingress 加锁正常");
            panic!("shutdown-ingress-secondary-fixture");
        }))
        .is_err());
        let failure = game.shutdown().expect_err("首错与 close 次错不得洗成成功");
        assert_eq!(failure.primary.stage, "session_poison");
        assert!(failure.primary.detail.contains("shutdown-original-primary"));
        assert!(
            failure
                .secondary
                .iter()
                .any(|issue| issue.stage == "ingress_close" && issue.detail.contains("1250")),
            "ingress close 的真实失败不能丢失"
        );
        let completion = failure.completion.expect("多个错误仍需真实清理原 owner");
        assert_eq!(completion.owned_workers, 3);
        assert_eq!(completion.joined_workers, 3);
        assert_eq!(completion.worker_results.len(), 3);
        assert_eq!((completion.group_finals, completion.desk_finals), (0, 0));
    }

    fn game() -> GameSession {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(0);
        setup.npcs.inst_count = 0;
        let mut second = setup.stocks[0].clone();
        second.code = crate::StockCode("600889".to_owned());
        setup.stocks.push(second);
        GameSession::new(setup, 42).unwrap()
    }

    fn buy(game: &GameSession, stock: usize) -> Intent {
        let spec_code = game.state.setup.stocks[stock].code.0.clone();
        Intent::PlaceLimit {
            code: game
                .stock_id(&spec_code)
                .expect("setup stock must be in catalog"),
            side: Side::Buy,
            price: LimitPrice::Fixed(Money::from_cents(990)),
            qty: 100,
        }
    }

    /// 真实 step 全链路（clone→freeze→执行→commit，binding 换 fork）多轮：
    /// 外部输入每笔恰好受理一次——订单 id 不重复（不重）、每笔都有受理（不丢）、
    /// 无一被拒绝；结束时无滞留未消费输入。
    #[test]
    fn real_step_chain_delivers_each_external_input_exactly_once_across_forks() {
        let mut game = game();
        game.fixture_account_mut(&AccountId(0))
            .unwrap()
            .fixture_set_cash(Money::from_cents(100_000_000));
        let source = game.shared_ingress();
        let mut accepted: Vec<u64> = Vec::new();
        for _ in 0..4 {
            source
                .enqueue_player_intent(AccountId(0), buy(&game, 0))
                .unwrap();
            // D2 登记：staged handover 注入面为旧管线专有——显式走旧管线契约入口。
            let events = game.step_pipeline_contract().unwrap();
            accepted.extend(events.iter().filter_map(|event| match event {
                crate::Event::OrderAccepted { account, id, .. } if *account == AccountId(0) => {
                    Some(id.0)
                }
                _ => None,
            }));
            assert!(
                !events.iter().any(
                    |event| matches!(event, crate::Event::IntentRejected { account, .. } if *account == AccountId(0))
                ),
                "外部输入不应被拒绝"
            );
        }
        assert_eq!(accepted.len(), 4, "每笔外部输入恰好受理一次（不丢不重）");
        let distinct: std::collections::BTreeSet<_> = accepted.iter().collect();
        assert_eq!(
            distinct.len(),
            accepted.len(),
            "订单 id 不得重复（重复受理）"
        );
        assert!(
            game.save().unwrap().pending_player.is_empty(),
            "全部输入已被消费，无滞留"
        );
    }

    /// 原生生产入口（`step_via_runtime`）多输入/多拍严格一次：
    /// 每拍经 shared ingress 入队两笔可区分的玩家输入（不同股票 + 不同限价，
    /// 各笔跨拍唯一），逐拍走真实 runtime 路径。
    /// 每拍受理多重集必须与当拍入队多重集逐笔相等（不丢不重、不跨拍串位），
    /// 订单 id 全局不重复，结束时无滞留未消费输入。
    #[test]
    fn runtime_step_delivers_each_external_input_exactly_once_across_ticks() {
        let mut game = game();
        game.fixture_account_mut(&AccountId(0))
            .unwrap()
            .fixture_set_cash(Money::from_cents(100_000_000));
        let source = game.shared_ingress();
        let mut accepted_ids: Vec<u64> = Vec::new();
        for tick in 0..3u32 {
            // 每笔输入 (股票, 限价) 在全测试内唯一——丢失/重复/跨拍串位
            // 都会破坏当拍多重集，而不是被总数抵消。
            let mut expected = [
                (
                    crate::StockId(0),
                    Money::from_cents(990 + 2 * i64::from(tick)),
                ),
                (crate::StockId(1), Money::from_cents(1000 + i64::from(tick))),
            ];
            for (code, price) in expected {
                source
                    .enqueue_player_intent(
                        AccountId(0),
                        Intent::PlaceLimit {
                            code,
                            side: Side::Buy,
                            price: LimitPrice::Fixed(price),
                            qty: 100,
                        },
                    )
                    .unwrap();
            }
            let events = game.step_via_runtime().expect("真实 runtime 生产拍");
            let mut accepted: Vec<(crate::StockId, Money)> = Vec::new();
            for event in &events {
                match event {
                    crate::Event::OrderAccepted {
                        account,
                        code,
                        id,
                        price,
                        ..
                    } if *account == AccountId(0) => {
                        accepted_ids.push(id.0);
                        accepted.push((*code, *price));
                    }
                    crate::Event::IntentRejected { account, .. } if *account == AccountId(0) => {
                        panic!("外部输入不应被拒绝（第 {tick} 拍）");
                    }
                    _ => {}
                }
            }
            accepted.sort();
            expected.sort();
            assert_eq!(
                accepted,
                expected.to_vec(),
                "第 {tick} 拍受理多重集必须与当拍入队多重集逐笔相等"
            );
        }
        let distinct: std::collections::BTreeSet<_> = accepted_ids.iter().collect();
        assert_eq!(
            distinct.len(),
            accepted_ids.len(),
            "订单 id 不得重复（重复受理）"
        );
        assert!(
            game.state.pending_player.is_empty(),
            "全部输入已被消费，无滞留"
        );
        assert!(
            game.save().unwrap().pending_player.is_empty(),
            "存档投影同样无滞留输入"
        );
    }

    /// 失败回灌契约（原生 runtime 入口）：冻结与路由已完成、安装段失败时，
    /// World 该拍已提交，会话侧 `pending_player` 保全部输入（回执 ordinal
    /// 不重算）。`poison_failed_step`（failure.rs）只封存 `GameSession.poison`
    /// 与 ingress terminal，不置死 `World.is_terminal`；因此经 Session 的
    /// 重试与再次入队都被显式拒绝——不伪造可重试。
    #[test]
    fn runtime_step_failure_preserves_pending_player_and_poisons_ingress() {
        let mut game = game();
        game.fixture_account_mut(&AccountId(0))
            .unwrap()
            .fixture_set_cash(Money::from_cents(100_000_000));
        let source = game.shared_ingress();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 1))
            .unwrap();
        game.step_via_runtime().expect("首拍建立常驻驱动器");
        // 第二拍：冻结+路由已完成，安装段失败（World 该拍已提交，会话安装中止）。
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 1))
            .unwrap();
        game.inject_runtime_install_failure();
        let fatal = game
            .step_via_runtime()
            .expect_err("安装失败必须显式返回错误");
        assert!(
            fatal.to_string().contains("安装失败注入"),
            "失败可辨识为注入的安装失败：{fatal}"
        );
        assert_eq!(
            game.state.pending_player.len(),
            1,
            "失败后会话 pending_player 保全（回灌，不丢输入）"
        );
        let pending = &game.state.pending_player[0];
        assert_eq!(pending.owner, AccountId(0), "回灌输入归属账户不变");
        assert_eq!(
            pending.account_ordinal, 1,
            "回灌保留原账户受理 ordinal（不重算回执）"
        );
        assert_eq!(
            pending.stock_ordinal, 1,
            "回灌保留原股票受理 ordinal（不重算回执）"
        );
        match &pending.intent {
            Intent::PlaceLimit {
                code,
                side,
                price,
                qty,
            } => {
                assert_eq!(*code, crate::StockId(1), "回灌输入目标股不变");
                assert_eq!(*side, Side::Buy);
                assert_eq!(*price, LimitPrice::Fixed(Money::from_cents(990)));
                assert_eq!(*qty, 100);
            }
            other => panic!("回灌输入种类不符：{other:?}"),
        }
        // poison 封口：GameSession 与 ingress 封存首错，经 Session 的重试与
        // 入队都被显式拒绝（本测试不断言 World 终态）。
        assert_eq!(game.poison_reason(), Some(&fatal), "失败必须 poison 会话");
        assert_eq!(
            game.step_via_runtime().unwrap_err(),
            fatal,
            "poison 后重试返回首错（不静默重放）"
        );
        assert_eq!(
            game.state.pending_player.len(),
            1,
            "被拒绝的重试不得再次消费 pending"
        );
        assert!(matches!(
            source.enqueue_player_intent(AccountId(0), buy(&game, 0)),
            Err(SessionError::Step(actual)) if actual == fatal
        ));
    }

    #[test]
    fn concurrent_external_receive_precedes_private_npc_completion() {
        let mut game = game();
        let source = game.shared_ingress();
        let player_intent = buy(&game, 0);
        let npc_intent = buy(&game, 0);
        let mut candidate = game.clone_for_tick_shadow().unwrap();
        let (completed_tx, completed_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                source
                    .enqueue_player_intent(AccountId(0), player_intent)
                    .unwrap();
                completed_tx.send(()).unwrap();
            });
            completed_rx
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            let npc = candidate
                .receive_private_intent(AccountId(0), npc_intent)
                .unwrap();
            let player = game
                .ingress
                .as_ref()
                .unwrap()
                .snapshot()
                .unwrap()
                .0
                .remove(0);
            assert!(player.account_ordinal < npc.account_ordinal);
            assert!(player.stock_ordinal < npc.stock_ordinal);
        });
    }

    #[test]
    fn cutoff_keeps_late_external_input_for_next_tick() {
        let mut game = game();
        let source = game.shared_ingress();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let mut candidate = game.clone_for_tick_shadow().unwrap();
        candidate.freeze_shared_ingress().unwrap();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 1))
            .unwrap();
        assert_eq!(candidate.state.pending_player.len(), 1);
        game.commit_tick_shadow(candidate);
        let mut next = game.clone_for_tick_shadow().unwrap();
        next.freeze_shared_ingress().unwrap();
        assert_eq!(next.state.pending_player.len(), 2);
        assert_eq!(next.state.pending_player[1].account_ordinal, 1);
        assert_eq!(source.lock().unwrap().inputs.len(), 1);
    }

    #[test]
    fn discarded_candidate_does_not_lose_external_inputs_or_publish_private_batch() {
        let mut game = game();
        let source = game.shared_ingress();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let before = game.business_state_hash().unwrap();
        let mut failed = game.clone_for_tick_shadow().unwrap();
        failed.freeze_shared_ingress().unwrap();
        failed
            .receive_private_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        drop(failed);
        assert_eq!(game.business_state_hash().unwrap(), before);
        let mut retry = game.clone_for_tick_shadow().unwrap();
        retry.freeze_shared_ingress().unwrap();
        assert_eq!(retry.state.pending_player.len(), 1);
        // 批四：跨 tick 载体删除——失败后无可消费 NPC 批（staged 槽为空）。
        assert!(crate::session::pipeline::staged_decision::take_any().is_none());
        assert_eq!(retry.state.pending_player[0].account_ordinal, 0);
    }

    #[test]
    fn checkpoint_reader_retains_consumed_inputs_until_rollback_finishes() {
        let mut game = game();
        let source = game.shared_ingress();
        let checkpoint = game.clone_for_tick_shadow().unwrap();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let mut candidate = game.clone_for_tick_shadow().unwrap();
        candidate.freeze_shared_ingress().unwrap();
        candidate.state.pending_player.clear();
        game.commit_tick_shadow(candidate);
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 1))
            .unwrap();
        assert_eq!(
            game.ingress.as_ref().unwrap().snapshot().unwrap().0.len(),
            1
        );
        assert_eq!(source.lock().unwrap().inputs.len(), 2);
        game = checkpoint;
        game.freeze_shared_ingress().unwrap();
        assert_eq!(game.state.pending_player.len(), 2);
        assert_eq!(game.state.pending_player[0].account_ordinal, 0);
        assert_eq!(game.state.pending_player[1].account_ordinal, 1);
    }

    #[test]
    fn replacement_seals_poisoned_ingress_without_losing_old_fault_or_new_generation() {
        let mut old = game();
        let mut new = game();
        let source = old.shared_ingress();
        let poisoned = source.clone();
        assert!(std::thread::spawn(move || {
            let _guard = poisoned.inner.lock().unwrap();
            panic!("注入旧入口中毒");
        })
        .join()
        .is_err());
        let mut binding = (1, source.clone());
        let plan = super::super::replacement::ReplacementPlan::prepare(1).unwrap();
        plan.fence_retiring_ingress(1, &source).unwrap();
        assert_eq!(binding.0, 1, "提前封口不能伪装已换代");
        assert!(source.inner.is_poisoned());
        assert!(source
            .enqueue_player_intent(AccountId(0), buy(&old, 0))
            .is_err());
        super::super::replacement::ReplacementPlan::prepare(1)
            .unwrap()
            .install_ingress(&mut binding, new.shared_ingress())
            .unwrap();
        assert_eq!(binding.0, 2);
        assert!(source.inner.is_poisoned());
        assert!(source.inner.lock().err().unwrap().get_ref().closed);
        assert!(source
            .enqueue_player_intent(AccountId(0), buy(&old, 0))
            .is_err());
        assert!(binding
            .1
            .enqueue_player_intent(AccountId(0), buy(&new, 0))
            .is_ok());
    }

    #[test]
    fn closed_generation_and_non_player_are_rejected_before_receipt_allocation() {
        let mut game =
            GameSession::new(crate::session::npc_working_quote_tests::quote_setup(0), 42).unwrap();
        let source = game.shared_ingress();
        let cursors = serde_json::to_value(&source.lock().unwrap().receipts).unwrap();
        assert!(matches!(
            source.enqueue_player_intent(AccountId(99), buy(&game, 0)),
            Err(SessionError::UnknownPlayer(_))
        ));
        assert!(matches!(
            source.enqueue_player_intent(AccountId(1), buy(&game, 0)),
            Err(SessionError::NotPlayer(_))
        ));
        source.close().unwrap();
        assert!(source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .is_err());
        assert_eq!(
            serde_json::to_value(&source.lock().unwrap().receipts).unwrap(),
            cursors
        );
        assert!(source.lock().unwrap().inputs.is_empty());
    }

    #[test]
    fn private_plan_receipt_uses_the_same_source_as_late_player_and_npc() {
        let mut game = game();
        let source = game.shared_ingress();
        let mut candidate = game.clone_for_tick_shadow().unwrap();
        candidate.freeze_shared_ingress().unwrap();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let plan = candidate
            .receive_private_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let npc = candidate
            .receive_private_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        assert_eq!(plan.account_ordinal, 1);
        assert_eq!(plan.stock_ordinal, 1);
        assert_eq!(npc.account_ordinal, 2);
        assert_eq!(npc.stock_ordinal, 2);
        assert_eq!(
            candidate
                .save()
                .unwrap()
                .ingress_receipt_cursors
                .next_account_ordinal[&AccountId(0)],
            3
        );
    }

    #[test]
    fn production_step_cash_winner_follows_cross_source_receive_order() {
        for player_first in [true, false] {
            let mut game = game();
            game.fixture_account_mut(&AccountId(0))
                .unwrap()
                .fixture_set_cash(Money::from_cents(100_000));
            let source = game.shared_ingress();
            let player = buy(&game, 0);
            let npc = buy(&game, 1);
            let receipt = if player_first {
                source.enqueue_player_intent(AccountId(0), player).unwrap();
                game.receive_private_intent(AccountId(0), npc).unwrap()
            } else {
                let receipt = game.receive_private_intent(AccountId(0), npc).unwrap();
                source.enqueue_player_intent(AccountId(0), player).unwrap();
                receipt
            };
            crate::session::pipeline::staged_decision::stage(
                crate::session::pipeline::NpcDecisionHandover::new(
                    game.tick(),
                    Vec::new(),
                    vec![receipt],
                    Vec::new(),
                ),
            );
            // D2 登记：staged handover 注入面为旧管线专有——显式走旧管线契约入口。
            let events = game.step_pipeline_contract().unwrap();
            let accepted = events
                .iter()
                .filter_map(|event| match event {
                    crate::Event::OrderAccepted { account, code, .. }
                        if *account == AccountId(0) =>
                    {
                        Some(code)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            let winner_spec_code = game.state.setup.stocks[usize::from(!player_first)]
                .code
                .0
                .clone();
            let winner = game
                .stock_id(&winner_spec_code)
                .expect("setup stock must be in catalog");
            assert_eq!(accepted, vec![&winner]);
            assert_eq!(events.iter().filter(|event| matches!(event, crate::Event::IntentRejected { account, reason: crate::RejectionReason::InsufficientCash, .. } if *account == AccountId(0))).count(), 1);
        }
    }

    #[test]
    fn production_step_same_price_stock_order_follows_cross_source_receipts() {
        for player_first in [true, false] {
            let mut game = game();
            let source = game.shared_ingress();
            let player = buy(&game, 0);
            let mut npc = buy(&game, 0);
            if let Intent::PlaceLimit { qty, .. } = &mut npc {
                *qty = 200;
            }
            let received = if player_first {
                source.enqueue_player_intent(AccountId(0), player).unwrap();
                game.receive_private_intent(AccountId(0), npc).unwrap()
            } else {
                let received = game.receive_private_intent(AccountId(0), npc).unwrap();
                source.enqueue_player_intent(AccountId(0), player).unwrap();
                received
            };
            crate::session::pipeline::staged_decision::stage(
                crate::session::pipeline::NpcDecisionHandover::new(
                    game.tick(),
                    Vec::new(),
                    vec![received],
                    Vec::new(),
                ),
            );
            // D2 登记：staged handover 注入面为旧管线专有——显式走旧管线契约入口。
            let events = game.step_pipeline_contract().unwrap();
            let accepted = events
                .iter()
                .filter_map(|event| match event {
                    crate::Event::OrderAccepted {
                        account,
                        remaining_qty,
                        ..
                    } if *account == AccountId(0) => Some(*remaining_qty),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                accepted,
                if player_first {
                    vec![100, 200]
                } else {
                    vec![200, 100]
                }
            );
        }
    }

    #[test]
    fn failed_private_receipt_gap_restores_without_losing_real_player_inputs() {
        let mut game = game();
        let source = game.shared_ingress();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let mut discarded = game.clone_for_tick_shadow().unwrap();
        discarded.freeze_shared_ingress().unwrap();
        let receipt = discarded
            .receive_private_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        crate::session::pipeline::staged_decision::stage(
            crate::session::pipeline::NpcDecisionHandover::new(
                discarded.tick(),
                Vec::new(),
                vec![receipt],
                Vec::new(),
            ),
        );
        drop(discarded);
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        let save = game.save().unwrap();
        assert_eq!(
            save.pending_player
                .iter()
                .map(|receipt| receipt.account_ordinal)
                .collect::<Vec<_>>(),
            vec![0, 2]
        );
        // 批四：save 结构上不含 pending_npc 键（跨 tick 载体删除）。
        assert!(serde_json::to_value(&save)
            .unwrap()
            .get("pending_npc")
            .is_none());
        assert_eq!(
            save.ingress_receipt_cursors.next_account_ordinal[&AccountId(0)],
            3
        );
        let mut restored = GameSession::restore(&save).unwrap();
        assert_eq!(restored.step().unwrap().iter().filter(|event| matches!(event, crate::Event::OrderAccepted { account, .. } if *account == AccountId(0))).count(), 2);
    }
    #[test]
    fn suspended_authority_rejects_direct_producers_before_receipt_and_does_not_reopen_closed_generation(
    ) {
        let mut game = game();
        let source = game.shared_ingress();
        let before = serde_json::to_value(source.receipts_probe()).unwrap();
        source.suspend().unwrap();
        assert!(source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .is_err());
        assert!(source.receive_private(AccountId(0), buy(&game, 0)).is_err());
        assert_eq!(
            serde_json::to_value(source.receipts_probe()).unwrap(),
            before
        );
        source.resume().unwrap();
        source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .unwrap();
        source.close().unwrap();
        assert!(source.resume().is_err());
        assert!(source
            .enqueue_player_intent(AccountId(0), buy(&game, 0))
            .is_err());
    }
}
