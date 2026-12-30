use super::{PlayerWorkingOrder, ProtocolError, TickBatch, TickFrame};
use crate::session::StepFatal;
use crate::{AccountId, AccountSnap, GameSession, Side, TradingPhase};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct PlayerOrderDelta {
    pub reset: bool,
    pub upserts: Vec<PlayerWorkingOrder>,
    #[serde(with = "safe_order_ids")]
    #[ts(type = "Array<number>")]
    pub removed: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RuntimeDelta {
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub seq_from: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub seq_to: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub tick: u64,
    pub day: u32,
    pub phase: TradingPhase,
    pub mirror_origin: crate::RuntimeMirrorOrigin,
    pub accounts: BTreeMap<AccountId, AccountSnap>,
    pub working_orders: PlayerOrderDelta,
}

#[derive(Clone)]
pub struct PublicRuntimeState {
    pub(super) processed_inputs: crate::session::ProcessedInputs,
    tick: u64,
    seq: u64,
    day: u32,
    phase: TradingPhase,
    mirror_origin: crate::RuntimeMirrorOrigin,
    accounts: Arc<BTreeMap<AccountId, AccountSnap>>,
    working_orders: Arc<BTreeMap<u64, PlayerWorkingOrder>>,
}

/// 同进程本地席位的已提交批次。公开行情与事件仍是按提交顺序排列的原帧。
#[derive(Debug)]
pub struct NativeTickBatch {
    pub frames: Vec<Arc<TickFrame>>,
    pub runtime: PlayerRuntime,
}

/// 本地席位的只读视图。底层可以共享多个成员的冻结数据，只允许访问本人的账户及订单。
#[derive(Clone)]
pub struct PlayerRuntime(PublicRuntimeState);

impl PlayerRuntime {
    pub fn processed_inputs(&self) -> &crate::session::ProcessedInputs {
        &self.0.processed_inputs
    }

    pub fn account(&self) -> &AccountSnap {
        // public_runtime_from_parts 已验证本地席位存在，外部无法构造或替换账户表。
        &self.0.accounts[&AccountId(0)]
    }

    pub fn working_orders(&self) -> &BTreeMap<u64, PlayerWorkingOrder> {
        &self.0.working_orders
    }

    pub fn tick(&self) -> u64 {
        self.0.tick
    }
    pub fn seq(&self) -> u64 {
        self.0.seq
    }
    pub fn day(&self) -> u32 {
        self.0.day
    }
    pub fn phase(&self) -> TradingPhase {
        self.0.phase
    }
    pub fn mirror_origin(&self) -> crate::RuntimeMirrorOrigin {
        self.0.mirror_origin
    }
}

impl std::fmt::Debug for PlayerRuntime {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("PlayerRuntime")
            .field("tick", &self.tick())
            .field("seq", &self.seq())
            .field("day", &self.day())
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
impl PublicRuntimeState {
    pub(in crate::session) fn test_projection(&self) -> serde_json::Value {
        serde_json::to_value((
            self.tick,
            self.seq,
            self.day,
            self.phase,
            self.mirror_origin,
            &self.accounts,
            &self.working_orders,
        ))
        .unwrap()
    }

    pub(in crate::session) fn test_shares_storage_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.accounts, &other.accounts)
            && Arc::ptr_eq(&self.working_orders, &other.working_orders)
    }
}

impl RuntimeDelta {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.seq_to < self.seq_from
            || validate_mirror_origin(&self.mirror_origin, self.tick).is_err()
        {
            return Err(ProtocolError::RuntimeDeltaMismatch);
        }
        validate_accounts(&self.accounts)?;
        let mut ids = BTreeSet::new();
        for order in &self.working_orders.upserts {
            validate_order(order)?;
            if !ids.insert(order.id) {
                return Err(ProtocolError::RuntimeDeltaMismatch);
            }
        }
        if self.working_orders.reset && !self.working_orders.removed.is_empty() {
            return Err(ProtocolError::RuntimeDeltaMismatch);
        }
        for id in &self.working_orders.removed {
            if !ids.insert(*id) {
                return Err(ProtocolError::RuntimeDeltaMismatch);
            }
        }
        Ok(())
    }
}

fn validate_mirror_origin(
    origin: &crate::RuntimeMirrorOrigin,
    runtime_tick: u64,
) -> Result<(), ProtocolError> {
    origin
        .validate()
        .map_err(|_| ProtocolError::RuntimeDeltaMismatch)?;
    if origin.source_tick > runtime_tick {
        return Err(ProtocolError::RuntimeDeltaMismatch);
    }
    Ok(())
}

fn origin_is_not_older(
    current: &crate::RuntimeMirrorOrigin,
    previous: &crate::RuntimeMirrorOrigin,
) -> bool {
    (current.authority_epoch, current.install_sequence)
        >= (previous.authority_epoch, previous.install_sequence)
}

fn validate_accounts(accounts: &BTreeMap<AccountId, AccountSnap>) -> Result<(), ProtocolError> {
    // B3 远程登录：发布账户集为经济成员（多成员合法——18725d07 同形；
    // std-thread 单人期加的"仅账户 0"限制随成员面移除，数值不变量校验
    // 保留）。
    for account in accounts.values() {
        if account.cash.cents() < 0
            || account.reserved_cash.cents() < 0
            || account.reserved_cash > account.cash
            || account.positions.values().any(|position| {
                position.t1_locked > position.qty
                    || position.invested_cents < 0
                    || position.recovered_cents < 0
            })
            || account.reserved_sell_qty.iter().any(|(code, reserved)| {
                account.positions.get(code).is_none_or(|position| {
                    *reserved > position.qty.saturating_sub(position.t1_locked)
                })
            })
        {
            return Err(ProtocolError::RuntimeDeltaMismatch);
        }
    }
    Ok(())
}

fn validate_order(order: &PlayerWorkingOrder) -> Result<(), ProtocolError> {
    let frozen = match order.side {
        Side::Buy => super::player_orders::FrozenAsset::Cash,
        Side::Sell => super::player_orders::FrozenAsset::Shares,
    };
    if order.price.cents() <= 0 || order.remaining_qty == 0 || order.frozen != frozen {
        return Err(ProtocolError::RuntimeDeltaMismatch);
    }
    Ok(())
}

fn same_account(left: &AccountSnap, right: &AccountSnap) -> bool {
    left.cash == right.cash
        && left.reserved_cash == right.reserved_cash
        && left.reserved_sell_qty == right.reserved_sell_qty
        && left.positions.len() == right.positions.len()
        && left.positions.iter().all(|(code, position)| {
            right.positions.get(code).is_some_and(|other| {
                position.qty == other.qty
                    && position.t1_locked == other.t1_locked
                    && position.invested_cents == other.invested_cents
                    && position.recovered_cents == other.recovered_cents
            })
        })
}

fn same_order(left: &PlayerWorkingOrder, right: &PlayerWorkingOrder) -> bool {
    left.id == right.id
        && left.code == right.code
        && left.side == right.side
        && left.price == right.price
        && left.remaining_qty == right.remaining_qty
        && left.venue == right.venue
        && left.frozen == right.frozen
}

fn fatal(error: ProtocolError) -> StepFatal {
    StepFatal::InvariantViolation {
        location: "public runtime delta publication".into(),
        description: error.to_string(),
    }
}

impl GameSession {
    pub fn public_runtime_state(&self) -> Result<PublicRuntimeState, StepFatal> {
        self.require_healthy()?;
        let snapshot = self.runtime_snapshot();
        self.public_runtime_from_snapshot(&snapshot)
    }

    /// 从调用方已捕获的快照构造 public runtime；precommit 投影与 frame 共用同一份
    /// 冻结 candidate 快照，不再对 live authority 二次读取（#4 冻结接口形状）。
    pub(in crate::session) fn public_runtime_from_snapshot(
        &self,
        snapshot: &crate::Snapshot,
    ) -> Result<PublicRuntimeState, StepFatal> {
        self.require_healthy()?;
        Self::public_runtime_from_parts(
            snapshot.tick,
            snapshot.seq,
            snapshot.day,
            snapshot.phase,
            snapshot.mirror_origin,
            snapshot.accounts.clone(),
            self.player_working_orders(),
        )
    }

    pub(in crate::session) fn public_runtime_from_prepared(
        snapshot: &mut crate::Snapshot,
        orders: Vec<super::PlayerWorkingOrder>,
    ) -> Result<PublicRuntimeState, StepFatal> {
        Self::public_runtime_from_parts(
            snapshot.tick,
            snapshot.seq,
            snapshot.day,
            snapshot.phase,
            snapshot.mirror_origin,
            std::mem::take(&mut snapshot.accounts),
            orders,
        )
    }

    fn public_runtime_from_parts(
        tick: u64,
        seq: u64,
        day: u32,
        phase: crate::TradingPhase,
        mirror_origin: crate::RuntimeMirrorOrigin,
        accounts: BTreeMap<AccountId, crate::AccountSnap>,
        orders: Vec<super::PlayerWorkingOrder>,
    ) -> Result<PublicRuntimeState, StepFatal> {
        validate_accounts(&accounts).map_err(fatal)?;
        validate_mirror_origin(&mirror_origin, tick).map_err(fatal)?;
        if !accounts.contains_key(&AccountId(0)) {
            return Err(fatal(ProtocolError::RuntimeDeltaMismatch));
        }
        let mut working_orders = BTreeMap::new();
        for order in orders {
            validate_order(&order).map_err(fatal)?;
            if working_orders.insert(order.id, order).is_some() {
                return Err(fatal(ProtocolError::RuntimeDeltaMismatch));
            }
        }
        Ok(PublicRuntimeState {
            processed_inputs: Default::default(),
            tick,
            seq,
            day,
            phase,
            mirror_origin,
            accounts: Arc::new(accounts),
            working_orders: Arc::new(working_orders),
        })
    }

    pub fn tick_batch_delta(
        &self,
        frames: Vec<Arc<TickFrame>>,
        previous: Option<&PublicRuntimeState>,
    ) -> Result<(TickBatch, PublicRuntimeState), StepFatal> {
        let current = self.public_runtime_state()?;
        let batch = current.tick_batch_delta(frames, previous)?;
        Ok((batch, current))
    }
}

impl PublicRuntimeState {
    pub(super) fn player_view(&self) -> PlayerRuntime {
        PlayerRuntime(self.clone())
    }

    fn validate_predecessor(
        &self,
        frames: &[Arc<TickFrame>],
        previous: Option<&Self>,
    ) -> Result<(), StepFatal> {
        let first = frames
            .first()
            .ok_or_else(|| fatal(ProtocolError::EmptyBatch))?;
        if previous.is_some_and(|before| {
            before.seq != first.seq_from
                || before.tick.checked_add(1) != Some(first.tick)
                || !origin_is_not_older(&self.mirror_origin, &before.mirror_origin)
        }) {
            return Err(fatal(ProtocolError::RuntimeDeltaMismatch));
        }
        Ok(())
    }

    /// 原生调用只共享冻结的公开版本。账户与订单的数值约束在构造版本时已经校验。
    pub(super) fn native_batch(
        &self,
        frames: Vec<Arc<TickFrame>>,
        previous: Option<&Self>,
    ) -> Result<NativeTickBatch, StepFatal> {
        self.validate_predecessor(&frames, previous)?;
        let (_, _, last) =
            super::validate_frame_refs(frames.iter().map(Arc::as_ref)).map_err(fatal)?;
        if self.tick != last.tick || self.seq != last.seq_to {
            return Err(fatal(ProtocolError::RuntimeDeltaMismatch));
        }
        Ok(NativeTickBatch {
            frames,
            runtime: self.player_view(),
        })
    }

    /// 发布只使用 precommit 时冻结的 runtime，不重读 live GameSession。
    pub fn tick_batch_delta(
        &self,
        frames: Vec<Arc<TickFrame>>,
        previous: Option<&PublicRuntimeState>,
    ) -> Result<TickBatch, StepFatal> {
        self.validate_predecessor(&frames, previous)?;
        let first = &frames[0];
        let current = self;
        let accounts = current
            .accounts
            .iter()
            .filter(|(id, account)| {
                previous.is_none_or(|before| {
                    before
                        .accounts
                        .get(*id)
                        .is_none_or(|other| !same_account(account, other))
                })
            })
            .map(|(id, account)| (*id, account.clone()))
            .collect();
        let upserts = current
            .working_orders
            .iter()
            .filter(|(id, order)| {
                previous.is_none_or(|before| {
                    before
                        .working_orders
                        .get(*id)
                        .is_none_or(|other| !same_order(order, other))
                })
            })
            .map(|(_, order)| order.clone())
            .collect();
        let removed = match previous {
            Some(before) => before
                .working_orders
                .keys()
                .filter(|id| !current.working_orders.contains_key(*id))
                .copied()
                .collect(),
            None => Vec::new(),
        };
        let batch = TickBatch {
            runtime_snapshot: None,
            runtime_delta: Some(RuntimeDelta {
                seq_from: first.seq_from,
                seq_to: current.seq,
                tick: current.tick,
                day: current.day,
                phase: current.phase,
                mirror_origin: current.mirror_origin,
                accounts,
                working_orders: PlayerOrderDelta {
                    reset: previous.is_none(),
                    upserts,
                    removed,
                },
            }),
            frames,
        };
        batch.validate().map_err(fatal)?;
        Ok(batch)
    }
}

mod safe_order_ids {
    use serde::{Deserialize, Serialize};

    const MAX: u64 = 9_007_199_254_740_991;

    pub fn serialize<S: serde::Serializer>(ids: &[u64], serializer: S) -> Result<S::Ok, S::Error> {
        if ids.iter().any(|id| *id > MAX) {
            return Err(serde::ser::Error::custom(
                "removed order ID exceeds JavaScript safe range",
            ));
        }
        ids.serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u64>, D::Error> {
        let ids = Vec::<u64>::deserialize(deserializer)?;
        if ids.iter().any(|id| *id > MAX) {
            return Err(serde::de::Error::custom(
                "removed order ID exceeds JavaScript safe range",
            ));
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod mirror_origin_tests {
    use super::{origin_is_not_older, validate_mirror_origin};
    use crate::{RuntimeMirrorDayEndStage, RuntimeMirrorOrigin, TradingPhase};

    fn origin(
        authority_epoch: u64,
        install_sequence: u64,
        source_tick: u64,
    ) -> RuntimeMirrorOrigin {
        RuntimeMirrorOrigin {
            authority_epoch,
            install_sequence,
            source_tick,
            source_generation: 0,
            day_end_stage: RuntimeMirrorDayEndStage::Tick,
            non_tick_revision: 0,
            mirror_phase: TradingPhase::Continuous,
        }
    }

    #[test]
    fn runtime_origin_must_be_valid_and_not_ahead_of_runtime_tick() {
        assert!(validate_mirror_origin(&origin(1, 2, 3), 3).is_ok());
        assert!(validate_mirror_origin(&origin(1, 2, 4), 3).is_err());
        assert!(validate_mirror_origin(
            &origin(1, 2, crate::orderbook::js_safe_u64::MAX + 1),
            crate::orderbook::js_safe_u64::MAX + 1,
        )
        .is_err());
    }

    #[test]
    fn public_runtime_origin_freshness_is_monotone_by_epoch_then_install() {
        assert!(origin_is_not_older(&origin(1, 5, 8), &origin(1, 4, 9)));
        assert!(!origin_is_not_older(&origin(1, 4, 9), &origin(1, 5, 8)));
        assert!(origin_is_not_older(&origin(2, 1, 0), &origin(1, 99, 20)));
        assert!(!origin_is_not_older(&origin(1, 99, 20), &origin(2, 1, 0)));
    }
}

#[cfg(test)]
mod native_tests;
