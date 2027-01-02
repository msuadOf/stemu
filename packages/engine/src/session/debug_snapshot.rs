//! 只读全市场账户调试快照 DTO 与投影实现。
//!
//! 仅用于单进程调试/观察面板读取权威 `state.accounts` 与可选信念估值区间；
//! 绝不修改任何会话状态、随机数或存档格式。

use super::{GameSession, SessionError};
use crate::account::{AccountKind, Position};
use crate::error::{ValidationFault, RUNTIME_SYNC_POLICY_VIOLATION};
use crate::strategy::{StrategyProfile, ValuationOutcome};
use crate::{AccountId, Money, StockId};
use serde::Serialize;

/// 全市场账户只读调试快照。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct MarketDebugSnapshot {
    /// 快照结构版本（当前固定为 `1`）。
    pub schema: u32,
    /// 快照对应的权威世界 tick。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    pub tick: u64,
    /// 快照对应的交易日序号（从 0 起）。
    pub day: u32,
    /// 全市场账户（按 `AccountId` 升序：含玩家与全部 NPC）。
    pub accounts: Vec<AccountDebugView>,
}

impl MarketDebugSnapshot {
    pub const SCHEMA: u32 = 1;
}

/// 单个账户的只读调试视图。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AccountDebugView {
    pub id: AccountId,
    pub kind: AccountKind,
    /// NPC 公开策略身份档案；玩家或无策略账户为 `None`。
    pub profile: Option<StrategyProfile>,
    /// 账户现金余额（权威 `Account::cash`，未扣减在途买单预留，分）。
    pub cash: Money,
    /// 持仓列表（按 `StockId` 升序；直接映射权威 `Position`）。
    pub positions: Vec<PositionDebugView>,
    /// 策略内部观察状态扩展点（后续重构分支可追加新变体）。
    pub strategy: StrategyDebugState,
}

/// 单只标的持仓的只读调试视图（严格映射 `Position` 真实字段与派生值）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PositionDebugView {
    pub code: StockId,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    pub qty: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    pub sellable: u64,
    #[serde(with = "crate::orderbook::js_safe_u64")]
    pub t1_locked: u64,
    pub cost_price: Option<Money>,
    #[serde(with = "crate::money::cents_decimal")]
    pub invested_cents: i64,
    #[serde(with = "crate::money::cents_decimal")]
    pub recovered_cents: i64,
}

impl PositionDebugView {
    fn from_position(code: StockId, pos: &Position) -> Self {
        Self {
            code,
            qty: pos.qty(),
            sellable: pos.sellable(),
            t1_locked: pos.t1_locked(),
            cost_price: pos.cost_price(),
            invested_cents: pos.invested_cents(),
            recovered_cents: pos.recovered_cents(),
        }
    }
}

/// 策略内部状态扩展点。
///
/// 未来重构分支可在不破坏现有调用方的前提下追加变体（如急卖压力、目标价区间、
/// 剩余计划量、最近决策原因等）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub enum StrategyDebugState {
    /// 当前内核或该账户未暴露可用内部状态。
    NotExposed,
    /// 账户持有的个人每股估值信念区间（仅包含 `Available` 条目）。
    Beliefs(Vec<BeliefDebugView>),
}

/// 单只标的的个人每股估值信念区间摘要。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BeliefDebugView {
    pub code: StockId,
    pub pessimistic_per_share: Money,
    pub optimistic_per_share: Money,
    pub confidence_bp: u16,
}

pub(crate) fn build_market_debug_snapshot(
    game: &GameSession,
) -> Result<MarketDebugSnapshot, SessionError> {
    game.require_healthy()?;
    // 若使用非逐拍同步策略且不处于开盘前静点，`state.accounts` 可能滞后于运行期线程。
    if !game.state.setup.runtime_sync_policy.needs_tick_flush() && !game.is_at_pre_open_boundary() {
        let policy_code = match game.state.setup.runtime_sync_policy {
            crate::RuntimeSyncPolicy::DayEnd => 1,
            crate::RuntimeSyncPolicy::OnDemand => 2,
            crate::RuntimeSyncPolicy::EveryTick => 0,
        };
        return Err(SessionError::SyncPolicyViolation(ValidationFault::new(
            RUNTIME_SYNC_POLICY_VIOLATION,
            vec![
                policy_code,
                game.tick(),
                game.runtime_publication_generation,
            ],
        )));
    }

    let mut accounts = Vec::with_capacity(game.state.accounts.len());
    for id in game.account_roster() {
        let account = game
            .account(id)
            .expect("account_roster 身份必须存在于 state.accounts");
        let positions = account
            .positions()
            .iter()
            .map(|(code, pos)| PositionDebugView::from_position(*code, pos))
            .collect();
        let profile = account.strategy().map(|strategy| strategy.profile());
        let strategy = build_strategy_debug_state(game, id);
        accounts.push(AccountDebugView {
            id,
            kind: account.kind(),
            profile,
            cash: account.cash(),
            positions,
            strategy,
        });
    }

    Ok(MarketDebugSnapshot {
        schema: MarketDebugSnapshot::SCHEMA,
        tick: game.tick(),
        day: game.day(),
        accounts,
    })
}

fn build_strategy_debug_state(game: &GameSession, id: AccountId) -> StrategyDebugState {
    let Some(participant) = game.state.belief_participants.get(&id) else {
        return StrategyDebugState::NotExposed;
    };
    let belief = participant.belief();
    let mut views = Vec::new();
    for code in belief.entry_stocks() {
        let Some(entry) = belief.entry(code) else {
            continue;
        };
        if let ValuationOutcome::Available { per_share, .. } = &entry.valuation {
            views.push(BeliefDebugView {
                code: *code,
                pessimistic_per_share: per_share.pessimistic,
                optimistic_per_share: per_share.optimistic,
                confidence_bp: entry.confidence_bp,
            });
        }
    }
    if views.is_empty() {
        StrategyDebugState::NotExposed
    } else {
        StrategyDebugState::Beliefs(views)
    }
}

/// 受控修改玩家证券账户现金余额（供调试面板注入与银证转账使用）。
///
/// 校验市场健康、逐拍同步策略、目标账户确为 `AccountKind::Player` 且目标余额非负；
/// 返回 `(old_cash, new_cash)`，调用方须同步调整资金守恒基线。
pub(crate) fn set_player_account_cash(
    game: &mut GameSession,
    account: AccountId,
    cash: Money,
) -> Result<(Money, Money), SessionError> {
    game.require_healthy()?;
    if !game.state.setup.runtime_sync_policy.needs_tick_flush() && !game.is_at_pre_open_boundary() {
        let policy_code = match game.state.setup.runtime_sync_policy {
            crate::RuntimeSyncPolicy::DayEnd => 1,
            crate::RuntimeSyncPolicy::OnDemand => 2,
            crate::RuntimeSyncPolicy::EveryTick => 0,
        };
        return Err(SessionError::SyncPolicyViolation(ValidationFault::new(
            RUNTIME_SYNC_POLICY_VIOLATION,
            vec![
                policy_code,
                game.tick(),
                game.runtime_publication_generation,
            ],
        )));
    }
    if cash.cents() < 0 {
        return Err(SessionError::InvalidSetup(ValidationFault::new(
            1091,
            vec![cash.cents().unsigned_abs()],
        )));
    }
    let Some(acct) = game.state.accounts.get_mut(&account) else {
        return Err(SessionError::UnknownPlayer(account));
    };
    if acct.kind() != AccountKind::Player {
        return Err(SessionError::NotPlayer(account));
    }
    let old_cash = acct.cash();
    acct.fixture_set_cash(cash);
    Ok((old_cash, cash))
}
