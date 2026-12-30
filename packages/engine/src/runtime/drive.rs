//! runtime 驱动器纵切（批 8d）：`step_frame` 切换本体的可运行预演。
//!
//! 形态：`RuntimeDriver` 持常驻 World（组/交易部线程跨 tick 存活，账户在
//! 组线程内演进——不经每步重建）；`step` = 协调者一个 tick（广播 Start→
//! 收束→安装）+ 账户/行情回写 `GameSession` + 事件/TickFrame 组装返回。
//!
//! **已接面**：账户现金/持仓回写（`fixture_account_mut` 直改入口，X1 标记）、
//! tick 前进、Trade 事件（双腿事实→`Event::Trade`+`EventStableKey::for_event`
//! 身份域）、公共态安装。**登记批 8e**：撤单/到期/竞价事件、AuctionPoint、
//! envelope/receipt/公司域/civil 面（协调者全局域全量迁移）、默认翻转与
//! 旧管线退役、集成测试批量迁移。切换前 step_frame 主路径保持旧管线。

use super::bridge::{accounts_projection_from_session, world_spec_from_setup};
use super::decision::{DecisionSetup, NpcProfile};
use super::event_bridge::{collect_lifecycle, project_auction_events, project_lifecycle_events};
use super::type_aliases::{DeliveryBatch, GroupAccountShard, GroupAccountShards};
use super::world::World;
use std::sync::Arc;
mod administrative_mirror;
mod company_commands;
mod convergence;
pub(crate) use administrative_mirror::AdministrativeBaseline;
mod handover;
mod shutdown;
mod static_projection;
mod sync_inputs;
use crate::money::Money;
use crate::strategy::StrategyData;
use crate::{AccountId, Event, GameSession, SessionSetup};
pub(crate) use convergence::{PreparedDriverCalendar, PreparedDriverStep};
pub(crate) use static_projection::PreparedStaticRead;

#[derive(Debug)]
pub(crate) struct RuntimeDriverConstructionError {
    description: String,
    pub(crate) cleanup_failed: bool,
}

impl From<String> for RuntimeDriverConstructionError {
    fn from(description: String) -> Self {
        Self {
            description,
            cleanup_failed: false,
        }
    }
}
impl From<&str> for RuntimeDriverConstructionError {
    fn from(description: &str) -> Self {
        description.to_owned().into()
    }
}
impl std::fmt::Display for RuntimeDriverConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.description.fmt(f)
    }
}

/// Trade 账户身份只取真实名册；整批解析与编号成功后才推进事件游标。
fn project_trade_events_for_roster(
    trades: &[super::protocol::DeskTradeFact],
    id_map: &[AccountId],
    accounts_per_group: usize,
    next_seq: &mut u64,
) -> Result<Vec<Event>, String> {
    if accounts_per_group == 0 {
        return Err("成交事件名册的 accounts_per_group 必须大于零".to_owned());
    }
    let resolve = |owner: super::Owner| {
        let local = usize::try_from(owner.1)
            .map_err(|_| format!("成交事件 Owner 局部坐标无法表示：{owner:?}"))?;
        if local >= accounts_per_group {
            return Err(format!("成交事件 Owner 局部坐标越界：{owner:?}"));
        }
        let index = usize::from(owner.0)
            .checked_mul(accounts_per_group)
            .and_then(|start| start.checked_add(local))
            .ok_or_else(|| format!("成交事件 Owner 名册坐标溢出：{owner:?}"))?;
        id_map
            .get(index)
            .copied()
            .ok_or_else(|| format!("成交事件 Owner 不在真实名册：{owner:?}"))
    };
    let mut candidate_seq = *next_seq;
    let events = trades
        .iter()
        .map(|trade| {
            let maker = resolve(trade.maker)?;
            let taker = resolve(trade.taker)?;
            candidate_seq = candidate_seq
                .checked_add(1)
                .ok_or_else(|| "成交事件 seq 溢出".to_owned())?;
            Ok(Event::Trade {
                seq: candidate_seq,
                code: crate::StockId(u32::from(trade.stock)),
                price: Money::from_cents(trade.price),
                qty: trade.qty,
                maker,
                taker,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    *next_seq = candidate_seq;
    Ok(events)
}

#[cfg(test)]
#[path = "drive_event_identity_tests.rs"]
mod event_identity_tests;

/// Q2 批 3：账户分片覆盖校验——本拍 desk 事实（成交双腿/生命周期/回执）
/// 的每个 owner 必须在对应组分片中（组端 undo 集漏标即红——不静默装
/// 陈旧镜像；原 validate_sparse_echo_reply"缺项=RuntimeError"语义的
/// 等价物，请求集改述为本拍事实集）。独立自由函数供负控单测直击。
pub(crate) fn ensure_fact_owners_covered_arc(
    fact_rec: Option<&super::world::TickRecord>,
    snapshots: &[GroupAccountShard],
    accounts_per_group: usize,
) -> Result<(), String> {
    // 复核登记项收口（sealtop 批）：覆盖校验只消费 local 下标——Arc
    // 分片形态直接迭代（零 GroupAccount 深拷贝；原逐条值形态重组=每拍
    // 无谓拷贝税，dirty 集增大时随账户数线性放大）。
    ensure_fact_owners_covered_locals(
        fact_rec,
        snapshots
            .iter()
            .map(|arc| arc.iter().map(|(local, _)| *local)),
        accounts_per_group,
    )
}

#[cfg(test)]
pub(crate) fn ensure_fact_owners_covered(
    fact_rec: Option<&super::world::TickRecord>,
    snapshots: &[Vec<(super::LocalIdx, super::group::GroupAccount)>],
    accounts_per_group: usize,
) -> Result<(), String> {
    ensure_fact_owners_covered_locals(
        fact_rec,
        snapshots
            .iter()
            .map(|group| group.iter().map(|(local, _)| *local)),
        accounts_per_group,
    )
}

/// 覆盖校验核心（单源）：按组迭代分片条目的 local 下标构建 covered 位
/// 图，再核对本拍 desk 事实的每个 owner——缺项显式失败（不静默装陈旧
/// 镜像）。账户实体不进入校验——两种分片形态（Arc 共享/值）共用。
fn ensure_fact_owners_covered_locals<I>(
    fact_rec: Option<&super::world::TickRecord>,
    locals_per_group: I,
    accounts_per_group: usize,
) -> Result<(), String>
where
    I: Iterator,
    I::Item: IntoIterator<Item = super::LocalIdx>,
{
    let Some(rec) = fact_rec else {
        return Ok(());
    };
    let covered: Vec<Vec<bool>> = locals_per_group
        .map(|locals| {
            let mut flags = vec![false; accounts_per_group];
            for local in locals {
                if let Some(flag) = flags.get_mut(local as usize) {
                    *flag = true;
                }
            }
            flags
        })
        .collect();
    let check = |owner: crate::runtime::Owner, what: &str| -> Result<(), String> {
        let (g, local) = (owner.0 as usize, owner.1 as usize);
        let ok = covered
            .get(g)
            .and_then(|flags| flags.get(local))
            .copied()
            .unwrap_or(false);
        if !ok {
            return Err(format!(
                "账户分片缺项（组端 undo 集漏标？）：{what} owner=(g={g}, local={local}) 不在分片"
            ));
        }
        Ok(())
    };
    for fact in &rec.desk_trades {
        check(fact.maker, "成交 maker")?;
        check(fact.taker, "成交 taker")?;
    }
    for fact in &rec.desk_lifecycle {
        check(fact.owner, "生命周期")?;
    }
    // B3 修正注记：desk_receipts（ReceiptKind 全集——价格带外/笼子/非整手/
    // 超上限/相位/撤单窗/已全成/竞价限价/撤单目标不存在/组端资金与可卖
    // 拒绝）均为纯告知类回执，不伴随任何账户域改动，owner 不依赖分片
    // 回写。821a5b27 的原语义是把回执 owner **保守多标**进本地回写集
    // （多装等值无害）；分片直接借用重构后此处错位成"owner 必须在组端
    // 改动分片"的硬约束——纯拒绝拍（如撤他人单的 OrderNotFound 防御
    // 拒绝）owner 无账户改动、天然缺项，B3 memberships 测试首次踩中。
    // 校验范围收窄为账户事实（成交/生命周期），非弱化绊线：回执类无
    // 账户域回写需求，不存在"漏标导致陈旧镜像"的风险面。
    Ok(())
}

/// 只证明同一内存 Session 与当前 epoch 的 owner 身份，不替代 World/Calendar 健康校验。
pub(crate) struct RuntimeAuthorityLease {
    session_identity: std::sync::Weak<()>,
    epoch: u64,
}

impl RuntimeAuthorityLease {
    pub(crate) fn matches(&self, session: &GameSession) -> bool {
        session.matches_runtime_authority(&self.session_identity, self.epoch)
    }
}

/// 一次完整名册校验后签发的私有授权，只能由 RuntimeDriver 构造与消费。
pub(crate) struct SessionAuthorityToken {
    session_identity: std::sync::Weak<()>,
    epoch: u64,
}

/// 常驻 runtime 驱动器。
pub struct RuntimeDriver {
    initial_static_seed: Option<static_projection::InitialStaticSeed>,
    world: World,
    /// 三张真实 owner 覆盖表接管尚未安装的最后整态；不保存逐拍事件历史。
    sync_inputs: crate::runtime::driver_sync::SyncAccumulator<
        std::sync::Arc<super::group::GroupAccount>,
        crate::session::SharedRuntimePersonal,
        (u64, u64),
    >,
    /// 私有输入序号独立于 tick、发布 generation 与公共 event seq。
    sync_source_seq: u64,
    sync_last_source: Option<crate::runtime::source::WorldMirrorSource>,
    /// Owner(组内下标) → 引擎 AccountId（玩家=0 惯例位）。
    pub id_map: Vec<AccountId>,
    /// P2-4：id_map 的 Arc 共享副本（构造一次——session 信封派生快照用，
    /// 免每拍 clone 全名册映射）。
    id_map_shared: std::sync::Arc<Vec<AccountId>>,
    /// 每股 desk 序号游标缓存（最近在途快照收集时的权威值——Sol 四轮
    /// 修复：save 投影/DeskBookMirror 的游标源）。
    desk_next_serials: Vec<u64>,
    /// 事件 seq（协调者全局单调）。
    next_seq: u64,
    /// 本拍 attention 投影已算出“非即时 cadence 到期”；安装后由此门控
    /// INFO 补投，避免每拍再次全表扫描/克隆。
    information_due_after_prepare: bool,
    /// P2-1a 红证计数（cfg(test)）：set_runtime_personal_state 实际安装
    /// 次数——守卫测试断言"安装数==dirty 位计数"（全量重装突变即红）。
    #[cfg(test)]
    personal_installs: u64,
    /// P2-1b：日结（Drain/T+1/AdminBatch 改账户但无逐账户事实事件）后
    /// 置 true——下一 step 全量回写一次（低频路径，语义安全优先）。
    /// P2 复核阻断 2 后改 pub(crate)：生产日结路径（session/failure.rs
    /// 的 ends_day 段）需直接置位（此前仅手动 day_end 设=接线缺口）。
    pub(crate) force_full_accounts: bool,
    /// P2-1b 红证计数（cfg(test)）：账户回写实际写入次数。
    #[cfg(test)]
    account_writes: u64,
    /// candle 退役战役突变旋钮 1（cfg(test)）：安装读路径的 active K
    /// close 篡改 +1 分——判别"install 真从发布版本读"（合同
    /// candle_install_matches_desk_authoristry 开旋钮必红）。批 1 桩：
    /// 读路径未接发布版本，旋钮无效果→旋钮测试红（注入面红先行）。
    #[cfg(test)]
    candle_knob_tamper_active: bool,
    /// candle 退役战役突变旋钮 2（cfg(test)）：安装读路径的
    /// trade_stats.turnover_cents 置 0——判别 stats 2 字段贯通（合同 1
    /// 的 trade_stats 对照红）。批 1 桩同上。
    #[cfg(test)]
    candle_knob_drop_turnover: bool,
    /// INFO 安装后失败注入：验证 terminal/poison 契约，不制造静默半安装。
    #[cfg(test)]
    info_delivery_failure_for_test: bool,
    /// P2-2a：信念全量缓存（全局名册序——稀疏上行增量合并；构造期
    /// =belief_seeds 同源投影，collect_belief 读面由它承载全量语义）。
    belief_cache: Vec<Option<crate::session::SharedRuntimePersonal>>,
    /// 日终清簿事件缓冲（take_drained_events 取走）。
    drained_events: Vec<Event>,
    /// B2 件 5：本拍待安装的个人确认（事件组装段派生存放，**安装成功
    /// 后**才 push 会话——安装失败回滚不残留，重试同 seq 重发不触发
    /// 单调校验的假重复）。
    pending_receipts: Vec<crate::session::personal_trade_history::PendingTradeReceipt>,
    pending_retail: Vec<super::retail_lifecycle::Fact>,
    pending_retail_rejections: Vec<(AccountId, crate::StockId, crate::RejectionReason)>,
    #[cfg(feature = "simulation-diagnostics")]
    pending_causal: Vec<super::diagnostics::DeskCausalFact>,
    #[cfg(feature = "simulation-diagnostics")]
    pending_decision_traces: Vec<super::diagnostics::GroupDecisionTrace>,
    #[cfg(feature = "simulation-diagnostics")]
    terminal_causal: Option<(
        Option<crate::diagnostics::causal::FactTime>,
        Vec<super::diagnostics::DeskCausalFact>,
        crate::session::StepFatal,
    )>,
    #[cfg(all(test, feature = "simulation-diagnostics"))]
    unresolved_causal_source_for_test: bool,
    /// 路由层拒收待投影（D5 组端校验：qty=0 等——(code, owner)，本拍
    /// 事件组装时分配 seq 投影为 IntentRejected）。
    pending_rejections: Vec<(crate::StockId, crate::AccountId)>,
    /// 每组账户数（多组形态的 Owner(g,l)→全局名册映射基；单组=名册长，
    /// owner.0 恒 0 时 g*k+l==l 兼容）。翻转批组参数化（探针负载用）。
    accounts_per_group: usize,
    plan_owners: super::plan_ownership::OwnerGroups,
    /// 构造时固定，所有组的计划 policy 必须一致。
    plan_policy: crate::plans::PlanPolicy,
    /// D5 #4：首买经历 init 待办（回写/投影段收集、个人态回写后执行）。
    pending_hold_inits: Vec<(crate::AccountId, crate::StockId, u64, i64)>,
    /// 已投递的库版本（Belief-1b·下：稀疏判据）。
    last_library_version: Option<u32>,
    /// P2-4b：上一拍在途单快照基线（信封账本增量维护的差分源——
    /// None=基线缺失，首拍全量重建后建立）。
    resting_echo_prev: Option<Vec<Vec<super::protocol::RestingFact>>>,
    /// Sol 终审四审 A2：保留构造期日 K 历史长度快照的求值与生命周期；
    /// 当前 install_candles 已改从发布版本读取，不消费此历史基准。
    _initial_candle_history_len: std::collections::BTreeMap<crate::StockId, usize>,
    /// P2-4a→4b 红证旋钮（cfg(test)）：强制每拍全量重建信封账本
    ///（增量路径 A/B 等价守卫的对照臂）。
    #[cfg(test)]
    force_full_envelope_rebuild: bool,
    /// 最后释放：World 必须先 Drop/shutdown/join，再让 Session 的 Weak 失效。
    authority_lease: std::sync::Arc<RuntimeAuthorityLease>,
    #[cfg(test)]
    plan_ownership_scans: std::cell::Cell<usize>,
}

impl RuntimeDriver {
    #[cfg(test)]
    pub(crate) fn plan_ownership_scans_for_test(&self) -> usize {
        self.plan_ownership_scans.get()
    }

    pub(crate) fn ensure_session_authority(&self, session: &GameSession) -> Result<(), String> {
        self.authorize_session(session).map(|_| ())
    }

    pub(crate) fn authorize_session(
        &self,
        session: &GameSession,
    ) -> Result<SessionAuthorityToken, String> {
        let token = self.ensure_authority_identity(session)?;
        self.ensure_plan_ownership()?;
        Ok(token)
    }

    fn ensure_authority_identity(
        &self,
        session: &GameSession,
    ) -> Result<SessionAuthorityToken, String> {
        if !std::sync::Weak::ptr_eq(
            &self.authority_lease.session_identity,
            &session.runtime_authority_identity(),
        ) {
            return Err("driver Session 身份不匹配，拒绝写入其他会话".to_owned());
        }
        if !self.authority_lease.matches(session) {
            return Err("driver authority_epoch 已失效，拒绝旧 owner 写入".to_owned());
        }
        Ok(SessionAuthorityToken {
            session_identity: std::sync::Weak::clone(&self.authority_lease.session_identity),
            epoch: self.authority_lease.epoch,
        })
    }

    /// 仅复核一次性授权的 Session 与 epoch；名册内容须由签发时的完整校验保证。
    pub(crate) fn ensure_authorized_session_authority(
        &self,
        session: &GameSession,
        token: SessionAuthorityToken,
    ) -> Result<(), String> {
        self.ensure_authority_identity(session)?;
        if !std::sync::Weak::ptr_eq(
            &self.authority_lease.session_identity,
            &token.session_identity,
        ) || self.authority_lease.epoch != token.epoch
        {
            return Err("driver Session 身份不匹配，拒绝写入其他会话".to_owned());
        }
        Ok(())
    }

    fn ensure_plan_ownership(&self) -> Result<(), String> {
        #[cfg(test)]
        {
            self.plan_ownership_scans
                .set(self.plan_ownership_scans.get() + 1);
        }
        if self.id_map.as_slice() != self.id_map_shared.as_slice()
            || !self
                .plan_owners
                .matches_layout(self.world.n_groups(), self.accounts_per_group)
        {
            return Err("计划名册或组布局已改变；请重新构造 RuntimeDriver".to_owned());
        }
        Ok(())
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub(crate) fn pending_decision_traces(&self) -> &[super::diagnostics::GroupDecisionTrace] {
        &self.pending_decision_traces
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub(crate) fn finish_decision_trace_install(&mut self) {
        self.pending_decision_traces.clear();
    }

    /// 个体策略投影（D3 台账收口）：账户已采样策略 → 三族 StrategyData
    /// 全参数（含风格修饰——与旧管线决策输入逐字段同源）。
    pub fn individual_strategy_data(
        strategy: &crate::account::StoredStrategy,
    ) -> Result<StrategyData, String> {
        let state = strategy
            .production_state()
            .map_err(|e| format!("策略状态提取失败：{e:?}"))?;
        Ok(match state {
            crate::strategy::StrategyState::ZiNoise(s) => s.strategy_data(),
            crate::strategy::StrategyState::Momentum(s) => s.strategy_data(),
            crate::strategy::StrategyState::BeliefInstitution(s) => s.strategy_data(),
        })
    }

    /// 基线回退（无策略账户/玩家）：族基线参数（setup 配置面）。
    fn baseline_strategy_data(setup: &SessionSetup, _i: usize) -> StrategyData {
        let params = &setup.strategy_params;
        StrategyData::retail(
            params.retail.arrival_rate,
            params.retail.order_size_mean,
            params.retail.chase_prob,
        )
    }

    /// 组线程的实际决策档案投影；构造器与边界测试共用此入口。
    pub(super) fn profiles_from_session(
        session: &GameSession,
        setup: &SessionSetup,
        ids: &[AccountId],
    ) -> Vec<NpcProfile> {
        let attention: std::collections::BTreeMap<crate::AccountId, (u64, u64)> = session
            .runtime_attention_state()
            .into_iter()
            .map(|(id, due, rng)| (id, (due, rng)))
            .collect();
        // 个体策略投影沿用账户已采样的全参数，不以族基线覆盖个体差异。
        (0..ids.len().max(1))
            .map(|i| {
                let id = ids.get(i).copied();
                let account = id.and_then(|id| session.account(id));
                let special_non_npc_kind = account.and_then(|a| match a.kind() {
                    crate::account::AccountKind::IssuerRepurchase
                    | crate::account::AccountKind::EtfMarketMaker
                    | crate::account::AccountKind::StabilizationFund => Some(a.kind()),
                    _ => None,
                });
                let attention_entry = id.and_then(|id| attention.get(&id)).copied();
                let strategy = if let Some(kind) = special_non_npc_kind {
                    // NpcProfile 的参数槽必填；专户 kind 保真使 decide_data 恒空，
                    // 零值仅承载该 kind 不读取的字段，不给专户分配零售基线策略。
                    StrategyData {
                        kind,
                        ..StrategyData::retail(0.0, 0, 0.0)
                    }
                } else {
                    match account.and_then(|a| a.strategy()) {
                        Some(strategy) => Self::individual_strategy_data(strategy)
                            .unwrap_or_else(|e| panic!("个体策略投影失败：{e}")),
                        None => Self::baseline_strategy_data(setup, i),
                    }
                };
                let fallback_due = if id.is_none()
                    || account.is_some_and(|a| {
                        matches!(
                            a.kind(),
                            crate::account::AccountKind::Player
                                | crate::account::AccountKind::IssuerRepurchase
                                | crate::account::AccountKind::EtfMarketMaker
                                | crate::account::AccountKind::StabilizationFund
                        )
                    }) {
                    u64::MAX
                } else {
                    (i % 8) as u64
                };
                let attention_base = id
                    .map(|id| session.runtime_attention_base_for(&id))
                    .unwrap_or(None)
                    // 无 attention 的非自主账户永不到期，占位值不会参与观察。
                    .unwrap_or(1.0);
                let retail_style = id
                    .and_then(|id| session.account(id))
                    .and_then(|a| a.strategy().and_then(|s| s.retail_style()));
                let (due, seed) = match attention_entry {
                    Some((due, rng)) => (due, rng),
                    None => (
                        fallback_due,
                        0x5EED_0000_0000_0001u64.wrapping_add(i as u64),
                    ),
                };
                NpcProfile {
                    strategy,
                    seed,
                    // 账户语义优先于已存 attention，Some/None 均不能唤醒专户。
                    next_due: if special_non_npc_kind.is_some() {
                        u64::MAX
                    } else {
                        due
                    },
                    attention_base,
                    retail_style,
                }
            })
            .collect()
    }

    /// 从会话构造驱动器（配置面+账户面投影；全 retail 决策缺省装配）。
    /// Sol 二审修复集 5：决策档案恢复会话 attention 真实状态——
    /// `next_due` ← 会话下次候选 tick、`seed` ← 注意力 RNG 状态
    /// （此前合成固定 seed/`i%8` 初始 due，恢复前后行为不同）。
    /// 无 attention 状态的账户（玩家惯例位）保留合成缺省。
    pub fn from_session(session: &mut GameSession) -> Result<Self, String> {
        Self::from_session_grouped(session, 1)
    }

    /// 多组构造（翻转批探针负载：组数参数化——账户按 id_map 序均分，
    /// 尾组余位空槽；生产 from_session 保持单组）。
    pub fn from_session_grouped(
        session: &mut GameSession,
        n_groups: usize,
    ) -> Result<Self, String> {
        session.check_external_runtime_factory()?;
        let authority_epoch = session.next_runtime_authority_epoch()?;
        let mut driver =
            Self::build_from_session_grouped(session, n_groups, authority_epoch, false).map_err(
                |error| {
                    let description = error.to_string();
                    if error.cleanup_failed {
                        session.poison_runtime_step(
                            crate::session::StepFatal::InvariantViolation {
                                location: "RuntimeDriver::from_session_grouped::cleanup".to_owned(),
                                description: description.clone(),
                            },
                        );
                    }
                    description
                },
            )?;
        session.retire_replaced_internal_runtime_driver();
        session.runtime_clear_resting_for_adoption();
        session.install_runtime_authority_epoch(authority_epoch);
        driver
            .initial_static_seed
            .as_mut()
            .expect("构造期静点种子已准备")
            .revision = session.external_revision();
        session
            .install_external_runtime_authority(std::sync::Arc::downgrade(&driver.authority_lease));
        Ok(driver)
    }

    /// lazy 接管先构造私有 World；旧 Session 在完整静点 candidate 校验前保持原值。
    pub(crate) fn prepare_from_session_grouped(
        session: &GameSession,
        n_groups: usize,
        authority_epoch: u64,
    ) -> Result<Self, RuntimeDriverConstructionError> {
        Self::build_from_session_grouped(session, n_groups, authority_epoch, true)
    }

    fn build_from_session_grouped(
        session: &GameSession,
        n_groups: usize,
        authority_epoch: u64,
        static_handover: bool,
    ) -> Result<Self, RuntimeDriverConstructionError> {
        // 两个 factory 都在旧簿接管、线程启动或任何输入消费前验证 Calendar。
        session
            .prepare_market_calendar_projection()
            .map_err(|error| error.to_string())?;
        let mut setup: SessionSetup = session.export_setup_for_runtime();
        // StockId 按代码升序分配；交易部、账户矩阵与报价数组必须共用该顺序。
        setup
            .stocks
            .sort_unstable_by(|a, b| a.code.0.cmp(&b.code.0));
        let n_stocks = setup.stocks.len();
        let (cash_raw, shares_raw, invested_raw, recovered_raw, frozen_raw, ever_held_raw, ids) =
            accounts_projection_from_session(session, n_stocks);
        let npcs = ids.len();
        let personal_presence = session.runtime_personal_presence()?;
        // 翻转批组参数化：账户矩阵按组切分（[group][local]——id_map 序
        // 均分、尾组余位零填充；单组 n_groups=1 时与原全量单行等价）。
        let n_groups = n_groups.max(1);
        let per_group = npcs.div_ceil(n_groups);
        fn split_rows<T: Clone>(
            mut row: Vec<T>,
            n_groups: usize,
            per_group: usize,
            pad: T,
        ) -> Vec<Vec<T>> {
            let mut out = Vec::with_capacity(n_groups);
            for _ in 0..n_groups {
                let take = row.drain(..per_group.min(row.len())).collect::<Vec<T>>();
                let mut padded = take;
                padded.resize(per_group, pad.clone());
                out.push(padded);
            }
            out
        }
        // 尾组零位：Vec 行按股数定长（world 的 copy_from_slice 要求）。
        let mut cash = split_rows(cash_raw, n_groups, per_group, 0i64);
        let mut shares = split_rows(shares_raw, n_groups, per_group, vec![0u64; n_stocks]);
        let invested = split_rows(invested_raw, n_groups, per_group, vec![0i64; n_stocks]);
        let recovered = split_rows(recovered_raw, n_groups, per_group, vec![0i64; n_stocks]);
        let frozen = split_rows(frozen_raw, n_groups, per_group, vec![0u64; n_stocks]);
        let ever_held = split_rows(ever_held_raw, n_groups, per_group, vec![false; n_stocks]);
        let mut profiles = Self::profiles_from_session(session, &setup, &ids);
        if setup.config.strategy_mode == crate::StrategyMode::Simple {
            // Real 的玩家占位档案沿用零售参数，Simple 必须按真实账户类型划分名册。
            for (profile, id) in profiles.iter_mut().zip(&ids) {
                profile.strategy.kind = session.account(*id).expect("已投影的账户").kind();
            }
        }
        let decision = DecisionSetup {
            profiles,
            attention_gap_ticks: 4,
        };
        let mut spec = world_spec_from_setup(
            &setup,
            Some(decision),
            Box::new(|_g| Box::new(|_t, _r| super::group::TickPlan::default())),
        )?;
        spec.n_groups = n_groups;
        // Sol 四轮修复：恢复链序号游标贯通——session 权威（save 的
        // book_next_sequences 经 restore 载入旧簿游标；运行中镜像
        // next_serial）投影为新 Desk 的起始 next_serial（空簿也保留
        // 已耗序号——R26）。
        spec.initial_desk_next_serial = session.runtime_book_next_sequences();
        if static_handover {
            if let Some(floor) = session.runtime_legacy_order_id_floor()? {
                for cursor in &mut spec.initial_desk_next_serial {
                    *cursor = (*cursor).max(floor);
                }
            }
        }
        // D3a-2b Belief-1 + D3a-2c 件2：完整个人态构造期投影（id_map 序
        // ——None=非机构位；observe 直调的组内权威承载：六件全投影）。
        {
            let personals = session.runtime_personal_states();
            spec.belief_seeds = (0..npcs.max(1))
                .map(|i| {
                    let id = ids.get(i).copied()?;
                    personals
                        .get(&id)
                        .map(|p| super::world::BeliefParticipantSnapshot {
                            watchlist: p.watchlist.clone(),
                            price_memory: p.price_memory.clone(),
                            information: p.information.clone(),
                            belief: p.belief.clone(),
                            attention: p.attention.clone(),
                            history_reads: p.history_reads.clone(),
                            // D5 #4：零售经验行（retail 位 Some）。
                            retail_experience: session.runtime_retail_experience_for(&id),
                        })
                })
                .collect();
        }
        // Belief-1b·下 补投影：公开库初始 Arc（组内 observe 的
        // discovery_candidates 输入——此前构造期空库，红证
        // d3a2c_group_open_derivation 显红：组内 belief 条目不创建）。
        spec.library = Some(session.runtime_library_handle().1);
        // D3a-2c 件2：决策链根组装投影（catalog 克隆、初始 CompanyReadFacts
        // Arc 共享、名册 AccountId、相位参数——observe 直调的组内输入面）。
        {
            let (catalog, initial_company_facts) = session
                .runtime_company_handles()
                .map_err(|error| error.to_string())?;
            let setup_civil = session.export_setup_for_runtime();
            let chain_params_by_id = session.runtime_chain_params();
            spec.root_projection = Some(std::sync::Arc::new(super::world::RootProjection {
                catalog,
                initial_company_facts,
                account_ids: ids.clone(),
                auction_ticks: setup_civil.auction_ticks,
                closing_auction_ticks: setup_civil.closing_auction_ticks,
                chain_params: ids
                    .iter()
                    .map(|id| chain_params_by_id.get(id).copied())
                    .collect(),
                // D5 #4 retail 链：决策流种子基（npc_seed_base 同源）。
                session_seed: session.runtime_session_seed(),
                urgency_policy: session.runtime_urgency_policy(),
                max_order_qty_limit: session.runtime_max_order_qty_limit(),
                tick_size_cents: session.runtime_tick_size_cents(),
            }));
        }
        // D3a-2：会话预置日 K 历史投影进 desk（链观察的日 K 权威——
        // 此前 desk 从零起，观察面与 session 读面天然分歧）。
        {
            let histories = session.runtime_daily_histories();
            for (idx, stock) in spec.stocks.iter_mut().enumerate() {
                if let Some((bars, _traded)) = histories.get(&crate::StockId(idx as u32)) {
                    // 全量种子投影：traded 由种子条自计（initial=0——
                    // 传入 session.traded_count 会双计）。
                    stock.initial_daily_bars = bars.clone();
                    stock.initial_traded_days = 0;
                }
            }
        }
        // D5 restore 链最后一层（Sol 终审四审预留族重述）：desk 种子的
        // 组端资源预留——**restore 账本与 adopt 旧簿两形态统一**。基线
        // 投影（accounts_projection）读的是 session 公开面：现金=组现金
        // +在途买占用（escrow 加回）、持仓=组 shares+在途卖余量（qty
        // 含在途口径）。组端严格口径须在基线之上反向扣除：
        // · 买种子 purse → 组现金扣减 + buy_purse_held 登记（公开现金
        //   =组现金+占用重建，face 不变；adopt 形态此前不扣——费用
        //   边际滞留组内可再消费）；
        // · 卖种子余量 → 组 shares 扣减 + pending_sell_qty 登记（face
        //   不变；restore 形态此前在 face 之上**加**余量=双计使可卖
        //   翻倍——resting_sell_orders_reserve 显红；adopt 形态不扣
        //   则成交后组侧幻影股，日结全量回写复活已卖持仓）。
        let desk_order_seeds =
            resting_order_seeds_from_session(session, &ids, per_group, static_handover)?;
        {
            let mut purse_by_group = vec![vec![0i64; per_group]; n_groups];
            let mut pending_sell_by_group = vec![vec![vec![0u64; n_stocks]; per_group]; n_groups];
            for (stock, seeds) in desk_order_seeds.iter().enumerate() {
                if stock >= n_stocks {
                    return Err(format!(
                        "desk 种子股索引越界（无法投影）：stock={stock}（股数 {n_stocks}）"
                    )
                    .into());
                }
                for seed in seeds {
                    let (g, l) = (seed.owner.0 as usize, seed.owner.1 as usize);
                    if g >= n_groups || l >= per_group {
                        return Err(format!(
                            "desk 种子组位越界（无法投影）：owner={:?}（组数 {n_groups}，每组 {per_group}）",
                            seed.owner
                        ).into());
                    }
                    match seed.side {
                        crate::orderbook::Side::Buy => {
                            let slot = &mut cash[g][l];
                            *slot = (*slot).checked_sub(seed.purse).ok_or_else(|| {
                                format!(
                                    "desk 买种子 purse 超过组现金（档损坏）：owner={:?}, stock={stock}, purse={}",
                                    seed.owner, seed.purse
                                )
                            })?;
                            purse_by_group[g][l] += seed.purse;
                        }
                        crate::orderbook::Side::Sell => {
                            let slot = &mut shares[g][l][stock];
                            *slot = (*slot).checked_sub(seed.qty).ok_or_else(|| {
                                format!(
                                    "desk 卖种子余量超过组持仓（档损坏）：owner={:?}, stock={stock}, qty={}",
                                    seed.owner, seed.qty
                                )
                            })?;
                            pending_sell_by_group[g][l][stock] += seed.qty;
                        }
                    }
                }
            }
            spec.initial_purse_held = purse_by_group;
            spec.initial_pending_sell = pending_sell_by_group;
        }
        // D0：世界从会话当前 tick 起步（锁步不变量的构造期对齐——
        // 全新会话即 0；恢复/接管场景相位按绝对 tick 推导）。
        spec.initial_committed_tick = session.tick();
        spec.initial_day_start_tick = Some(session.day_start_tick());
        spec.civil_start_date = session.civil_date();
        // Sol 终审四审 A2（restore 重复日结）：恢复形态的上一拍若为
        // 日结拍（tick%tpd==0——session 日终迁移已完成）即视为该交易
        // 日已日结，防首拍 run_ticks 自动日结重复归档日 K。
        spec.initial_last_day_end_tick =
            if session.tick() > 0 && session.tick() == session.day_start_tick() {
                Some(session.tick())
            } else {
                None
            };
        spec.accounts_per_group = per_group;
        spec.initial_cash = 0;
        spec.initial_cash_override = Some(cash);
        spec.initial_shares = shares;
        // D3a-2c 件1：成本基构造投影（开仓派生 cost_price 消费——组侧
        // 权威自此起步，D1 登记"成本基保留会话侧"差异就此闭合）。
        spec.initial_invested = invested;
        spec.initial_recovered = recovered;
        // D3a-3：曾持有位投影（session positions 零量条目面——清仓后
        // 观察面 held 集成员）。
        spec.initial_ever_held = ever_held;
        // D5 restore 链最后一层：T+1 当日冻结投影。
        spec.initial_frozen_today = frozen;
        // D5 adopt 直入（Sol 二审修复集 5 的到簿序收口）：旧簿在途单
        // 构造期直入 desk 初始簿——先于本 tick 新单（此前经 ExternalPlan
        // 消息链晚于外部新单到达，maker/taker 身分颠倒——live_plan_
        // partial_fill 红证）。owner 不在名册=投影缺口，显式失败。
        // （种子已在预留段先行计算——组端现金/持仓扣减与之同源。）
        spec.initial_desk_orders = desk_order_seeds;
        // D5 restore 等价：tick 价格历史投影（save fault2010 长度面）+
        // 日内行情聚合种子（最后一层——活动 K/日内高低调/分钟收盘/昨收，
        // 续拍在 save 聚合之上演进）。
        {
            let market_seeds = session.runtime_market_seeds();
            for (idx, (stock_spec, history)) in spec
                .stocks
                .iter_mut()
                .zip(session.runtime_price_histories())
                .enumerate()
            {
                stock_spec.initial_recent_prices = history;
                stock_spec.initial_market = market_seeds.get(&crate::StockId(idx as u32)).cloned();
                // D5 attention：收盘竞价公开截点投影（restore 链——market
                // 域承载；desk 权威自此起步）。
                stock_spec.initial_public_cutoff =
                    session.runtime_public_cutoff_for(&crate::StockId(idx as u32));
            }
        }
        let plan_policy = *session.runtime_plans_snapshot().policy();
        let plan_owners = super::plan_ownership::OwnerGroups::new(&ids, n_groups, per_group)
            .map_err(|error| format!("计划构造移交失败：{error:?}"))?;
        spec.initial_repurchase_projections = session
            .repurchase_restore_projections()
            .map_err(|error| error.to_string())?;
        spec.initial_plan_books = plan_owners
            .split(session.runtime_plans_snapshot().clone())
            .map_err(|error| format!("计划构造移交失败：{error:?}"))?;
        spec.admin_treasury_bindings =
            admin_treasury_bindings_from_session(session, &ids, per_group)?;
        // P2-2a：稀疏上行读面的全量缓存基线（构造期投影==组端初值）。
        let belief_cache = spec
            .belief_seeds
            .iter()
            .map(|value| {
                value
                    .clone()
                    .map(crate::session::SharedRuntimePersonal::from)
            })
            .collect();
        let sync_inputs =
            crate::runtime::driver_sync::SyncAccumulator::new((0..n_groups).map(|group| {
                (
                    group as super::GroupIdx,
                    ids.len().saturating_sub(group * per_group).min(per_group) as super::LocalIdx,
                )
            }))
            .map_err(|error| error.to_string())?;
        let initial_static_seed = static_projection::InitialStaticSeed {
            revision: session.external_revision(),
            market_views: (0..n_stocks)
                .map(|index| session.runtime_static_market_seed(crate::StockId(index as u32)))
                .collect::<Result<_, _>>()?,
        };
        let mut world = World::spawn_with_calendar_source(
            spec,
            std::sync::Arc::clone(session.market_calendar_source()),
            session.market_calendar_bindings().map_err(|error| error.to_string())?,
        ).map_err(|error| RuntimeDriverConstructionError {
            cleanup_failed: matches!(&error, super::RuntimeError::ConstructionFailure { cleanup_errors, .. } if !cleanup_errors.is_empty()),
            description: format!("驱动器世界构造失败：{error}"),
        })?;
        let presence = (0..n_groups)
            .map(|group| {
                (
                    group as super::GroupIdx,
                    ids.iter()
                        .skip(group * per_group)
                        .take(per_group)
                        .map(|id| (*id, personal_presence[id]))
                        .collect(),
                )
            })
            .collect();
        world.install_personal_presence(authority_epoch, presence);
        let driver = Self {
            initial_static_seed: Some(initial_static_seed),
            world,
            sync_inputs,
            sync_source_seq: 0,
            sync_last_source: None,
            id_map_shared: std::sync::Arc::new(ids.clone()),
            id_map: ids.clone(),
            desk_next_serials: Vec::new(),
            next_seq: 0,
            information_due_after_prepare: false,
            #[cfg(test)]
            personal_installs: 0,
            // 首拍全量（初始镜像同步——构造后首 step 建立 session 侧
            // 组权威镜像基线；此后按事实 dirty 增量）。
            force_full_accounts: true,
            #[cfg(test)]
            account_writes: 0,
            #[cfg(test)]
            candle_knob_tamper_active: false,
            #[cfg(test)]
            candle_knob_drop_turnover: false,
            #[cfg(test)]
            info_delivery_failure_for_test: false,
            belief_cache,
            drained_events: Vec::new(),
            pending_receipts: Vec::new(),
            pending_retail: Vec::new(),
            pending_retail_rejections: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            pending_causal: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            pending_decision_traces: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            terminal_causal: None,
            #[cfg(all(test, feature = "simulation-diagnostics"))]
            unresolved_causal_source_for_test: false,
            pending_rejections: Vec::new(),
            accounts_per_group: per_group.max(1),
            plan_owners,
            plan_policy,
            pending_hold_inits: Vec::new(),
            last_library_version: Self::information_baseline_for(session),
            resting_echo_prev: None,
            // Sol 终审四审 A2 修正：initial 记**净预置史**（构造时长度−
            // 构造时 session.day）——restore 场景构造期长度已含已归档日
            // （361=360 预置+1 已归档），直接当 initial 会使归档上限
            // 双计（limit=361+day → push 超前一条，档校验 fault2064）。
            _initial_candle_history_len: session
                .runtime_candle_histories()
                .into_iter()
                .map(|(code, len)| {
                    let net = len.saturating_sub(session.day() as usize);
                    (code, net)
                })
                .collect(),
            #[cfg(test)]
            force_full_envelope_rebuild: false,
            authority_lease: std::sync::Arc::new(RuntimeAuthorityLease {
                session_identity: session.runtime_authority_identity(),
                epoch: authority_epoch,
            }),
            #[cfg(test)]
            plan_ownership_scans: std::cell::Cell::new(0),
        };
        Ok(driver)
    }

    /// 提交一个真实市场 tick；三档共用 candidate、事实、来源校验与唯一安装。
    /// 成功返回前推进 Session tick/seq；市场日结仍由既有显式日结 API 触发。
    pub fn step(&mut self, session: &mut GameSession) -> Result<Vec<Event>, String> {
        session
            .step_with_external_runtime_driver(self)
            .map_err(|fatal| fatal.to_string())
    }

    #[cfg(test)]
    pub(crate) fn prepare_step_for_test(
        &mut self,
        session: &GameSession,
    ) -> Result<PreparedDriverStep, String> {
        self.prepare_step_with_capture(session, false)
    }

    fn prepare_step_with_capture(
        &mut self,
        session: &GameSession,
        capture_sync: bool,
    ) -> Result<PreparedDriverStep, String> {
        // 兼容 step 的局部投影仍沿原安装语义；统一 candidate 才接管三表。
        // checked 在首个 Start 之前完成；耗尽不能先推进 World 再报错。
        let next_sync_seq = if capture_sync {
            Some(self.next_sync_source_sequence()?)
        } else {
            None
        };
        let calendar = match self.world.staged_calendar_tick() {
            Some(calendar) => calendar,
            None => {
                // direct driver 可累计未安装输入；Calendar 使用同 owner World 的真实进度。
                let calendar = self
                    .world
                    .prepare_raw_calendar_tick()
                    .map_err(|error| error.to_string())?;
                self.world
                    .take_or_stage_calendar_tick(calendar)
                    .map_err(|error| error.to_string())?
            }
        };
        self.world.repurchase_eligibility = session
            .repurchase_live_eligibility(calendar.observation_instant_before())
            .map_err(|error| error.to_string())?;
        // P0 画像：本函数各段用块作用域 + guard 计时（未启用=零成本）。
        use super::step_profile::{self, StepSegment};
        // D4 相位：密封分配快照段（tick 起点，组/部广播前）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::SealAllocationSnapshot,
        );
        // 【P0 画像】world_run 段：裸引擎本体（对照基线——D 系列之外）。
        let last_prices: Vec<i64> = {
            let _seg = step_profile::scope(StepSegment::WorldRun);
            // D1：新增持仓补经历条目（fault2038 存档校验依赖）——在快照
            // 回写前取现价。
            let prices: Vec<i64> = self
                .world_public_views()
                .iter()
                .map(|v| v.last_price.max(1))
                .collect();
            self.world
                .run_ticks(1)
                .map_err(|e| format!("runtime tick 失败：{e:?}"))?;
            prices
        };
        // D3 台账收口（入场参考价近似→闭合）：新持仓经历入场参考用本
        // tick 买入腿成交 VWAP（旧管线以真实成交成本为基准；此前近似
        // 现价）。后续加仓的 experience 迁移仍近似（登记——D5 经历域）。
        // 【P0 画像】vwap_calc 段。
        let buy_vwap: std::collections::BTreeMap<
            (super::GroupIdx, super::LocalIdx, super::StockIdx),
            i64,
        > = {
            let _seg = step_profile::scope(StepSegment::VwapCalc);
            let trades = self
                .world
                .report_log
                .last()
                .map(|record| record.desk_trades.as_slice())
                .unwrap_or_default();
            let mut sums: std::collections::BTreeMap<_, (i128, u64)> = Default::default();
            for fact in trades {
                // 归一化身份：maker≡卖方、taker≡买方（Sol 七审修复 2：
                // 此前按原始 taker_side 判买腿——主动卖时把卖方当买方，
                // 真买方缺 VWAP 退用上一价，经历入场价错）。
                let legs = [(fact.taker, true), (fact.maker, false)];
                for ((g, local), is_buy) in legs {
                    if is_buy {
                        let slot = sums.entry((g, local, fact.stock)).or_default();
                        slot.0 += i128::from(fact.price) * i128::from(fact.qty);
                        slot.1 += fact.qty;
                    }
                }
            }
            sums.into_iter()
                .filter(|&(_, (_, qty))| qty > 0)
                .map(|(k, (value, qty))| {
                    (
                        k,
                        i64::try_from(value / i128::from(qty)).unwrap_or(1).max(1),
                    )
                })
                .collect()
        };
        // D4 相位：结算影子段（账户/持仓回写）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::SettlementShadow,
        );
        // 账户回写（直改入口——X1 标记外部直改）。组快照不含在途票——
        // 在途持仓口径（旧管线=在手+在途卖余量）由组侧读面承担
        //（RootReadContext 投影含在途；回写 qty=组 shares——qty 口径差
        // 登记项的回写侧：session 域 qty>0 假设依赖非零面，在途卖单
        // 期间 qty=0 条目由 ever_held 保留观察面，权益/目标量读面已含
        // 在途（Sol 整改 3 组侧收口——回写侧不再加回，避免 session 旧
        // 管线代码读到双计）。
        // Q2 批 3（视图内生战役）：账户稀疏分片随 SealAck 上行（Seal
        /// 落账后 undo 集口径——决策扣除/全部轮成交/退款终结全含；
        /// acct 竞态根因由 Seal 的 S4 不变量消除）。驱动器读发布版本，
        /// EchoAccountsSparse 独立往返退役；覆盖校验承接原"缺项=
        /// RuntimeError"语义（请求集改述为本拍事实集）。全量读面
        ///（force_full/日结/调试）仍走 EchoAccounts。
        #[cfg(feature = "simulation-diagnostics")]
        {
            let record = self
                .world
                .report_log
                .last_mut()
                .ok_or_else(|| "runtime 成功收束但缺少 causal TickRecord".to_owned())?;
            self.pending_causal = std::mem::take(&mut record.desk_causal);
            self.pending_decision_traces = std::mem::take(&mut record.decision_traces);
        }
        let record = self
            .world
            .report_log
            .last_mut()
            .ok_or_else(|| "runtime 成功收束但缺少 Retail TickRecord".to_owned())?;
        self.pending_retail = std::mem::take(&mut record.retail);
        self.pending_retail_rejections.clear();
        let _ = self.id_map.len();
        // 【P0 画像】acct_echo_collect 段（残余=发布版本分片重组）。
        // 同拍稀疏账户与个人态共用同一 PublishedTick，避免重复加载。
        let published = self.load_committed_published_tick()?;
        let snapshots = {
            let _seg = step_profile::scope(StepSegment::AcctEchoCollect);
            let skip_all =
                !self.force_full_accounts && !self.world.pending_mirror_domains().accounts_full;
            if skip_all {
                let n_groups = self.world.n_groups();
                // 归因优化：分片句柄直接借用（Arc deref）——免每拍全量
                // clone 重组（净机实测该 clone 占 A 税 ~140μs/tick）。
                let empty_shard = std::sync::Arc::new(Vec::new());
                let mut shards: GroupAccountShards = vec![empty_shard; n_groups];
                for shard in &published.groups {
                    let Some(slot) = shards.get_mut(shard.group as usize) else {
                        return Err(format!(
                            "账户分片组号越界：g={}（组数 {n_groups}）",
                            shard.group
                        ));
                    };
                    *slot = std::sync::Arc::clone(&shard.accounts);
                }
                ensure_fact_owners_covered_arc(
                    self.world.report_log.last(),
                    &shards,
                    self.accounts_per_group,
                )?;
                shards
            } else {
                // 日结/首拍全量（EchoAccounts 全量读面不变）——转 (组,
                // 下标) Arc 形态与稀疏路径共用回写循环。
                let dense = self
                    .world
                    .snapshot_accounts()
                    .map_err(|e| format!("账户快照失败：{e:?}"))?;
                let empty_shard = std::sync::Arc::new(Vec::new());
                let mut shards = vec![empty_shard; self.world.n_groups()];
                for (g, accounts) in dense {
                    let slot = shards
                        .get_mut(g as usize)
                        .ok_or_else(|| format!("全量账户快照组号越界：g={g}"))?;
                    *slot = std::sync::Arc::new(
                        accounts
                            .into_iter()
                            .enumerate()
                            .map(|(local, acct)| {
                                (local as super::LocalIdx, std::sync::Arc::new(acct))
                            })
                            .collect(),
                    );
                }
                shards
            }
        };
        // 事件：Trade（双腿）+ 生命周期（受理/撤单/到期）+ 回执拒收。
        let rec = self.world.report_log.last();
        // Q2 批 4（D3 退役）：同拍成交公开投影删除——Seal 落账（批 2）
        // 使组账户在发布点已含本拍全部成交，驱动器回写（发布分片）
        // 即期末权威值，无"组 staging 未落账尾巴"可叠加。原投影的
        // 双写补偿语义（Sol 五审修复 1）由 Seal 承接；Continue 早轮
        // 的恰一次落账不变（prereq1 合同承载）。
        // 【P0 画像】event_assembly 段（事件投影——R4 必留面的成本基线）。
        let (trade_owners, events) = {
            let _seg = step_profile::scope(StepSegment::EventAssembly);
            let trades = rec
                .map(|record| record.desk_trades.as_slice())
                .unwrap_or_default();
            let lifecycle = rec
                .map(|record| record.desk_lifecycle.as_slice())
                .unwrap_or_default();
            let receipts = rec
                .map(|record| {
                    let mut merged = record.desk_receipts.clone();
                    merged.extend(record.group_rejections.iter().copied());
                    merged
                })
                .unwrap_or_default();
            // Sol 复审修复 2：组端业务拒绝（资金/可卖/零股/竞价×市价）与
            // desk 回执同入事件流（IntentRejected 映射）。
            let auction = rec
                .map(|record| record.desk_auction.as_slice())
                .unwrap_or_default();
            // D4 相位：回执聚合段（事件/回执投影）。
            crate::verification_evidence::enter_phase(
                crate::session::pipeline::TickPhase::ReceiptAggregation,
            );
            let mut events = project_trade_events_for_roster(
                trades,
                &self.id_map,
                self.accounts_per_group,
                &mut self.next_seq,
            )?;
            // B2 件 5：个人确认派生（同 seq 域——receipt_id=trade_seq×2+
            // leg；owner→AccountId 缺失=名册投影缺口，显式失败）。空批
            // 不触碰游标（take_seq 契约），此处 len 基准自洽。
            {
                let trade_count = trades.len() as u64;
                let first_trade_seq = self.next_seq + 1 - trade_count;
                let civil_date = session.civil_date();
                let mut pending: Vec<crate::session::personal_trade_history::PendingTradeReceipt> =
                    Vec::with_capacity(trades.len() * 2);
                for (offset, fact) in trades.iter().enumerate() {
                    let trade_seq = first_trade_seq + offset as u64;
                    let legs = crate::session::personal_trade_history::PersonalTradeConfirmation::from_legs(
                        trade_seq, civil_date, fact,
                    );
                    for (leg_index, confirmation) in legs.into_iter().enumerate() {
                        let owner = if leg_index == 0 {
                            fact.maker
                        } else {
                            fact.taker
                        };
                        let account = self.account_by_owner(owner).ok_or_else(|| {
                            format!(
                                "个人确认归户缺口：owner=({},{}) 不在名册（股 {}）",
                                owner.0, owner.1, fact.stock
                            )
                        })?;
                        pending.push(
                            crate::session::personal_trade_history::PendingTradeReceipt {
                                account,
                                confirmation,
                            },
                        );
                    }
                }
                self.pending_receipts = pending;
            }
            for receipt in &receipts {
                let account = self
                    .account_by_owner(receipt.owner)
                    .filter(|_| {
                        usize::try_from(receipt.owner.1)
                            .is_ok_and(|local| local < self.accounts_per_group)
                    })
                    .ok_or_else(|| {
                        format!("Retail 拒单 Owner 不在真实名册：{:?}", receipt.owner)
                    })?;
                self.pending_retail_rejections.push((
                    account,
                    crate::StockId(u32::from(receipt.order.0)),
                    super::event_bridge::rejection_reason(receipt.kind),
                ));
            }
            let input = collect_lifecycle(lifecycle, &receipts);
            events.extend(project_lifecycle_events(&input, &mut self.next_seq));
            events.extend(project_auction_events(auction, &mut self.next_seq));
            // D5 组端校验拒收（路由层 qty=0 等）——本拍事件流投影。
            // step_frame 接轨件 2：先加后取（对齐旧管线 collect 语义）。
            for (code, owner) in std::mem::take(&mut self.pending_rejections) {
                self.pending_retail_rejections.push((
                    owner,
                    code,
                    crate::RejectionReason::InvalidQuantity,
                ));
                self.next_seq = self.next_seq.checked_add(1).expect("事件 seq 溢出");
                events.push(Event::IntentRejected {
                    seq: self.next_seq,
                    account: owner,
                    code,
                    reason: crate::RejectionReason::InvalidQuantity,
                });
            }
            let trade_owners = trades
                .iter()
                .map(|trade| (trade.maker, trade.taker))
                .collect::<Vec<_>>();
            (trade_owners, events)
        };
        // D4 相位：派生审计段（回写后对账面——本批为标记位，D3 候选
        // 校验接入后承载实质校验计时）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::DerivationAudit,
        );
        let mut personals = Vec::new();
        if self.world.pending_mirror_domains().personal_full {
            let full = self
                .world
                .collect_personal_full()
                .map_err(|error| error.to_string())?;
            for (group, rows) in full.groups {
                for (local, id, value) in rows {
                    if let Some(value) = value {
                        personals.push((self.global_index((group, local)), id, value.into()));
                    }
                }
            }
        } else {
            for shard in &published.groups {
                for (local, snapshot) in shard.belief.iter() {
                    let owner = (shard.group, *local);
                    let id = self
                        .account_by_owner(owner)
                        .ok_or_else(|| format!("个人态 owner 不在真实名册：{owner:?}"))?;
                    if snapshot.information.owner() != id || snapshot.belief.npc() != id {
                        return Err(format!("个人态属主不匹配：owner={owner:?} account={id:?}"));
                    }
                    personals.push((self.global_index(owner), id, snapshot.clone().into()));
                }
            }
        }
        // EveryTick 完整读取全部组；先验证唯一归属，再一次安装镜像。
        let plans = {
            let _seg = step_profile::scope(StepSegment::PlansEcho);
            let shards = self
                .world
                .collect_plans()
                .map_err(|error| format!("计划簿交付投影失败：{error:?}"))?;
            let plans = self
                .plan_owners
                .merge(shards, self.plan_policy)
                .map_err(|error| format!("计划簿完整汇合失败：{error:?}"))?;
            plans
        };
        let mut touched = Vec::new();
        for (maker, taker) in trade_owners {
            for owner in [maker, taker] {
                let account = self
                    .account_by_owner(owner)
                    .ok_or_else(|| format!("成交个人裁剪 owner 不在真实名册：{owner:?}"))?;
                touched.push((self.global_index(owner), account));
            }
        }
        touched.sort();
        touched.dedup();
        let mut input = PreparedDriverStep {
            calendar: PreparedDriverCalendar::MarketTick(calendar),
            sync_source: None,
            accounts: snapshots,
            buy_vwap,
            last_prices,
            personals,
            plans,
            touched,
            published: Some(published),
            events,
            day_end: None,
            emit_price_tick: true,
            static_read: None,
        };
        if let Some(source_seq) = next_sync_seq {
            self.capture_sync_inputs(&mut input, source_seq)?;
        }
        Ok(input)
    }

    /// 事件 seq 游标（诊断）。
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// 分配一条事件 seq（先加后取——与事件流同一游标；调用方负责
    /// 随后 `set_runtime_seq(driver.next_seq())` 同步会话权威）。
    /// step_frame 接轨件 4：DayBoundary 等安装段事件此前直改
    /// `state.seq` 而不推进驱动器游标——下一拍驱动器重复分配同一
    /// seq（tick_frame_commit 的日结后首拍 coverage 显红）。
    pub fn take_event_seq(&mut self) -> u64 {
        self.next_seq = self
            .next_seq
            .checked_add(1)
            .expect("事件 seq 溢出（u64 单调计数）");
        self.next_seq
    }

    /// step_frame 接轨件 3：连续相位行情事件生成（旧管线
    /// finish_market_data 的 runtime 等价）——每连续拍每股一条
    /// `Event::PriceTick`（客户端 timeseries 依赖；竞价相位由
    /// desk_auction facts 承载 AuctionTick/AuctionCompleted，PreOpen/
    /// 日结拍不产——与旧管线同判）。seq 经驱动器游标分配（先加后取
    /// ——与事件流同一空间），随后同步会话权威。
    pub fn emit_price_tick_events(
        &mut self,
        session: &mut GameSession,
        events: &mut Vec<Event>,
    ) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        // 相位基准=本拍**开始时**相位（tick−1 的 day_tick——与旧管线
        // finish_market_data 的 boundary 政策同拍口径；用步后 tick 判
        // 会使转连续过渡拍早一拍产 PriceTick，parity 对照显红）。
        let setup = session.export_setup_for_runtime();
        let tpd = setup.ticks_per_day.max(1);
        let day_tick_before = session.tick().saturating_sub(1) % tpd;
        let entry = setup.auction_ticks - setup.auction_ticks / 3;
        let closing_start = tpd.saturating_sub(setup.closing_auction_ticks);
        let phase_before = if day_tick_before < entry {
            crate::TradingPhase::CallAuction
        } else if day_tick_before < setup.auction_ticks {
            crate::TradingPhase::PreOpen
        } else if day_tick_before >= closing_start && setup.closing_auction_ticks > 0 {
            crate::TradingPhase::ClosingAuction
        } else {
            crate::TradingPhase::Continuous
        };
        if phase_before != crate::TradingPhase::Continuous {
            return Ok(());
        }
        let tick_after = session.tick();
        let candle_time = session.candle_date_time_for_runtime();
        // 逐字段借用（不 clone 整个 StockPublic——recent/minute 等大面无关）。
        let views: Vec<super::type_aliases::MarketDepthLevels> = self
            .world_public_views()
            .iter()
            .map(|v| (v.last_price, v.depth_bids.clone(), v.depth_asks.clone()))
            .collect();
        for (idx, (last_price, bids, asks)) in views.into_iter().enumerate() {
            let code = crate::StockId(
                u32::try_from(idx)
                    .map_err(|_| format!("PriceTick 生成：股下标 {idx} 超 u32（世界规模越界）"))?,
            );
            let last = crate::money::Money::from_cents(last_price.max(1));
            // 活动 K：session 侧（install_candles 已装，含 stats）优先；
            // 空拍缺席合成零成交占位（o=h=l=c=last——对齐旧管线
            // checked_mark_candle(None, time, last, 0) 的占位语义）。
            let daily_candle =
                session
                    .runtime_active_candle(&code)
                    .unwrap_or(crate::session::DailyCandle {
                        time: candle_time,
                        open: last,
                        high: last,
                        low: last,
                        close: last,
                        volume: 0,
                        trade_stats: Some(Default::default()),
                    });
            let seq = self.take_event_seq();
            events.push(Event::PriceTick {
                seq,
                tick: tick_after,
                code,
                last_price: last,
                daily_candle,
                bids: bids
                    .into_iter()
                    .map(|(p, q)| (crate::money::Money::from_cents(p), q))
                    .collect(),
                asks: asks
                    .into_iter()
                    .map(|(p, q)| (crate::money::Money::from_cents(p), q))
                    .collect(),
            });
        }
        // 会话权威与驱动器游标保持合一（PriceTick 分配推进了游标）。
        session.set_runtime_seq(self.next_seq);
        Ok(())
    }

    /// runtime 全局日历读取（诊断/对账面）。
    pub fn world_global_day(&self) -> u32 {
        self.world.global_day()
    }

    /// world 已转正 tick（D0 锁步不变量的驱动器侧读数）。
    pub fn world_committed_tick(&self) -> u64 {
        self.world.global.committed_tick
    }

    /// Q1 发布槽句柄（驱动器侧转发——session/server/测试读者经此取
    /// 一致读点；install_tick 单点发布，load 一次 clone）。
    pub fn publication(&self) -> std::sync::Arc<super::publication::ViewPublication> {
        self.world.publication()
    }

    /// 日结成功时，成交和日内事实已交给各自的业务读面。保留最后一拍供静态同步
    /// 判断 World 已有市场提交，复用当天的 Vec 容量，不让报告随整局 tick 数增长。
    pub(crate) fn release_settled_tick_reports(&mut self) {
        let reports = &mut self.world.report_log;
        if reports.len() > 1 {
            reports.drain(..reports.len() - 1);
        }
    }

    /// 只读上次日结的最后一个提交点和本日 tick 记录。
    pub fn world_report_log(&self) -> &[super::world::TickRecord] {
        &self.world.report_log
    }
}

impl RuntimeDriver {
    /// 手动市场日结后推进 civil；调用方仍负责原 API 约定的市场 day 计数。
    pub fn day_end(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.install_manual_day_end(session, false)
    }

    /// tick 分片与日结完整 candidate 共用同一账户投影，保持现金、T+1、成本口径一致。
    #[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
    fn install_account_projection<'a>(
        &mut self,
        session: &mut GameSession,
        accounts: impl Iterator<Item = (usize, super::LocalIdx, &'a super::group::GroupAccount)>,
        buy_vwap: &std::collections::BTreeMap<
            (super::GroupIdx, super::LocalIdx, super::StockIdx),
            i64,
        >,
        last_prices: &[i64],
    ) {
        for (g, local, acct) in accounts {
            let global = g * self.accounts_per_group + local as usize;
            let Some(id) = self.id_map.get(global).copied() else {
                continue;
            };
            // P2-2b：首写前值入 undo（安装失败回滚源——替代 baseline
            // 全名册账户快照）。
            session.runtime_record_account_undo(id);
            #[cfg(test)]
            {
                self.account_writes += 1;
            }
            // D3a-2c 件1：持仓回写全面以组权威同步——数量、T+1 冻结、
            // 成本基（invested/recovered）均取组侧值（组侧由 FillFact
            // 落账维护；清仓清零对齐 session 清仓删除条目语义）。此前
            // "成本基保留会话侧"=runtime 模式下恒 0——D1 登记差异就此
            // 闭合。先只读快照+经历补账，再单次可变写回（借用分离）。
            let mut merged = session
                .account(id)
                .map(|a| a.positions().clone())
                .unwrap_or_default();
            let mut pending_hold_inits: Vec<(crate::AccountId, crate::StockId, u64, i64)> =
                Vec::new();
            for (idx, &qty_raw) in acct.shares.iter().enumerate() {
                // Sol 整改 3：qty 含在途卖余量（旧管线口径=在手+在途
                // ——qty 口径差收口；session 域 cost_price/权益观察
                // 因此与组读面同源）。
                let qty =
                    qty_raw.saturating_add(acct.pending_sell_qty.get(idx).copied().unwrap_or(0));
                let code = crate::StockId(idx as u32);
                // 清仓条目删除（Sol 四审修复 4，单列的清仓持仓回写差）：
                // qty 已含在途卖余量（pending_sell_qty 镜像），0=真清仓
                // 且无在途——对齐旧管线 apply_sell 清仓删条目语义。
                // 此前"清零保留"（qty 口径差时代在途期间条目清零）——
                // 余量入 qty 后保留语义只剩清仓残留条目（旧管线会删除，
                // completed_sell 场景断言红）。组侧"曾持有"观察面由
                // ever_held 位承载（held 集等价不依赖 session 条目）。
                if qty == 0 {
                    merged.remove(&code);
                    continue;
                }
                let is_new_hold = qty > 0 && !merged.contains_key(&code);
                if is_new_hold {
                    // Sol 终审修复 1c：VWAP 查找用真实组号（此前写死
                    // group=0——多组下组 0 的 VWAP 误配给其他组账户）。
                    let entry = buy_vwap
                        .get(&(g as super::GroupIdx, local, idx as super::StockIdx))
                        .copied()
                        .or_else(|| last_prices.get(idx).copied())
                        .unwrap_or(1);
                    // D5 #4：首买经历 init 延后到个人态回写之后（组权威
                    // 经验行整态覆盖会冲掉先行写入——同拍投影段同式）。
                    pending_hold_inits.push((id, code, qty, entry));
                }
                merged.insert(
                    code,
                    crate::account::Position::from_restored_parts(
                        qty,
                        acct.frozen_today.get(idx).copied().unwrap_or(0),
                        acct.invested_cents.get(idx).copied().unwrap_or(0),
                        acct.recovered_cents.get(idx).copied().unwrap_or(0),
                    ),
                );
            }
            if let Some(engine_acct) = session.fixture_account_mut(&id) {
                // Sol 五审：公开现金=组现金+在途买占用（挂出不减、成交
                // 实付减、终结不变——旧管线 reservation 观同口径；组
                // 内部 purse 所有权口径不因此改变）。
                engine_acct
                    .fixture_set_cash(Money::from_cents(acct.cash + acct.buy_purse_held_cents));
                engine_acct.fixture_set_positions(merged);
            }
            // Sol 终审修复 1b：本账户的首买经历 init 收集并入成员槽
            //（Q2 Seal 后组回写（发布分片）已含本拍全部成交——
            // 回写段是 init 的唯一时机，丢弃形成"有持仓、无经历"，
            // 破坏 fault2038 保存校验）。
            self.pending_hold_inits.extend(pending_hold_inits);
        }
    }

    /// 日结成功回执已包含 Drain 结算及 T+1 解冻；在 civil 读取账户前立即交付。
    #[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
    fn install_day_end_accounts(&mut self, session: &mut GameSession) -> Result<(), String> {
        let candidate = self
            .world
            .last_day_end_candidate
            .as_ref()
            .ok_or_else(|| "日结成功但缺少账户 candidate".to_owned())?;
        let groups = candidate.groups.clone();
        let closing_moment = crate::experience::ExperienceMoment {
            civil_date: session.civil_date(),
            trading_day: u64::from(candidate.day),
            market_minute: (u64::from(candidate.day) + 1)
                * u64::from(crate::observation::GAME_INTRADAY_MINUTES_PER_DAY),
        };
        let mut sums: std::collections::BTreeMap<_, (i128, u64)> = Default::default();
        for fact in &self.world.drained_day_trades {
            let entry = sums
                .entry((fact.taker.0, fact.taker.1, fact.stock))
                .or_default();
            entry.0 += i128::from(fact.price) * i128::from(fact.qty);
            entry.1 += fact.qty;
        }
        let buy_vwap = sums
            .into_iter()
            .filter(|&(_, (_, qty))| qty > 0)
            .map(|(key, (value, qty))| {
                (
                    key,
                    i64::try_from(value / i128::from(qty)).expect("成交均价在 i64"),
                )
            })
            .collect();
        let prices: Vec<_> = self
            .world_public_views()
            .iter()
            .map(|v| v.last_price)
            .collect();
        self.install_account_projection(
            session,
            groups.iter().flat_map(|(g, accounts)| {
                accounts
                    .iter()
                    .enumerate()
                    .map(move |(local, acct)| (*g as usize, local as super::LocalIdx, acct))
            }),
            &buy_vwap,
            &prices,
        );
        self.install_pending_hold_inits(session, Some(closing_moment))?;
        // D0 暂保留下一拍全量对齐，待独立等价证据允许后再退役。
        self.force_full_accounts = true;
        Ok(())
    }

    #[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
    fn install_pending_hold_inits(
        &mut self,
        session: &mut GameSession,
        moment: Option<crate::experience::ExperienceMoment>,
    ) -> Result<(), String> {
        for (id, code, qty, entry) in std::mem::take(&mut self.pending_hold_inits) {
            let result = match moment {
                Some(moment) => {
                    session.runtime_hold_experience_init_at(&id, &code, qty, entry, moment)
                }
                None => session.runtime_hold_experience_init(&id, &code, qty, entry),
            };
            result.map_err(|e| format!("首买经历初始化失败：{e}"))?;
        }
        Ok(())
    }

    /// D5 envelope 投影：名册只读（组内下标→AccountId——envelope 键组装）。
    pub fn account_by_local(&self, local: u16) -> Option<crate::AccountId> {
        self.id_map.get(local as usize).copied()
    }

    /// Owner(g,l) → AccountId（多组映射；上行消费统一入口）。
    pub(crate) fn pending_retail_facts(
        &self,
    ) -> (
        Vec<super::retail_lifecycle::Fact>,
        Vec<(AccountId, crate::StockId, crate::RejectionReason)>,
    ) {
        (
            self.pending_retail.clone(),
            self.pending_retail_rejections.clone(),
        )
    }

    pub(crate) fn drained_retail_facts(&self) -> Vec<super::retail_lifecycle::Fact> {
        self.world.drained_retail.clone()
    }

    pub fn account_by_owner(&self, owner: super::Owner) -> Option<crate::AccountId> {
        self.id_map.get(self.global_index(owner)).copied()
    }

    /// 加载并校验当前已提交发布版本；返回值可沿同拍准备链传递。
    pub(crate) fn load_committed_published_tick(
        &self,
    ) -> Result<Arc<super::publication::PublishedTick>, String> {
        let published = self.world.publication().load();
        self.validate_published_tick(&published)?;
        Ok(published)
    }

    /// 复用已加载发布版本时仍校验单点发布不变量，不持 World 锁等待 worker。
    fn validate_published_tick(
        &self,
        published: &super::publication::PublishedTick,
    ) -> Result<(), String> {
        if published.tick != self.world.global.committed_tick {
            return Err(format!(
                "发布版本滞后：published={} 而 committed={}（单点发布不变量破坏）",
                published.tick, self.world.global.committed_tick
            ));
        }
        Ok(())
    }

    /// D5 envelope 投影：desk 在途单收集（session 信封账本重建输入）。
    /// 附带缓存每股 desk 真实 next_serial（Sol 四轮修复：save 投影/
    /// DeskBookMirror 游标源——空簿也保留已耗序号）。
    /// P2-3（视图内生战役）：生产每拍读面改从**发布版本**取（在途单观察
    /// 面已随 DeskReport 上行进 PublishedTick.desks——EchoResting 独立
    /// 往返退役）。游标缓存同步自发布版本（save 投影权威源）。
    /// 发布滞后=单点发布不变量破坏，显式失败（不静默装旧版）。
    pub fn collect_resting_facts(
        &mut self,
    ) -> Result<Vec<Vec<super::protocol::RestingFact>>, String> {
        let published = self.load_committed_published_tick()?;
        self.collect_resting_facts_with_published(&published)
    }

    /// 接收同拍已加载发布版本；仍执行 committed tick 校验。
    pub(crate) fn collect_resting_facts_with_published(
        &mut self,
        published: &super::publication::PublishedTick,
    ) -> Result<Vec<Vec<super::protocol::RestingFact>>, String> {
        self.validate_published_tick(published)?;
        let mut facts = vec![Vec::new(); published.desks.len()];
        let mut cursors = vec![0u64; published.desks.len()];
        for shard in &published.desks {
            let idx = shard.stock as usize;
            if let (Some(slot), Some(cursor)) = (facts.get_mut(idx), cursors.get_mut(idx)) {
                *slot = shard.resting.as_ref().clone();
                *cursor = shard.next_serial;
            }
        }
        self.desk_next_serials = cursors;
        Ok(facts)
    }

    /// P2-3：live 收集通道（日结重刷等**发布版本外**的静点读面——日结
    /// 清簿后发布版本仍是清簿前 tick 的，须向 desk 现拉）。
    pub fn collect_resting_facts_live(
        &mut self,
    ) -> Result<Vec<Vec<super::protocol::RestingFact>>, String> {
        let (facts, cursors) = self
            .world
            .collect_desk_resting()
            .map_err(|e| format!("在途单快照 live 收集失败：{e:?}"))?;
        self.desk_next_serials = cursors;
        Ok(facts)
    }

    /// B2 件 4：交易日日结冻结（ends_day 段编排——world 日结成功、
    /// session boundary 迁移（日K已归档）之后调用）。
    ///
    /// 数据源=world 日结 Drain 捎带的当日桶（`take_pending_day_bars`）；
    /// 开市股与当日日K逐位对账（量/额/笔/OHLC——对照旧
    /// `validate_bars_against_candle`），休市股强制空桶。组装后
    /// `world.freeze_retained_day`（push+原子重发）+ session 镜像 push。
    pub fn freeze_retained_trading_day(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        // B2 复核建议 3：同日二次调用幂等（step ends_day 已冻结后手动
        // day_end 再入——末条==当日即跳过，防 day-1 bars 冻入 day-2）。
        if session
            .retained_market_days()
            .last()
            .is_some_and(|day| day.0.date == session.civil_date())
        {
            return Ok(());
        }
        let pending = self.world.take_pending_day_bars();
        let snapshot = self.assemble_retained_day(session, pending, true)?;
        // 主体见下（快照发布+镜像）。
        self.world
            .freeze_retained_day(std::sync::Arc::clone(&snapshot));
        session.set_runtime_retained_day(snapshot);
        Ok(())
    }

    /// B2 件 4：休市自然日补条目（`end_civil_day` 路径——无 tick/无日结
    /// Drain，bars 恒空；开市状态按每股交易所日历如实记录——混合日历
    /// 下开市但无成交的股=NoTrades 语义）。
    pub fn freeze_retained_closed_day(
        &mut self,
        session: &mut GameSession,
        date: crate::calendar::CivilDate,
    ) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        let empty: Vec<Option<Vec<super::protocol::MinuteBarFact>>> =
            vec![Some(Vec::new()); session.stock_count_for_runtime()];
        let snapshot = session.assemble_retained_day_snapshot(empty, date)?;
        self.world
            .freeze_retained_day(std::sync::Arc::clone(&snapshot));
        session.set_runtime_retained_day(snapshot);
        Ok(())
    }

    /// 组装一日保留快照（交易日：bars=Drain 捎带+日K对账；`date` 取会话
    /// 当前自然日）。组装核心已挪 session 侧
    /// （`GameSession::assemble_retained_day_snapshot`——串行安装同源
    /// 单一事实源）；driver 只保留编排（world Drain+发布+镜像 push）。
    fn assemble_retained_day(
        &mut self,
        session: &mut GameSession,
        bars: Vec<Option<Vec<super::protocol::MinuteBarFact>>>,
        _trading_day: bool,
    ) -> Result<std::sync::Arc<super::publication::RetainedDaySnapshot>, String> {
        let date = session.civil_date();
        session.assemble_retained_day_snapshot(bars, date)
    }

    /// 每股 desk 序号游标（最近一次在途快照收集时的权威值）。
    pub fn desk_next_serials(&self) -> &[u64] {
        &self.desk_next_serials
    }

    /// 日界批：取走 Drain 捎带的当日终 K（含收盘段），组装成 install 面
    /// 形态（`time`=当日 `candle_date_time`——调用时点 civil 尚在当日）。
    /// 供 ends_day 段补真：candle_book 历史末条升级 + `DayBoundary` 事件
    /// `closed_daily_candles`（调用方消费返回值）。None 股（本次 Drain
    /// 未执行收盘清算——closing=0 几何/未跨日手动日结）跳过不补真。
    pub fn take_drained_day_candles(
        &mut self,
        session: &GameSession,
    ) -> Result<Vec<(crate::StockId, crate::session::DailyCandle)>, String> {
        let finals = self.world.take_pending_day_candles();
        if finals.len() != session.stock_count_for_runtime() {
            return Err(format!(
                "日结终 K 股数不齐：pending={} 而 in-session={}",
                finals.len(),
                session.stock_count_for_runtime()
            ));
        }
        let time = session.candle_date_time_for_runtime();
        let mut out = Vec::with_capacity(finals.len());
        for (idx, slot) in finals.into_iter().enumerate() {
            let Some(k) = slot else {
                continue;
            };
            out.push((
                crate::StockId(
                    u32::try_from(idx)
                        .map_err(|_| format!("日结终 K 股下标 {idx} 超 u32（世界规模越界）"))?,
                ),
                crate::session::DailyCandle {
                    time,
                    open: Money::from_cents(k.open),
                    high: Money::from_cents(k.high),
                    low: Money::from_cents(k.low),
                    close: Money::from_cents(k.close),
                    volume: k.volume,
                    trade_stats: Some(crate::session::DailyTradeStats {
                        turnover_cents: k.turnover_cents.max(0) as u64,
                        trade_count: k.trade_count,
                    }),
                },
            ));
        }
        Ok(out)
    }

    /// B2 件 5：取走本拍待安装的个人确认（安装成功点消费——恰一次）。
    #[cfg(test)]
    pub(crate) fn take_pending_receipts(
        &mut self,
    ) -> Vec<crate::session::personal_trade_history::PendingTradeReceipt> {
        std::mem::take(&mut self.pending_receipts)
    }

    /// P2-4（视图内生战役）：信封派生快照——发布版本在途单分片句柄
    ///（Arc 共享零拷贝）+id_map 共享副本。session 侧派生投影的数据源
    ///（每拍 step 尾存入 session，替代 ledger 每拍增量维护）。游标缓存
    /// 同步自发布版本（mirror/save 投影源）。
    pub fn resting_snapshot_for_session(
        &mut self,
    ) -> Result<super::type_aliases::RestingSessionSnapshot, String> {
        let published = self.load_committed_published_tick()?;
        self.resting_snapshot_for_session_with_published(&published)
    }

    /// 接收同拍已加载发布版本；仍执行 committed tick 校验。
    pub(crate) fn resting_snapshot_for_session_with_published(
        &mut self,
        published: &super::publication::PublishedTick,
    ) -> Result<super::type_aliases::RestingSessionSnapshot, String> {
        self.validate_published_tick(published)?;
        let n = published.desks.len();
        let empty_facts = std::sync::Arc::new(Vec::new());
        let mut facts = vec![empty_facts; n];
        let mut cursors = vec![0u64; n];
        for shard in &published.desks {
            let idx = shard.stock as usize;
            if let (Some(slot), Some(cursor)) = (facts.get_mut(idx), cursors.get_mut(idx)) {
                *slot = std::sync::Arc::clone(&shard.resting);
                *cursor = shard.next_serial;
            }
        }
        self.desk_next_serials = cursors;
        Ok((facts, std::sync::Arc::clone(&self.id_map_shared)))
    }

    /// 每组账户数（Owner→全局下标换算基——快照派生用）。
    pub fn accounts_per_group(&self) -> usize {
        self.accounts_per_group
    }

    /// P1-1（日终重刷配套）：id_map 共享句柄（快照构造输入——日终 live
    /// 重刷与发布版本快照共用同一身份映射源）。
    pub fn resting_id_map_handle(&self) -> std::sync::Arc<Vec<AccountId>> {
        std::sync::Arc::clone(&self.id_map_shared)
    }

    /// P2-4b：对相邻两拍在途单快照差分（信封账本增量维护输入）。
    /// 键=(股下标, Owner, side, order_serial)；值变化（部分成交）按
    /// Changed 整值替换。基线缺失（构造后首拍/红证强制）返回
    /// full_rebuild 并以本拍建立基线。**等价合同**：给定基线=上一拍
    /// 快照，本差分应用后的账本内容 == 以本拍快照全量重建的内容
    ///（守卫：p2_4b_envelope_incremental_matches_full_rebuild）。
    pub fn resting_delta_since_last_echo(
        &mut self,
        current: &[Vec<super::protocol::RestingFact>],
    ) -> super::protocol::RestingDelta {
        #[cfg(test)]
        if self.force_full_envelope_rebuild {
            self.resting_echo_prev = Some(current.to_vec());
            return super::protocol::RestingDelta {
                full_rebuild: true,
                entries: Vec::new(),
            };
        }
        let Some(prev) = self.resting_echo_prev.take() else {
            self.resting_echo_prev = Some(current.to_vec());
            return super::protocol::RestingDelta {
                full_rebuild: true,
                entries: Vec::new(),
            };
        };
        let mut delta = super::protocol::RestingDelta {
            full_rebuild: false,
            entries: Vec::new(),
        };
        // 股数不一致（世界重建/构造形态变化）：快照面错配，退全量
        //（不静默截断差分）。前置判——zip 截断不产生半截差分。
        if prev.len() != current.len() {
            self.resting_echo_prev = Some(current.to_vec());
            return super::protocol::RestingDelta {
                full_rebuild: true,
                entries: Vec::new(),
            };
        }
        for (stock, (cur_book, prev_book)) in current.iter().zip(prev.iter()).enumerate() {
            // 键控差分（O(n)——首版逐项线性扫 O(n²) 在 resting ~4700 时
            // 每股每拍 2200 万次比较，1000 tick 长跑 271→135 显著回退，
            // 实测打回）。
            let mut prev_index: std::collections::HashMap<
                (super::Owner, crate::orderbook::Side, u64),
                &super::protocol::RestingFact,
            > = prev_book
                .iter()
                .map(|f| ((f.owner, f.side, f.order_serial), f))
                .collect();
            for fact in cur_book {
                match prev_index.remove(&(fact.owner, fact.side, fact.order_serial)) {
                    None => delta
                        .entries
                        .push(super::protocol::RestingDeltaEntry::Added {
                            stock: stock as super::StockIdx,
                            fact: fact.clone(),
                        }),
                    Some(prev_fact) if prev_fact != fact => {
                        delta
                            .entries
                            .push(super::protocol::RestingDeltaEntry::Changed {
                                stock: stock as super::StockIdx,
                                fact: fact.clone(),
                            })
                    }
                    Some(_) => {}
                }
            }
            for (_, fact) in prev_index {
                delta
                    .entries
                    .push(super::protocol::RestingDeltaEntry::Removed {
                        stock: stock as super::StockIdx,
                        owner: fact.owner,
                        side: fact.side,
                        order_serial: fact.order_serial,
                    });
            }
        }
        self.resting_echo_prev = Some(current.to_vec());
        #[cfg(test)]
        if let Some(counts) =
            crate::runtime::drive::RESTING_DELTA_FACE_COUNTS.with(|c| c.borrow().clone())
        {
            let mut counts = counts.lock().expect("面计数锁");
            for e in &delta.entries {
                match e {
                    super::protocol::RestingDeltaEntry::Added { .. } => counts.0 += 1,
                    super::protocol::RestingDeltaEntry::Removed { .. } => counts.1 += 1,
                    super::protocol::RestingDeltaEntry::Changed { .. } => counts.2 += 1,
                }
            }
        }
        delta
    }

    /// P2-4b 红证旋钮（cfg(test)）：强制每拍全量重建信封账本（A/B
    /// 等价守卫对照臂）。
    #[cfg(test)]
    pub fn set_force_full_envelope_rebuild_for_test(&mut self, on: bool) {
        self.force_full_envelope_rebuild = on;
    }

    /// 只转发本 World 真正提交的原始 Calendar 与历史 source，不从预览重建。
    #[cfg(any(test, feature = "simulation-diagnostics"))]
    pub(crate) fn committed_calendar_tick(
        &self,
    ) -> Result<Option<super::world::CommittedCalendarTick>, String> {
        self.world
            .committed_calendar_tick()
            .map_err(|error| error.to_string())
    }

    /// 构造或 restore 的日界标记不作已安装收盘证明；必须还有本 authority 的真实末拍。
    pub(crate) fn has_committed_market_close_for_civil(
        &self,
        tick: u64,
        date: crate::calendar::CivilDate,
    ) -> Result<bool, super::RuntimeError> {
        self.world.has_committed_market_close_for_civil(tick, date)
    }

    /// D5 日界·world 段（ends_day 拍在 step 内编排——desk roll_day/组
    /// 日翻；civil 侧不在内，生产显式 day_end 编排的 world 部分等价）。
    /// 清簿撤单事实收集进 drained 缓冲（调用方 take_drained_events 取走）。
    /// 日界批：收盘竞价成交随 Drain 应答上行——事件/个人确认在此消费
    /// （civil_date=当日；receipts 返回调用方即时入账）。
    #[cfg(all(test, feature = "simulation-diagnostics", libos_native))]
    pub(crate) fn world_day_end_for_step(
        &mut self,
        session: &mut GameSession,
    ) -> Result<Vec<crate::session::personal_trade_history::PendingTradeReceipt>, String> {
        self.ensure_session_authority(session)?;
        self.world
            .run_day_end_public()
            .map_err(|e| format!("runtime 世界日结失败（内部已 Abort 冲回）：{e:?}"))?;
        self.install_day_end_accounts(session)?;
        self.collect_drained_events(session.civil_date())
    }

    /// 清簿撤单事实转事件（seq 分配），并入待取缓冲。
    /// 返回 Drain 收盘成交派生的个人确认（调用方即时入账——日结静点
    /// save 不丢；组装时点 civil_date=当日，修复"迟到下一拍 DeskReport
    /// 取次日"漂移）。
    fn collect_drained_events(
        &mut self,
        civil_date: crate::calendar::CivilDate,
    ) -> Result<Vec<crate::session::personal_trade_history::PendingTradeReceipt>, String> {
        // Sol 收官再复核阻断 3（最终形态）：分段编号分段取——竞价事件
        //（DayBoundary 之前输出）先入独立缓冲；撤单事件编号**延迟**到
        // DayBoundary 序号分配之后（collect_drained_lifecycle_after_
        // boundary）。此前一次性编号使 DayBoundary(24) 晚于撤单(23)
        // 而输出在其前——seq 非单调。
        // 日界批：收盘成交事件段先于竞价事实编号（ Drain 缓冲按类分组、
        // 无法与 AuctionTick/Completed 逐条交错——真实序"指示价→成交
        // →完成"以类段近似，台账登记）。
        let receipts = self.project_drained_day_trades(civil_date)?;
        self.collect_drained_auction_events();
        Ok(receipts)
    }

    /// 日界批：Drain 收盘竞价成交 → Trade 事件（DayBoundary 之前编号）
    /// + 个人确认派生（与每拍事件组装同式：receipt_id=trade_seq×2+leg，
    ///   owner→AccountId 缺失显式失败）。
    fn project_drained_day_trades(
        &mut self,
        civil_date: crate::calendar::CivilDate,
    ) -> Result<Vec<crate::session::personal_trade_history::PendingTradeReceipt>, String> {
        let trades = self.world.take_drained_day_trades();
        if trades.is_empty() {
            return Ok(Vec::new());
        }
        let mut events = project_trade_events_for_roster(
            &trades,
            &self.id_map,
            self.accounts_per_group,
            &mut self.next_seq,
        )?;
        let trade_count = trades.len() as u64;
        let first_trade_seq = self.next_seq + 1 - trade_count;
        let mut pending: Vec<crate::session::personal_trade_history::PendingTradeReceipt> =
            Vec::with_capacity(trades.len() * 2);
        for (offset, fact) in trades.iter().enumerate() {
            let trade_seq = first_trade_seq + offset as u64;
            let legs = crate::session::personal_trade_history::PersonalTradeConfirmation::from_legs(
                trade_seq, civil_date, fact,
            );
            for (leg_index, confirmation) in legs.into_iter().enumerate() {
                let owner = if leg_index == 0 {
                    fact.maker
                } else {
                    fact.taker
                };
                let account = self.account_by_owner(owner).ok_or_else(|| {
                    format!(
                        "收盘成交个人确认归户缺口：owner=({},{}) 不在名册（股 {}）",
                        owner.0, owner.1, fact.stock
                    )
                })?;
                pending.push(
                    crate::session::personal_trade_history::PendingTradeReceipt {
                        account,
                        confirmation,
                    },
                );
            }
        }
        self.drained_events.append(&mut events);
        Ok(pending)
    }

    /// 日结竞价事件段（DayBoundary 之前输出）——立即编号。
    fn collect_drained_auction_events(&mut self) {
        let drained_auction = std::mem::take(&mut self.world.drained_auction);
        if !drained_auction.is_empty() {
            let mut auction_events = project_auction_events(&drained_auction, &mut self.next_seq);
            if !auction_events.is_empty() {
                self.drained_events.append(&mut auction_events);
            }
        }
    }

    /// 日结撤单事件段（DayBoundary 之后输出）——在 DayBoundary 序号
    /// 分配完成后由 failure.rs 段调用编号。
    pub fn collect_drained_lifecycle_after_boundary(&mut self) {
        let drained = std::mem::take(&mut self.world.drained_lifecycle);
        if !drained.is_empty() {
            let input = collect_lifecycle(&drained, &[]);
            self.drained_events
                .extend(project_lifecycle_events(&input, &mut self.next_seq));
        }
    }

    /// 取日终清簿事件（清空式——调用方拼进 tick 帧或日结帧）。
    pub fn take_drained_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.drained_events)
    }

    /// Sol 六审段 1.2（事件序）：分离取走日结 drained 事件中的**竞价**
    /// 事件（AuctionTick/AuctionCompleted——需先于 DayBoundary；余下
    /// 撤单事件仍由 take_drained_events 按原序取走）。
    /// 日界批：收盘竞价**成交**事件（Trade）同属 DayBoundary 前段——
    /// 一并取走（属当日成交流；余单撤单保持 DayBoundary 后）。
    pub fn take_drained_auction_events(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        self.drained_events.retain(|event| {
            let is_pre_boundary = matches!(
                event,
                Event::AuctionTick { .. } | Event::AuctionCompleted { .. } | Event::Trade { .. }
            );
            if is_pre_boundary {
                out.push(event.clone());
            }
            !is_pre_boundary
        });
        out
    }

    /// 手动日结在同一私有 candidate 推进市场 day，安装后再推进 civil。
    pub fn day_end_with_runtime_market_day(
        &mut self,
        session: &mut GameSession,
    ) -> Result<(), String> {
        self.install_manual_day_end(session, true)
    }
}

impl RuntimeDriver {
    /// 组装 TickFrame 形状的事件帧（批 8h：TickFrame 组装串联）。
    ///
    /// 把已映射的引擎事件（Trade/受理/撤单/拒收/竞价）按 seq 排序输出，
    /// 附带时序快照（MarketSnap/ContinuousPoint/DailyCandle）——这是
    /// `step_frame_and_commit` 管线调用替换件的产物面。稳定键
    /// （EventStableKey 的 local_event_index 语义）尚未复刻（登记），
    /// 因此返回 `Event` 列表而非 `EventFact`——翻转的最后一关。
    pub fn step_with_frame(
        &mut self,
        session: &mut GameSession,
    ) -> Result<super::event_bridge::FrameProjection, String> {
        let events = self.step(session)?;
        let views: Vec<super::protocol::StockPublic> = self.world_public_views().to_vec();
        Ok(super::event_bridge::FrameProjection { events, views })
    }

    /// 外部意图路由（D1 修正）：Intent → PendingOp。local 按**意图
    /// owner 在 id_map 的下标**路由（此前硬编码 local:0——经
    /// pending_player 暂存的 NPC 意图会被误当玩家单，同 owner 撞
    /// 自成交零成交）。PlaceMarket/Cancel 需 OrderRef 跟踪——登记后续。
    fn route_external_intents(
        &mut self,
        intents: &[crate::session::ReceiptBearingIntent],
        upper_limits: &[i64],
    ) -> Result<super::type_aliases::RoutedExternalIntents, String> {
        // Sol 终审修复 1c 同族：多组名册的 owner→(组, 组内 local) 换算
        //（此前全局下标直接当 local——双组下组 1 账户的单被发给组 0
        // 的越界 local，tick 失败）。产物按组号分桶，定向发送。
        let n_groups = self.world.n_groups();
        let mut ops: Vec<Vec<super::decision::PendingOp>> = vec![Vec::new(); n_groups];
        let mut cancels: Vec<Vec<(super::LocalIdx, super::StockIdx, u64)>> =
            vec![Vec::new(); n_groups];
        for r in intents {
            // D5 终程：Cancel 意图路由（OrderId 低 48 位=desk serial——
            // 组端直转 DeskIn::Cancel；撤单窗/存在性由 desk 权威判定）。
            if let crate::Intent::Cancel { code, id } = &r.intent {
                let (g, local) = self.owner_slot(r.owner)?;
                cancels[g as usize].push((
                    local,
                    code.0 as super::StockIdx,
                    super::group::desk_order_serial(id.0),
                ));
                continue;
            }
            let crate::Intent::PlaceLimit {
                code,
                side,
                price,
                qty,
            } = &r.intent
            else {
                // PlaceMarket（sol-103 上报项 2 修复）：此前此处静默
                // continue——默认翻转后玩家市价单经 step() 被静默丢弃
                // （铁律二违规）。desk 已完整支持 RoutedPrice::Market
                // （涨跌停保护、逐档即成、余量不进簿）；竞价相位由
                // desk 显式拒收（AuctionLimitOrderRequired 回执）。
                let crate::Intent::PlaceMarket { code, side, qty } = &r.intent else {
                    // 词表只剩以上三种（scope_boundary 编译期锚）——
                    // 不可达；防御式显式失败不静默。
                    return Err(format!("外部意图词表外变体（无法路由）：{:?}", r.intent));
                };
                let (g, local) = self.owner_slot(r.owner)?;
                let upper = upper_limits.get(code.0 as usize).copied().unwrap_or(0);
                // D5 组端校验：qty=0 意图路由层拒收（同限价臂）。
                if *qty == 0 {
                    self.pending_rejections.push((*code, r.owner));
                    continue;
                }
                // purse 最坏情况=日涨停（与 decision.rs intent_to_pending
                // 的 NPC 市价路径同口径，F §1.5）。
                ops[g as usize].push(super::decision::PendingOp {
                    local,
                    stock: code.0 as super::StockIdx,
                    side: *side,
                    routed: super::protocol::RoutedPrice::Market,
                    purse_reference: upper,
                    qty: *qty,
                });
                continue;
            };
            let (g, local) = self.owner_slot(r.owner)?;
            let upper = upper_limits.get(code.0 as usize).copied().unwrap_or(0);
            let (routed, purse_reference) = match price {
                crate::strategy::LimitPrice::Fixed(p) => {
                    (super::protocol::RoutedPrice::Fixed(p.cents()), p.cents())
                }
                // 符号价（sol-103 上报项 2 附带修复）：按变体正向路由——
                // 此前 `_ =>` 把 Lowest 也折叠成 Highest（玩家 Lowest 卖
                // 会解析到涨停）。purse 最坏情况（Sol 复审修复 4，
                // ADR-0022 裁定）：Highest=日涨停；**Lowest=日跌停**
                // （Lowest 买等效跌停限价单，永远不可能高于跌停成交，
                // 预留跌停即足够——F §1.5"统一涨停"属过度预留，已按
                // 裁定对齐并同步 F 文档注记）。
                crate::strategy::LimitPrice::Highest => {
                    (super::protocol::RoutedPrice::Highest, upper)
                }
                crate::strategy::LimitPrice::Lowest => {
                    let lower = self
                        .world_public_views()
                        .get(code.0 as usize)
                        .map(|v| v.daily_lower_limit)
                        .unwrap_or(upper);
                    (super::protocol::RoutedPrice::Lowest, lower)
                }
            };
            // D5 组端校验：qty=0 意图路由层拒收（desk 侧为防御性 panic
            // ——组端先验，拒收事件入本拍事件流——旧管线 InvalidQuantity
            // 回执的 runtime 等价）。
            if *qty == 0 {
                self.pending_rejections.push((*code, r.owner));
                continue;
            }
            ops[g as usize].push(super::decision::PendingOp {
                local,
                stock: code.0 as super::StockIdx,
                side: *side,
                routed,
                purse_reference,
                qty: *qty,
            });
        }
        Ok((ops, cancels))
    }

    /// owner → (组号, 组内 local)（多组名册换算——单组退化为全局
    /// 下标；owner 不在名册=显式失败不静默）。
    fn owner_slot(
        &self,
        owner: crate::AccountId,
    ) -> Result<(super::GroupIdx, super::LocalIdx), String> {
        let global = self
            .id_map
            .iter()
            .position(|id| *id == owner)
            .ok_or_else(|| format!("外部意图 owner 不在世界名册（无法路由）：{owner:?}"))?;
        let per = self.accounts_per_group.max(1);
        Ok((
            (global / per) as super::GroupIdx,
            (global % per) as super::LocalIdx,
        ))
    }

    pub(crate) fn stage_calendar_tick(
        &mut self,
        calendar: std::sync::Arc<super::MarketTickContext>,
    ) -> Result<(), String> {
        self.world
            .set_civil_date(calendar.day().day_model().current_date());
        self.world
            .stage_calendar_tick(calendar)
            .map_err(|error| error.to_string())
    }

    /// 外部意图注入世界（D2/D1）：经 ExternalPlan 通道**按组定向**发送
    ///（Sol 终审修复 1c 同族——此前广播给组 0 且全局下标当 local，
    /// 多组下组 1 账户的单路由错组；单组语义不变）。owner 不在名册=
    /// 显式失败（不静默丢单）。
    pub fn inject_player_intents(
        &mut self,
        intents: &[crate::session::ReceiptBearingIntent],
        upper_limits: &[i64],
    ) -> Result<(), String> {
        let (ops, cancels) = self.route_external_intents(intents, upper_limits)?;
        if ops.iter().all(Vec::is_empty) && cancels.iter().all(Vec::is_empty) {
            return Ok(());
        }
        self.world.send_external_plan_grouped(ops, cancels);
        Ok(())
    }

    /// 同步一级市场 ETF 实物申购/赎回（含涨停股现金替代）导致的专户持仓与现金变更到组内权威账户。
    pub fn apply_etf_in_kind_transfer(
        &mut self,
        account_id: crate::AccountId,
        transfers: &[(crate::StockId, i64, i64)],
        cash_delta_cents: i64,
    ) -> Result<(), String> {
        if transfers.is_empty() && cash_delta_cents == 0 {
            return Ok(());
        }
        let (group, local) = self.owner_slot(account_id)?;
        let mapped: Vec<(super::StockIdx, i64, i64)> = transfers
            .iter()
            .map(|&(stock_id, qty_delta, cost_delta)| {
                (stock_id.0 as super::StockIdx, qty_delta, cost_delta)
            })
            .collect();
        self.world
            .send_etf_in_kind_transfer(group, local, mapped, cash_delta_cents);
        self.force_full_accounts = true;
        Ok(())
    }

    /// 测试面：切断协调者通道（构造失败路径——poison 等价验证）。
    pub fn sever_world_for_test(&mut self) {
        self.world.sever();
    }

    /// D5 #4 fixture 通道：推远名册账户 next_due（cfg(test)——组权威
    /// 调度面的"无 due tick"形态构造）。
    #[cfg(test)]
    pub fn defer_due_for_test_at(&mut self, ids: &[crate::AccountId], tick: u64) {
        for (group, locals) in self.attention_groups_for_test(ids) {
            self.world.defer_due_group_for_test(group, locals, tick);
        }
    }

    /// 按稳定 AccountId 路由到所属组，不混用全局名册下标与组内 local。
    #[cfg(test)]
    pub fn force_due_for_test_at(&mut self, ids: &[crate::AccountId], tick: u64) {
        let target = tick.max(self.world.global.committed_tick + 1);
        for (group, locals) in self.attention_groups_for_test(ids) {
            self.world.force_due_group_for_test(group, locals, target);
        }
    }

    #[cfg(test)]
    fn attention_groups_for_test(
        &self,
        ids: &[crate::AccountId],
    ) -> std::collections::BTreeMap<super::GroupIdx, Vec<super::LocalIdx>> {
        let mut groups = std::collections::BTreeMap::<super::GroupIdx, Vec<super::LocalIdx>>::new();
        for &id in ids {
            let (group, local) = self
                .owner_slot(id)
                .unwrap_or_else(|error| panic!("注意力注入归属失败：{error}"));
            groups.entry(group).or_default().push(local);
        }
        groups
    }

    /// step_frame 接轨前置约束① fixture 通道：强制下一次轮上报
    /// continuation=true（cfg(test)——Continue 轮的确定性触发）。
    #[cfg(test)]
    pub fn force_continuation_for_test(&mut self) {
        self.world.force_continuation_for_test();
    }

    /// 组注意力调度收集（Sol 二审修复集 5：构造器恢复断言/对账面——
    /// 组线程 next_due 是 runtime 调度权威的真实状态源）。
    /// D5 #4 retail 链：本拍零售决策 trace 收集（world 通道面包装）。
    pub fn collect_retail_traces(
        &mut self,
    ) -> Result<Vec<Vec<crate::session::RetailDecisionTrace>>, super::protocol::RuntimeError> {
        self.world
            .collect_retail_traces()
            .map(|collected| collected.into_iter().map(|(_, traces)| traces).collect())
    }

    /// Owner(g, l) → 全局名册下标（多组映射基；单组 g=0 时退化为 l）。
    fn global_index(&self, owner: super::Owner) -> usize {
        owner.0 as usize * self.accounts_per_group + owner.1 as usize
    }

    pub fn collect_attention(
        &mut self,
    ) -> Result<super::type_aliases::GroupAttentionCounts, String> {
        self.world
            .collect_group_attention()
            .map_err(|e| format!("注意力收集失败：{e:?}"))
    }

    /// 先选择真实来源并认证；版本 shortcut 不能隐藏非法静点，也不制造本人观察。
    fn prepare_delivery_clock(
        &self,
        session: &GameSession,
    ) -> Result<
        (
            super::InformationClockContext,
            Arc<
                std::collections::BTreeMap<
                    crate::StockId,
                    crate::observation::information_clock::InformationTradingAnchor,
                >,
            >,
        ),
        String,
    > {
        self.ensure_session_authority(session)?;
        if self.world_committed_tick() < session.tick() {
            return Err(
                "INFO World tick 落后 Session，不能冒充已提交市场拍后的领先来源".to_owned(),
            );
        }
        let clock = if self.world_committed_tick() == session.tick() {
            super::InformationClockContext::from_session(session)
                .map_err(|error| error.to_string())?
        } else {
            let record = self
                .world
                .committed_calendar_tick()
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "World 领先 Session 的 INFO 缺少真实已提交 TickArc".to_owned())?;
            super::InformationClockContext::after_committed(record)
        };
        let anchors = Arc::new(clock.anchors().map_err(|error| error.to_string())?);
        self.world
            .validate_information_clock(&clock, clock.cutoff(), &anchors)
            .map_err(|error| error.to_string())?;
        Ok((clock, anchors))
    }

    /// 信息投递（Belief-1b·下：稀疏——披露版本变化才下行；组内纯函数
    /// 推进；回写**仅 information 域**——权威调和见设计注记）。
    /// 返回回写条数。
    pub fn deliver_information(&mut self, session: &mut GameSession) -> Result<usize, String> {
        session
            .require_healthy()
            .map_err(|fatal| fatal.to_string())?;
        #[cfg(test)]
        if self.info_delivery_failure_for_test {
            self.info_delivery_failure_for_test = false;
            return Err("INFO 投递失败注入".to_owned());
        }
        let (version, library) = session.runtime_library_handle();
        // 同版本稀疏返回也必须先验证真实 Calendar/World 来源，不能吞掉错日期。
        let (clock, anchors) = self.prepare_delivery_clock(session)?;
        let now = clock.cutoff();
        // 非逐拍同步时，组回执中的最早到期时间可能早于 Session 个人镜像。
        let due_non_immediate = session
            .information_check_floor()
            .is_some_and(|floor| now >= floor)
            || session.has_due_non_immediate_information_check(now);
        if Some(version) == self.last_library_version && !due_non_immediate {
            return Ok(0);
        }
        let version_changed = Some(version) != self.last_library_version;
        let (updates, group_floor) = self.collect_delivery(session, library, clock, anchors)?;
        self.last_library_version = Some(version);
        if version_changed {
            // 新 library 版本建立投递基线时，旧的无基线哨兵缓存必须失效；
            // 即使本拍没有 IPC 个人更新也不能把业务 floor 永久留到 2199。
            session.set_information_check_floor(None);
        }
        let attention_updates: Vec<_> = updates
            .iter()
            .map(|(_, id, state, _)| (*id, state.clone()))
            .collect();
        session.set_runtime_information_checks(&attention_updates);
        for (index, id, _, personal) in updates.iter() {
            session.install_runtime_information(*id, personal.clone());
            let slot = self
                .belief_cache
                .get_mut(*index)
                .ok_or_else(|| format!("INFO 安装账户索引越界：{id:?}"))?;
            *slot = Some(personal.clone());
        }
        session.set_information_check_floor(Some(
            group_floor.unwrap_or_else(GameSession::no_information_check_instant),
        ));
        Ok(updates.len())
    }

    #[cfg(test)]
    pub(crate) fn inject_info_delivery_failure_for_test(&mut self) {
        self.info_delivery_failure_for_test = true;
    }

    /// 已有一次真实版本投递后，才按非即时 cadence 在到期时补投；
    /// 避免恢复首拍把“驱动未记版本”误当成新披露。
    pub(crate) fn clear_information_due_after_prepare(&mut self) {
        self.information_due_after_prepare = false;
    }

    pub(crate) fn set_information_due_after_prepare(&mut self, due: bool) {
        self.information_due_after_prepare = due;
    }

    // 日结和读档共用同一条件，纯前史播种不能冒充本局已投递的公开信息。
    fn information_baseline_for(session: &GameSession) -> Option<u32> {
        session
            .has_session_lifetime_disclosure()
            .then(|| session.runtime_library_handle().0)
    }

    pub(crate) fn install_civil_information_baseline(&mut self, session: &mut GameSession) {
        self.last_library_version = Self::information_baseline_for(session);
        // 日结可能首次披露或推进个人检查时间，次日必须按已提交的个人态重算。
        session.set_information_check_floor(None);
    }

    pub(crate) fn has_information_delivery_baseline(&self) -> bool {
        self.last_library_version.is_some()
    }

    pub(crate) fn should_deliver_information(&self) -> bool {
        // 新局首拍不自动补投既有 cadence；恢复档已有 library 基线，
        // 新局首次公开则走 intraday_published 分支。
        self.information_due_after_prepare && self.last_library_version.is_some()
    }

    /// 测试面：跳过版本判据强制投递（机制验证用）。
    pub fn deliver_information_for_test(
        &mut self,
        session: &mut GameSession,
    ) -> Result<usize, String> {
        session
            .require_healthy()
            .map_err(|fatal| fatal.to_string())?;
        let (version, library) = session.runtime_library_handle();
        let (clock, anchors) = self.prepare_delivery_clock(session)?;
        let version_changed = Some(version) != self.last_library_version;
        let (updates, group_floor) = self.collect_delivery(session, library, clock, anchors)?;
        self.last_library_version = Some(version);
        if version_changed {
            // 新 library 版本建立投递基线时，旧的无基线哨兵缓存必须失效；
            // 即使本拍没有 IPC 个人更新也不能把业务 floor 永久留到 2199。
            session.set_information_check_floor(None);
        }
        let attention_updates: Vec<_> = updates
            .iter()
            .map(|(_, id, state, _)| (*id, state.clone()))
            .collect();
        session.set_runtime_information_checks(&attention_updates);
        for (index, id, _, personal) in updates.iter() {
            session.install_runtime_information(*id, personal.clone());
            let slot = self
                .belief_cache
                .get_mut(*index)
                .ok_or_else(|| format!("INFO 安装账户索引越界：{id:?}"))?;
            *slot = Some(personal.clone());
        }
        session.set_information_check_floor(Some(
            group_floor.unwrap_or_else(GameSession::no_information_check_instant),
        ));
        Ok(updates.len())
    }

    /// 不可变会话相：组装载荷→组内推进→收更新（借用隔离——回写在
    /// 调用方可变相执行）。
    fn collect_delivery(
        &mut self,
        session: &GameSession,
        library: std::sync::Arc<crate::information::PublicLibrary>,
        clock: super::InformationClockContext,
        as_of_anchors: Arc<
            std::collections::BTreeMap<
                crate::StockId,
                crate::observation::information_clock::InformationTradingAnchor,
            >,
        >,
    ) -> Result<DeliveryBatch, String> {
        let now = clock.cutoff();
        let attentions_full = session.runtime_attention_full_states();
        let by_id: std::collections::BTreeMap<crate::AccountId, _> =
            attentions_full.into_iter().collect();
        let mut attentions = vec![Vec::new(); self.world.n_groups()];
        for (global, id) in self.id_map.iter().enumerate() {
            let account = session
                .account(*id)
                .ok_or_else(|| format!("信息投递名册账户缺失：{id:?}"))?;
            let strategy = account.strategy();
            let required = strategy.is_some_and(|strategy| {
                strategy.retail_style().is_some() || strategy.belief_chain_params().is_some()
            });
            if !session.runtime_has_belief_participant(*id) {
                if required {
                    return Err(format!(
                        "信息投递实际策略要求个人态但 participant 缺失：{id:?}"
                    ));
                }
                // 无个人信息能力的真实账户不属于投递名册；不是缺少 attention 的 fallback。
                continue;
            }
            if strategy.is_none() {
                return Err(format!("信息投递 participant 存在但无实际策略：{id:?}"));
            }
            let state = by_id
                .get(id)
                .ok_or_else(|| format!("信息投递 participant 缺 attention：{id:?}"))?;
            let (group, local) = (
                global / self.accounts_per_group,
                global % self.accounts_per_group,
            );
            attentions[group].push((local as super::LocalIdx, *id, state.clone()));
        }
        let payload = super::world::GroupInformationPayload {
            now,
            clock,
            as_of_anchors,
            library,
            attentions,
        };
        let (collected, information_check_floor) = self
            .world
            .deliver_information(payload)
            .map_err(|e| format!("信息投递编排失败：{e:?}"))?;
        let mut updates = Vec::new();
        for (g, group_updates) in collected {
            for (local, state, personal) in group_updates {
                let id = self.account_by_owner((g, local)).ok_or_else(|| {
                    format!("信息投递回执 owner 不在真实名册：group={g} local={local}")
                })?;
                let index = g as usize * self.accounts_per_group + local as usize;
                updates.push((index, id, state, personal.into()));
            }
        }
        Ok((updates, information_check_floor))
    }

    /// P2-1a 红证读面（cfg(test)）：个人态实际安装计数。
    #[cfg(test)]
    pub fn personal_installs_for_test(&self) -> u64 {
        self.personal_installs
    }

    /// P2-1b 红证读面（cfg(test)）：账户回写实际写入计数。
    #[cfg(test)]
    pub fn account_writes_for_test(&self) -> u64 {
        self.account_writes
    }

    /// candle 退役战役旋钮 1（cfg(test)）：安装读路径 active close +1
    /// 分（合同 1 开旋钮必红——判别 install 数据源）。
    #[cfg(test)]
    pub fn candle_knob_tamper_active_for_test(&mut self) {
        self.candle_knob_tamper_active = true;
    }

    /// candle 退役战役旋钮 2（cfg(test)）：安装读路径 turnover 置 0
    ///（合同 1 的 trade_stats 对照红——判别 stats 2 字段贯通）。
    #[cfg(test)]
    pub fn candle_knob_drop_turnover_for_test(&mut self) {
        self.candle_knob_drop_turnover = true;
    }

    /// 非 EveryTick 路径：把组内本拍 dirty/pending 个人态安装到 Session，
    /// 保证组 Observe 已推进的获知不延迟到下一 Start。
    pub(crate) fn install_dirty_personal_into_session(
        &mut self,
        session: &mut GameSession,
    ) -> Result<usize, String> {
        let collected = self
            .world
            .collect_group_belief()
            .map_err(|error| format!("组个人态收集失败：{error:?}"))?;
        let mut installed = 0usize;
        for (group, rows) in collected {
            for (local, snapshot) in rows {
                let index = group as usize * self.accounts_per_group + local as usize;
                let id = *self
                    .id_map
                    .get(index)
                    .ok_or_else(|| format!("组个人态全局下标越界：group={group} local={local}"))?;
                let personal: crate::session::SharedRuntimePersonal = snapshot.into();
                session.install_runtime_information(id, personal.clone());
                let slot = self
                    .belief_cache
                    .get_mut(index)
                    .ok_or_else(|| format!("组个人态缓存越界：{id:?}"))?;
                *slot = Some(personal);
                installed += 1;
            }
        }
        Ok(installed)
    }

    #[cfg(test)]
    pub(crate) fn collect_belief_authority_for_test(
        &mut self,
    ) -> Result<super::type_aliases::GroupBeliefSnapshots, String> {
        self.world
            .collect_group_belief()
            .map_err(|error| format!("组权威信念收集失败：{error:?}"))
    }

    /// 信念个人态收集（D3a-2b：同源校验/后续驱动读面——**全量语义**
    /// 读面；生产安装链的 dirty 过滤在 step 内部承载，不经此面。
    /// P2-1a：随附 dirty 掩码（读面一般忽略；同源校验可用）。
    pub fn collect_belief(
        &self,
    ) -> Result<super::type_aliases::GroupOptionalBeliefSnapshots, String> {
        // P2-2a：读面不经组线程（上行已稀疏化）——由增量缓存承载
        //（构造期投影基线+每 tick dirty 增量合并，与组端权威同源）。
        let per = self.accounts_per_group.max(1);
        Ok((0..self.id_map.len().div_ceil(per))
            .map(|g| {
                (
                    g as super::GroupIdx,
                    self.belief_cache[g * per..]
                        .iter()
                        .take(per)
                        .map(|value| value.as_ref().map(|personal| personal.to_snapshot()))
                        .collect(),
                )
            })
            .collect())
    }

    /// P2-3d 守卫读面（cfg(test)）：组端 EchoBelief 真读面（稀疏——本 tick
    /// 演进位）。collect_belief 是驱动器缓存、不反映组槽——Abort 恢复
    /// 完整性守卫须读组端权威槽。
    #[cfg(test)]
    pub fn collect_group_belief_for_test(
        &mut self,
    ) -> Result<super::type_aliases::GroupBeliefSnapshots, String> {
        self.world
            .collect_group_belief()
            .map_err(|e| format!("belief 组读面失败：{e:?}"))
    }

    /// Sol 复核阻断 P1-2 四面对账（cfg(test)）：发布版本 belief 分片
    /// 只读（与组权威行逐位对照的发布面）。
    #[cfg(test)]
    pub fn published_belief_shard_for_test(
        &self,
        group: super::GroupIdx,
    ) -> std::sync::Arc<Vec<(super::LocalIdx, super::world::BeliefParticipantSnapshot)>> {
        let published = self.world.publication().load();
        published.groups[group as usize].belief.clone()
    }

    /// 计划簿收集（D3a-2c 件5：组内 PlanBook 上行——测试/红证面；生产
    /// 交付点投影在 step 内）。⑤b 起为**读面**（EchoPlansFull 幂等全量）。
    pub fn collect_plans(
        &mut self,
    ) -> Result<Vec<(super::GroupIdx, crate::plans::PlanBook)>, String> {
        self.world
            .collect_plans()
            .map_err(|e| format!("计划簿收集失败：{e:?}"))
    }

    /// 保留 EchoPlans 的 dirty 诊断读面；EveryTick 完整交付使用 collect_plans。
    pub fn collect_plans_echo(
        &mut self,
    ) -> Result<Vec<(super::GroupIdx, crate::plans::PlanBook)>, String> {
        self.world
            .collect_plans_echo()
            .map_err(|e| format!("计划簿收集（生产通道）失败：{e:?}"))
    }

    /// 开仓派生读面收集（D3a-2c：组线程 observe 直调的派生——红证锚）。
    pub fn collect_open_derivations(
        &mut self,
    ) -> Result<super::type_aliases::GroupOpenDerivations, String> {
        self.world
            .collect_open_derivations()
            .map_err(|e| format!("开仓派生收集失败：{e:?}"))
    }

    /// 观察基收集（D3a-1：组线程 price_paths 上行——计划链端口径/
    /// 测试面）。
    pub fn collect_observations(
        &mut self,
    ) -> Result<super::type_aliases::GroupObservations, String> {
        self.world
            .collect_group_observations()
            .map_err(|e| format!("观察基收集失败：{e:?}"))
    }

    /// 组账户快照（Sol 二审修复集 4：T+1 冻结面断言/对账——
    /// frozen_today 的权威在组线程，会话侧无镜像）。
    pub fn world_accounts_snapshot(
        &mut self,
    ) -> Result<Vec<(super::GroupIdx, Vec<super::group::GroupAccount>)>, String> {
        self.world
            .snapshot_accounts()
            .map_err(|e| format!("账户快照失败：{e:?}"))
    }

    /// 仅验证 World 的 Abort 机械可逆性；不冒充公开 driver 的完整提交与 terminal 契约。
    #[cfg(test)]
    pub(crate) fn run_world_tick_for_test(&mut self) -> Result<(), String> {
        self.world
            .run_ticks(1)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// 消费本拍 sideband；report_log 不再永久保存第二份诊断历史。
    #[cfg(feature = "simulation-diagnostics")]
    pub(crate) fn take_causal_facts(
        &mut self,
    ) -> (
        Vec<super::diagnostics::DeskCausalFact>,
        Option<crate::diagnostics::causal::FactTime>,
        std::collections::BTreeMap<crate::StockId, u64>,
    ) {
        let mut facts = std::mem::take(&mut self.pending_causal);
        let (mut drained, time, clocks) = self.take_drain_causal_facts();
        facts.append(&mut drained);
        #[cfg(test)]
        let facts = if self.unresolved_causal_source_for_test {
            facts
                .into_iter()
                .map(|mut fact| {
                    match &mut fact.kind {
                        super::diagnostics::DeskCausalKind::Submitted { source, .. }
                        | super::diagnostics::DeskCausalKind::Cancelled { source, .. } => {
                            *source = super::diagnostics::OperationSource::NonPlayerUnresolved;
                        }
                        _ => {}
                    }
                    fact
                })
                .collect()
        } else {
            facts
        };
        (facts, time, clocks)
    }

    #[cfg(all(test, feature = "simulation-diagnostics"))]
    pub(crate) fn unresolved_causal_source_for_test(&mut self) {
        self.unresolved_causal_source_for_test = true;
    }

    #[cfg(all(test, feature = "simulation-diagnostics"))]
    pub(crate) fn fail_seal_once_for_test(&mut self) {
        self.world.set_seal_ack_failure_once_for_test(0);
    }

    /// 测试面：注入 tick 级校验器（构造 step 失败路径——Sol 二审
    /// 修复集 3 的 fail-fast 断言用；step_via_runtime 每次构造驱动器，
    /// 测试只能经独立驱动器注入）。
    pub fn set_world_validator_for_test(&mut self, v: super::coordinator::Validator) {
        self.world.set_validator(v);
    }

    /// 测试控制面（Sol 二审修复集 4）：注入日结候选校验器（构造日结
    /// 失败路径——组日结日志 Abort 冲回的等价断言用）。
    #[cfg(test)]
    pub fn set_day_end_validator_for_test(&mut self, v: super::world::DayEndValidator) {
        self.world.set_day_end_validator(v);
    }

    /// D3b 件 5：个人态注入（cfg(test)）——restructure fixture 的组内
    /// 等价（session 版 personal.install 的下行面）。
    #[cfg(test)]
    pub fn install_personal_for_test(
        &mut self,
        local: super::LocalIdx,
        snapshot: super::world::BeliefParticipantSnapshot,
    ) {
        self.world.install_personal_for_test(local, snapshot);
    }

    /// D3b 复审注入通道（cfg(test)）：计划事件按 PlanId.owner 下行所属组（restructure
    /// fixture 的组内等价——session 版 commit_injected_plan_roots 的
    /// 计划事件面）。
    #[cfg(test)]
    pub fn apply_plan_events_for_test(
        &mut self,
        events: Vec<(crate::plans::PlanId, crate::plans::PlanEvent)>,
    ) {
        let mut grouped = std::collections::BTreeMap::<super::GroupIdx, Vec<_>>::new();
        for (id, event) in events {
            let group = self.plan_group_for_test(id.owner);
            grouped.entry(group).or_default().push((id, event));
        }
        for (group, events) in grouped {
            self.world.apply_plan_events_for_test(group, events);
        }
    }

    /// D3b 件 4 fixture 通道（cfg(test)）：复审候选按 AccountId 注入所属组（组内
    /// 复审块+开仓循环用注入值替代 observe 产物——一次消费即清）。
    #[cfg(test)]
    pub fn inject_review_assessments_for_test(
        &mut self,
        account: crate::AccountId,
        assessments: std::collections::BTreeMap<crate::StockId, crate::plans::CandidateAssessment>,
    ) {
        let group = self.plan_group_for_test(account);
        self.world
            .inject_review_assessments_for_test(group, account, assessments);
    }

    /// D3b 件 4 fixture 通道（cfg(test)）：组簿测试变换按 owner 下行所属组（手工
    /// 簿推进的组内等价——闭包直施组权威簿，undo 可逆）。
    #[cfg(test)]
    pub fn mutate_plan_book_for_test(
        &mut self,
        owner: crate::AccountId,
        mutate: Box<dyn FnOnce(&mut crate::plans::PlanBook) + Send>,
    ) {
        let group = self.plan_group_for_test(owner);
        self.world.mutate_plan_book_for_test(group, owner, mutate);
    }

    #[cfg(test)]
    fn plan_group_for_test(&self, owner: crate::AccountId) -> super::GroupIdx {
        let index = self
            .id_map
            .iter()
            .position(|&id| id == owner)
            .unwrap_or_else(|| panic!("PlanWriterOwnershipViolation：注入owner={owner:?}不在名册"));
        (index / self.accounts_per_group) as super::GroupIdx
    }

    /// D3b 件 4 fixture 通道（cfg(test)）：观察基分钟序列注入下行组 0
    ///（set_urgency_minutes 的组内等价）。
    #[cfg(test)]
    pub fn inject_observation_minutes_for_test(&mut self, stock: u16, minutes: Vec<(u64, i64)>) {
        self.world
            .inject_observation_minutes_for_test(stock, minutes);
    }

    /// D3b 件 4 fixture 通道（cfg(test)）：belief 簿测试变换下行组 0
    ///（observe_equity 等手工 belief 面直改的组内等价）。
    #[cfg(test)]
    pub fn mutate_belief_for_test(
        &mut self,
        account: crate::AccountId,
        mutate: Box<dyn FnOnce(&mut crate::strategy::BeliefBook) + Send>,
    ) {
        self.world.mutate_belief_for_test(account, mutate);
    }

    /// 公共视图只读（组装面）。
    pub fn world_public_views(&self) -> &[super::protocol::StockPublic] {
        self.world.public_views()
    }
}

impl RuntimeDriver {
    /// 与 step 共用完整提交；typed 错误保留 Session 首个 fatal，不重复推进 tick/seq。
    pub fn step_frame_equivalent(
        &mut self,
        session: &mut GameSession,
    ) -> Result<Vec<Event>, crate::session::StepFatal> {
        session.step_with_external_runtime_driver(self)
    }
}

impl RuntimeDriver {
    /// 翻转缺口②余段（批 8h·部分4）：事件 seq 写入会话权威。
    ///
    /// 旧管线语义（`continuous_tick_finalizer.rs:244-246`）：事件经
    /// `collect_events(facts, session.state.seq)` 从当前权威 seq 起单调
    /// 分配，安装后 `state.seq = collected.next_seq`。runtime 等价：
    /// driver 的全局 seq 游标在**构造时从 `session.state.seq` 初始化**、
    /// 每步安装后写回——两端 seq 空间合一（单调续接，无重号无跳号）。
    pub fn sync_seq_into_session(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        session.set_runtime_seq(self.next_seq);
        Ok(())
    }

    /// 从会话权威 seq 初始化驱动器游标（构造后、首步前调用一次）。
    /// step_frame 接轨件 2：游标语义=**最后已用 seq**（与旧管线
    /// `collect_events(facts, state.seq)` 的输入/返回游标同式——分配
    /// 器先加后取，第一条取得 state.seq+1，TickFrame `(seq_from,
    /// seq_to]` 契约；空拍游标不动=权威 seq 不变）。
    pub fn adopt_session_seq(&mut self, session: &GameSession) {
        self.next_seq = session.current_seq();
    }
}

impl RuntimeDriver {
    /// 翻转缺口②第三段（批 8h·部分5）：行情安装（candidate 投影等价）。
    ///
    /// 旧管线 `commit_from` 以整 candidate 交换安装全部权威域；runtime
    /// 等价的第一块是**行情域**：`restore_prices`（旧管线 `Market` 的
    /// 恢复事实写入口，校验后安装 last/last_close）——driver 每步把
    /// 收束点公共态写入会话 `markets`。逐步补齐其余域（登记）。
    pub fn install_market_views(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        let views: Vec<super::protocol::StockPublic> = self.world_public_views().to_vec();
        // P1-5（Sol）：配置从会话真实 setup 读——不硬编码。
        let setup = session.export_setup_for_runtime();
        let tpd = setup.ticks_per_day.max(1);
        let auction = setup.auction_ticks;
        let closing = setup.closing_auction_ticks;
        let history_len = setup.history_len;
        let tick = session.tick();
        // D5 存档对齐：完成连续 tick 数按 tick 推导（tick/tpd 替代
        // state.day——日界安装序在 install 之后时 day 尚未推进，而 save
        // 校验口径（persistence.rs）以含日界的绝对 tick 计——两序下
        // tick 推导恒一致）。
        let day = tick / tpd.max(1);
        let continuous_per_day = tpd.saturating_sub(auction).saturating_sub(closing);
        let completed_cont =
            day * continuous_per_day + (tick % tpd).saturating_sub(auction).min(continuous_per_day);
        let expected_len = (completed_cont as usize).min(history_len);
        for (idx, view) in views.iter().enumerate() {
            let code = crate::StockId(idx as u32);
            if let Some(market) = session.market_mut_for_runtime(&code) {
                market.restore_prices(
                    Money::from_cents(view.last_price),
                    Money::from_cents(view.last_close),
                );
            } else {
                return Err(format!("行情安装：股 {idx} 不在会话目录"));
            }
            // 价格历史（尾部 expected_len 条，正价）。
            let hist: Vec<Money> = view
                .recent_prices
                .iter()
                .rev()
                .take(expected_len)
                .rev()
                .map(|&c| Money::from_cents(c.max(1)))
                .collect();
            session.set_runtime_price_history(&code, hist);
            // 分钟收盘（D4·t4 对等）：**位置合并**保留会话先验前缀、
            // 追加 desk 本日新增段（旧管线=owner 补丁"先验逐字节保留+
            // 追加段=本 tick 收盘价"；此前整值替换丢先验）。跨日由
            // 日结清会话侧历史对齐（desk roll_day 清、键带当日偏移）。
            let mut merged: Vec<crate::observation::MarketMinuteClose> =
                session.runtime_minute_history(&code).to_vec();
            let skip = merged.len();
            for &(minute, c) in view.minute_closes.iter().skip(skip) {
                merged.push(crate::observation::MarketMinuteClose {
                    absolute_trading_minute: minute,
                    close: Money::from_cents(c.max(1)),
                });
            }
            session.set_runtime_minute_closes(&code, merged);
            // B2：分钟K桶镜像安装——**增量追加**（位置合并的低拷贝形态：
            // 跨日 desk 已 roll 清桶/暂存（P1-6 同因），session 侧保留
            // 当日桶直到日结冻结后清——desk 列表恒为镜像尾部延续；
            // 镜像内不再重建整 Vec——性能配对归因项：每 tick 全量
            // 重建曾占 ~100μs/tick）。
            let skip_bars = session.runtime_minute_bars(&code).len();
            session.runtime_append_minute_bars(
                &code,
                &view
                    .minute_bars
                    .iter()
                    .skip(skip_bars)
                    .copied()
                    .collect::<Vec<_>>(),
            );
        }
        // P1-10（Sol）：注意力候选真实写回——组线程 next_due 是调度
        // 权威（替换"推到 tick"的假迁移）。P2-3e：生产安装段改稀疏上行
        //（只回本 tick 演进位；非演进位 session 镜像==组权威——不变式
        // 同 belief P2-2a。B fixture due≈20-40/tick vs 名册 20000）。
        // 【P0 画像】attention_heap 段（D6：稀疏收集 + heap 全名册镜像
        // 重建——set_runtime_attention 内 O(名册) collect）。
        {
            let _seg = super::step_profile::scope(super::step_profile::StepSegment::AttentionHeap);
            let collected = self
                .world
                .collect_group_attention_sparse()
                .map_err(|e| format!("注意力收集失败：{e:?}"))?;
            let mut entries = Vec::new();
            for (g, attention) in collected {
                for (local, next_due, rng_state) in attention {
                    if let Some(id) = self
                        .id_map
                        .get(g as usize * self.accounts_per_group + local as usize)
                        .copied()
                    {
                        entries.push((id, next_due, rng_state));
                    }
                }
            }
            session.set_runtime_attention(&entries);
        }
        Ok(())
    }

    /// 翻转缺口②第三段：日界安装（runtime DayEnd → 会话日界）。
    /// `day_end_with_market` = `day_end`（既有编排）+ 行情安装收尾——
    /// 旧管线日界的行情面（昨收翻转）由 `roll_day` 已在 runtime 侧完成、
    /// 会话侧经 `end_civil_day` 权威推进，此处补行情同步。
    pub fn day_end_with_market(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.install_manual_day_end(session, false)
    }
}

impl RuntimeDriver {
    /// 翻转附带域补建（批 8 终点批）：candle/K 历史回写（history_reads
    /// 的读侧数据源）。
    ///
    /// 旧管线：`candle_book`（会话权威）由 finalizer 每 tick 安装活动 K
    /// 与历史；history_reads 在查询时记录（beliefs 经 BeliefBook 参与者
    /// 集合由策略侧维护）。runtime 等价：desk 端 `market.candles`（日界
    /// 入档）与活动 K 由收束点公共态承载——本方法把它们回写会话
    /// `candle_book`（X1 标记），读侧查询/记录路径不变（旧管线单一代码
    /// 路径 ⇒ 等价传递）。belief_participants：策略数据化（StrategyData）
    /// 已承载参与者身份，BeliefBook 的会话侧镜像随账户面批（登记）。
    pub fn install_candles(&mut self, session: &mut GameSession) -> Result<(), String> {
        self.install_candles_with_mode(session, false)
    }

    /// Sol 终审四审 A2：post_day_end=world 日结**之后**的补装（ends_day
    /// 段尾）——desk roll 后新日 active 是起始占位，档校验（fault2076）
    /// 期望日界静点 active 为空 ⇒ 强制清除；常规安装（false）不变。
    ///
    /// candle 退役刀 1（数据源切换）：active 观察面改读**发布版本**
    /// （`PublishedTick.desks[].view` 的 daily_active 5 元组+扩 2 字段
    /// turnover/trade_count——desk 构造点单点同源），EchoCandles 生产
    /// 往返退役（原每拍 5 desk 广播+全量 history Vec 克隆+收齐——
    /// history 消费侧零读者，纯浪费）。等价论证（设计稿 §2）：
    /// 发布版本 active=终轮 DeskReport 附带（Seal 收敛点），desk active
    /// 拍内只在成交时演进、Seal 后不变 ⇒ 与原 install 时点的 desk 往返
    /// 同值；post_day_end 形态走 clear 分支不消费 active（发布版本残留
    /// 无害）。刀 2：相位判定输入（setup 导出）外提循环外+预计算。
    /// 语义变化登记（复核确认）：原"desk 通道断连时 install 显式失败"
    /// 的收集面退役——发布版本为已提交一致快照，sever 后 install 用
    /// 最后发布版本仍成功（非部分数据；sol3 断连测试随批 2 改写）。
    pub fn install_candles_with_mode(
        &mut self,
        session: &mut GameSession,
        post_day_end: bool,
    ) -> Result<(), String> {
        self.ensure_session_authority(session)?;
        let published = self.world.publication().load();
        if published.tick != self.world.global.committed_tick {
            return Err(format!(
                "发布版本滞后：published={} 而 committed={}（单点发布不变量破坏）",
                published.tick, self.world.global.committed_tick
            ));
        }
        // 刀 2：循环不变量外提（原每股 export_setup 重复导出×N 股）。
        let s = session.export_setup_for_runtime();
        let tpd_now = s.ticks_per_day.max(1);
        // 日结拍判定（C2/C3 相位基准）：本拍步后 tick 为 tpd 倍数 ⇒
        // ends_day 段的日终迁移（commit_active）即将执行。
        let ends_day = session.tick().is_multiple_of(tpd_now);
        let day_tick = session.tick() % tpd_now;
        let auction_entry = s.auction_ticks - s.auction_ticks / 3;
        let candle_time = session.candle_date_time_for_runtime();
        for shard in &published.desks {
            let code = crate::StockId(u32::from(shard.stock));
            let view = &shard.view;
            // 日 K 相位状态机（Sol 终审四审 public_step 方案 B，协调者
            // 批复）：归档权收归 session 日终迁移（commit_active）唯一
            // 承载。本函数只承载 C1（active 装载/占位）与 C3（清空）。
            // C3（方案 B）：active 清空仅两源——迁移后补装
            // （post_day_end）与**迁移已执行后的**新日申报窗。日结拍
            // 的常规 install（先于 ends_day 迁移执行）不得清当日
            // active（session active 仍持当日终态，是日终迁移
            // commit_active 的唯一归档输入；此处清空会使日界静点丢
            // 当日 K——fault2064 少条形态）。
            let active_must_be_empty = post_day_end || (day_tick < auction_entry && !ends_day);
            if active_must_be_empty {
                session.clear_active_candle_for_runtime(&code);
            }
            // 无成交日的**占位 K**（旧管线 mark_candle(None, time, last, 0)
            // 占位语义——日终 commit 归档占位 K，档校验不因无交易日缺条
            // fault2064）。desk active 仅在成交时建立——连续段缺席时以
            // 收束点 last_price 合成（发布版本同源值）。
            // W3 缺陷 2 修复：占位 K 只补**缺失**场景，不得覆盖已有
            // 活动 K 的量/额/笔数。占位形态两源：①发布版本 view.daily_
            // active 为 None；②desk 行情收尾（`finish_round` 的 candle
            // `get_or_insert`——复核修正归因，原注释误写 snapshot_
            // market）对新日零占位重建（日界拍 roll_day 归档真实 K 后
            // 立即发生）——view.daily_active=Some 但 v=0。两者同属占位。
            // session 侧已有当日活动 K（time 匹配——真实终态，日终迁移
            // commit_active 的唯一归档输入）时跳过安装，否则真实量/
            // 额/笔被零值整体覆盖归档（W3 接线实证缺陷）。
            let view_is_placeholder = view.daily_active.is_none_or(|(_, _, _, _, v)| v == 0);
            if view_is_placeholder && !active_must_be_empty && !post_day_end {
                let existing = session.runtime_active_candle(&code);
                let placeholder_needed = existing
                    .as_ref()
                    .is_none_or(|candle| candle.time != candle_time);
                if placeholder_needed {
                    let last = view.last_price.max(1);
                    let placeholder = crate::money::Money::from_cents(last);
                    session.set_active_candle_for_runtime(
                        &code,
                        crate::session::DailyCandle {
                            time: candle_time,
                            open: placeholder,
                            high: placeholder,
                            low: placeholder,
                            close: placeholder,
                            volume: 0,
                            trade_stats: Some(Default::default()),
                        },
                    );
                }
            }
            if let Some((o, h, l, c, v)) = view
                .daily_active
                .filter(|(_, _, _, _, v)| *v > 0)
                .filter(|_| !active_must_be_empty)
            {
                // 旋钮 1（cfg(test) 突变判别）：close 篡改 +1 分——判别
                // 安装数据源真为发布版本读路径（合同 1 负控）。
                #[cfg(test)]
                let c = if self.candle_knob_tamper_active {
                    c + 1
                } else {
                    c
                };
                // 旋钮 2：turnover 置 0——判别 stats 2 字段贯通。
                #[cfg(test)]
                let turnover = if self.candle_knob_drop_turnover {
                    0
                } else {
                    view.daily_active_turnover_cents
                };
                #[cfg(not(test))]
                let turnover = view.daily_active_turnover_cents;
                session.set_active_candle_for_runtime(
                    &code,
                    crate::session::DailyCandle {
                        time: candle_time,
                        open: Money::from_cents(o),
                        high: Money::from_cents(h),
                        low: Money::from_cents(l),
                        close: Money::from_cents(c),
                        volume: v,
                        trade_stats: Some(crate::session::DailyTradeStats {
                            turnover_cents: turnover.max(0) as u64,
                            trade_count: view.daily_active_trade_count,
                        }),
                    },
                );
            }
        }
        Ok(())
    }

    /// desk K 数据抽取（**测试对账面通道**；candle 退役刀 1 后生产
    /// install_candles 改读发布版本——本通道保留为 desk 权威对照的
    /// 唯一测试面。**生产零调用验证**：全仓 `grep -rn
    /// "world_desk_finals_for_candles\|take_candle_projection" --include
    /// ="*.rs"` 中生产调用点只允许 install_candles_with_mode 批 1 前
    /// 形态——刀 1 落地后生产侧零引用（仅本 pub(crate) 测试面+sever
    /// 断连守卫单测），复活生产调用须经 candle 设计稿复核）。
    /// Sol 二审修复集 3：收集错误全传播（不吞发送失败/异常消息）。
    #[cfg(test)]
    pub(crate) fn world_desk_finals_for_candles(
        &mut self,
    ) -> Result<Vec<super::type_aliases::StockCandleProjection>, super::protocol::RuntimeError>
    {
        self.world.take_candle_projection()
    }
}

/// D5 adopt 收集：会话旧簿在途单 → desk 初始簿种子（按股 idx——owner
/// 名册映射组 0 位；直入形态不受理回执/不 purse——组内成交落账走外来
/// 单路径，Sol 六/七审的外来面承载）。
fn resting_order_seeds_from_session(
    session: &GameSession,
    id_map: &[crate::AccountId],
    accounts_per_group: usize,
    static_handover: bool,
) -> Result<Vec<Vec<super::desk::DeskRestingSeed>>, String> {
    // D5 restore 等价：runtime 形态（旧簿空）下单权威=restore 重建的信封
    // 账本（save 的 live_envelopes）——desk 种子从账本键恢复（purse 与
    // 价格面自 audit 真值直取——runtime 信封已收口真 limit/精确 escrow
    // purse，A2 时期的零标记/1 分占位形态退役）。
    let snapshot = session.runtime_resting_orders_snapshot();
    let from_ledger = snapshot.iter().all(|(_, orders)| orders.is_empty());
    let mut seeds: Vec<Vec<super::desk::DeskRestingSeed>> = Vec::new();
    if from_ledger {
        let ledger_entries = session
            .runtime_envelope_ledger_snapshot()
            .map_err(|fatal| format!("信封账本快照派生失败：{fatal:?}"))?;
        for (key, envelope) in ledger_entries {
            // Sol 终审修复 1c 同族：owner 用真实组号（此前写死组 0
            // ——多组 restore 的挂单被错归组 0 的同 local 账户）。
            let global = id_map
                .iter()
                .position(|id| *id == key.account)
                .ok_or_else(|| {
                    format!("账本挂单 owner 不在世界名册（无法迁移）：{:?}", key.account)
                })?;
            let (g, local) = (
                (global / accounts_per_group.max(1)) as super::GroupIdx,
                (global % accounts_per_group.max(1)) as super::LocalIdx,
            );
            let stock = key.stock.0 as usize;
            if seeds.len() <= stock {
                seeds.resize(stock + 1, Vec::new());
            }
            // D5 restore 链最后一层：audit/ purse 数值面自 save 契约直取
            // （desk 权威——此前 remaining 退 1 股占位使续拍种子量错）。
            // Sol 终审四审符号价族：limit=受理价真值（runtime 信封已收口
            // 真价面）——1 分占位标记退役；非正=档损坏，显式失败（此前
            // 占位使 restore 后公开簿/笼子参考价错乱——bids=[(1,100)]
            // 形态、新单被 cage 误拒）。
            let price = envelope.audit().limit.cents();
            if price <= 0 {
                return Err(format!(
                    "账本挂单 limit 非正（档损坏或旧标记形态）：account={:?}, stock={:?}, order={}",
                    key.account, key.stock, key.order.0
                ));
            }
            let qty = envelope.audit().remaining_qty;
            let purse = if key.side == crate::orderbook::Side::Buy {
                envelope.live().cash.cents()
            } else {
                0
            };
            // Sol 五审件 1：累计事实（成交额/数量/费用分项）自 audit
            // 直取——desk 种子归零会使续填重算最低佣金（purse 不足
            // 显式失败）与费用口径漂移。
            let audit = envelope.audit();
            seeds[stock].push(super::desk::DeskRestingSeed {
                owner: (g, local),
                side: key.side,
                price,
                qty,
                purse,
                filled_value: audit.filled_value.cents(),
                filled_qty: audit.filled_qty,
                charged_commission: audit.charged.commission.cents(),
                charged_stamp_tax: audit.charged.stamp_tax.cents(),
                charged_transfer_fee: audit.charged.transfer_fee.cents(),
                // restore 形态：受理事件已随此前世界交付（save 前事件
                // 历史），直入不重放 Accepted。
                accepted_delivered: true,
                // D5 复核修复（Major 1，复审修正）：OrderId 编码低 48 位
                // =desk 本地序号（高位为 stock 域——group.rs order_id_of
                // 的编码式；直取整值会使 stock≥1 时 serial 跳天、截点
                // 过滤反向失真）。
                serial: super::group::desk_order_serial(key.order.0),
            });
        }
        // ledger 的 owner 键顺序不表示同价 FIFO；持久化时 seq 已是本地 serial。
        for orders in &mut seeds {
            orders.sort_by_key(|order| order.serial);
        }
        return Ok(seeds);
    }
    let n_stocks = snapshot
        .iter()
        .map(|(code, _)| code.0 as usize + 1)
        .max()
        .unwrap_or(0);
    seeds = vec![Vec::new(); n_stocks];
    // D5 复核修复（Major 1，复审修正）：adopt 形态的 desk 序号=构造期
    // 递增自然序（与 desk next_serial 起始衔接；0 字面量会使多单共享
    // (stock, 0) 身份——组端 Cancel/释放按 order_serial 关联错乱）。
    let mut adopt_serial: u64 = 1;
    // Sol 五审件 1：adopt 单的累计事实自信封账本 join（旧簿 Order 不
    // 携费用分项；restore 侧 build_ledger 对每张在场委托都建有信封
    // ——fault2218 缺失即显式拒绝，join 恒命中）。
    // 键 Side 无 Ord——方向入键用秩（Buy=0/Sell=1，与会话侧 side_rank 同式）。
    let ledger: std::collections::BTreeMap<
        (crate::AccountId, crate::StockId, crate::OrderId, u8),
        crate::session::pipeline::Envelope,
    > = session
        .runtime_envelope_ledger_snapshot()
        .map_err(|fatal| format!("信封账本快照派生失败：{fatal:?}"))?
        .into_iter()
        .map(|(key, envelope)| {
            let side_rank = u8::from(matches!(key.side, crate::orderbook::Side::Sell));
            ((key.account, key.stock, key.order, side_rank), envelope)
        })
        .collect();
    for (code, orders) in snapshot {
        for order in orders {
            // Sol 终审修复 1c 同族：owner 用真实组号（同上）。
            let global = id_map
                .iter()
                .position(|id| *id == order.owner)
                .ok_or_else(|| {
                    format!(
                        "旧簿挂单 owner 不在世界名册（无法迁移）：{:?} {:?}",
                        order.owner, code
                    )
                })?;
            let (g, local) = (
                (global / accounts_per_group.max(1)) as super::GroupIdx,
                (global % accounts_per_group.max(1)) as super::LocalIdx,
            );
            // Sol 五审复核阻断 1 修正：adopt 买腿 purse 自信封 live 直取
            // （=旧管线 buy_order_reservation(限价, 余量, **真实累计
            // 成交额**) 的精确 escrow——含按真实累计的费用边际）。此前
            // 按零成交额式 buy_purse_limit 计算：部分成交单的种子
            // purse 偏大（如 100@990 已成交、余 100@1000：种子 100_501
            // vs 精确 100_001），空跑存档的 verified_live 期望失配 →
            // fault2220。
            let envelope = ledger
                .get(&(
                    order.owner,
                    code,
                    order.id,
                    u8::from(matches!(order.side, crate::orderbook::Side::Sell)),
                ))
                .ok_or_else(|| {
                    format!(
                        "adopt 旧簿挂单缺信封账本条目（累计费用/资源无法迁移）：owner={:?}, code={code:?}, order={:?}",
                        order.owner, order.id
                    )
                })?;
            let audit = envelope.audit();
            let purse = if order.side == crate::orderbook::Side::Buy {
                envelope.live().cash.cents()
            } else {
                0
            };
            seeds[code.0 as usize].push(super::desk::DeskRestingSeed {
                owner: (g, local),
                side: order.side,
                price: order.price.cents(),
                qty: order.qty,
                purse,
                filled_value: audit.filled_value.cents(),
                filled_qty: audit.filled_qty,
                charged_commission: audit.charged.commission.cents(),
                charged_stamp_tax: audit.charged.stamp_tax.cents(),
                charged_transfer_fee: audit.charged.transfer_fee.cents(),
                // static handover 只移交已经受理的旧单，不在下一 tick 重放 Accepted；
                // public 自然 adopt 保持既有首拍交付契约。
                accepted_delivered: static_handover,
                // static handover 保原身份；public 构造器保持既有自然序契约。
                serial: if static_handover {
                    super::group::desk_order_serial(order.id.0)
                } else {
                    let serial = adopt_serial;
                    adopt_serial += 1;
                    serial
                },
            });
        }
    }
    Ok(seeds)
}

// P2-4b 判别面前置（cfg(test)）：差分三面计数（Added/Removed/Changed）
// ——等价守卫的 fixture 前置断言数据源。
#[cfg(test)]
thread_local! {
    pub static RESTING_DELTA_FACE_COUNTS: std::cell::RefCell<Option<std::sync::Arc<std::sync::Mutex<super::type_aliases::RestingDeltaFaceCounts>>>> = const { std::cell::RefCell::new(None) };
}

/// 从实际 AccountBook 和目录派生角色能力；不证明公司方案已批准或资金已提交。
pub(crate) fn admin_treasury_bindings_from_session(
    session: &crate::GameSession,
    ids: &[crate::AccountId],
    accounts_per_group: usize,
) -> Result<Vec<super::protocol::AdminTreasuryBinding>, String> {
    if accounts_per_group == 0 || ids != session.account_roster().as_slice() {
        return Err("专户 binding 的完整账户名册或分组宽度与实际 AccountBook 不一致".into());
    }
    let mut treasury = None;
    for (index, account) in ids.iter().enumerate() {
        let actual = session
            .account(*account)
            .ok_or_else(|| format!("专户 binding 名册账户不存在：{account:?}"))?;
        if actual.kind() == crate::AccountKind::IssuerRepurchase
            && treasury.replace((index, *account)).is_some()
        {
            return Err("专户 binding 不支持多个共享 IssuerRepurchase 账户".into());
        }
    }
    let Some((index, account)) = treasury else {
        return Ok(Vec::new());
    };
    let owner = (
        super::GroupIdx::try_from(index / accounts_per_group)
            .map_err(|_| "专户 binding group 溢出")?,
        super::LocalIdx::try_from(index % accounts_per_group)
            .map_err(|_| "专户 binding local 溢出")?,
    );
    let catalog = session
        .export_setup_for_runtime()
        .stock_catalog()
        .map_err(|error| format!("专户 binding 股票目录无效：{error}"))?;
    let system = session
        .company_system()
        .ok_or_else(|| "专户 binding 缺少实际 CompanySystem".to_owned())?;
    catalog
        .iter()
        .map(|(stock, meta)| {
            let issuer = system
                .issuers()
                .issuer_of(&crate::StockCode(meta.code.clone()))
                .ok_or_else(|| format!("专户 binding 股票缺少发行人：{stock:?}"))?;
            let stock =
                super::StockIdx::try_from(stock.0).map_err(|_| "专户 binding stock 溢出")?;
            Ok(super::protocol::AdminTreasuryBinding {
                owner,
                account,
                issuer,
                stock,
            })
        })
        .collect()
}

#[cfg(test)]
mod repurchase_funds_tests;

#[cfg(all(test, libos_native))]
mod sync_input_tests;

#[cfg(all(test, libos_native))]
mod owner_cache_tests;

impl RuntimeDriver {
    /// E1 生产接线首红读面；返回真实覆盖表数量与私有输入序号。
    #[cfg(test)]
    fn pending_sync_inputs_for_test(&self) -> (usize, usize, usize, bool, u64) {
        (
            self.sync_inputs.accounts().len(),
            self.sync_inputs.beliefs().len(),
            self.sync_inputs.attentions().len(),
            self.sync_inputs.plans_pending(),
            self.sync_source_seq,
        )
    }
}

impl RuntimeDriver {
    #[cfg(all(test, libos_native))]
    fn pending_sync_values_for_test(&self) -> sync_input_tests::SyncValuesForTest {
        sync_input_tests::SyncValuesForTest {
            accounts: self
                .sync_inputs
                .accounts()
                .iter()
                .map(|(owner, row)| {
                    (
                        (owner.group, owner.local),
                        std::sync::Arc::clone(&row.value),
                    )
                })
                .collect(),
            personals: self
                .sync_inputs
                .beliefs()
                .iter()
                .map(|(owner, row)| ((owner.group, owner.local), row.value.to_snapshot()))
                .collect(),
            attentions: self
                .sync_inputs
                .attentions()
                .iter()
                .map(|(owner, row)| ((owner.group, owner.local), row.value))
                .collect(),
        }
    }
}

#[cfg(test)]
mod typed_info_delivery_tests;
