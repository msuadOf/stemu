//! 统一账户（ADR-0005 §2）：NPC 与玩家是同一种 Account，区别只在 strategy（NPC=算法、玩家=None）。
//!
//! 设计见 docs/superpowers/specs/2026-06-29-account-design.md。
//! 只做单账户账务：现金、持仓、成本价（净投入/持仓）、T+1 锁定、资金/持仓校验。
//! 不碰撮合(orderbook)/行情(market)/策略实现(strategy，仅持 trait 引用)。

use crate::config::{ConfigError, GameConfig};
use crate::money::{Money, MoneyError};
use crate::orderbook::{AccountId, Side};
pub use crate::stock::StockId;
use crate::strategy::ProductionStrategy;
mod strategy;
use std::collections::BTreeMap;
use std::sync::Arc;
pub use strategy::StoredStrategy;
use thiserror::Error;

/// 股票代码占位 newtype（待 market 模块统一；本模块不依赖 market）。
#[derive(
    Clone,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    Debug,
    serde::Serialize,
    serde::Deserialize,
    ts_rs::TS,
)]
#[ts(type = "string")]
#[serde(transparent)]
pub struct StockCode(pub String);

/// 账户种类：NPC 三类 + 玩家 + 发行人回购专户。
#[derive(Copy, Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum AccountKind {
    /// 散户 NPC。
    Retail,
    /// 机构 NPC。
    Inst,
    /// 热钱 NPC。
    Hot,
    /// 玩家（真人，strategy=None）。
    Player,
    /// 发行人回购专用账户（ADR-0038，B4b 恢复）：真实交易账户，但不是玩家
    /// 也不是 NPC 策略主体——委托由回购方案执行器产生（执行通道随 B4d 接线）；
    /// 其名册身份是 IssuerTreasury（专户股份失权，不参与分红/送转/配售）。
    IssuerRepurchase,
    /// 宽基 ETF 做市商专户：真实交易账户，隔离普通 NPC 决策通道，由做市商控制器按 IOPV 驱动双边报价与成份股对冲。
    EtfMarketMaker,
    /// 平准基金（国家队）专户：真实交易账户，隔离普通 NPC 决策通道，由非对称三态滞回控制器逆周期驱动。
    StabilizationFund,
}

/// 账户操作失败。绝不静默吞掉（铁律二），错误携带上下文。
#[derive(Debug, Error)]
pub enum AccountError {
    /// 买入资金不足：成交额+佣金 > 现金。
    #[error("insufficient cash: needed {needed:?}, have {have:?}")]
    InsufficientCash { needed: Money, have: Money },
    /// 卖出所得不足以覆盖费用，且账户现金也不足以补齐差额。
    #[error("insufficient cash to cover sell fees: needed {needed:?}, have {have:?}")]
    InsufficientCashForFees { needed: Money, have: Money },
    /// 卖出超卖：qty > 可卖持仓（持仓 − T+1锁定）。
    #[error("insufficient shares for {code:?}: needed {needed}, sellable {have}")]
    InsufficientShares {
        code: StockId,
        needed: u64,
        have: u64,
    },
    /// 卖出/查询时无持仓。
    #[error("no position for {0:?}")]
    NoPosition(StockId),
    /// 结算边界只接受正股数和正成交价。
    #[error("invalid trade: price {price:?}, qty {qty} (both must be positive)")]
    InvalidTrade { price: Money, qty: u64 },
    /// 撮合后剩余挂单不再有足额资产覆盖；整批结算必须回滚。
    #[error("reservation invariant violated: {reason}")]
    ReservationInvariant { reason: String },
    /// 透传 money 错误（溢出/非法）。
    #[error(transparent)]
    MoneyErr(#[from] MoneyError),
    /// 透传 config 错误（费用计算）。
    #[error(transparent)]
    ConfigErr(#[from] ConfigError),
}

/// session 已按委托累计成交额计算好的原子结算合计。
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct SettlementTotals {
    pub gross: Money,
    pub commission: Money,
    pub stamp_tax: Money,
    pub transfer_fee: Money,
    pub qty: u64,
}

/// 统一账户（ADR-0005 §2）：NPC 与玩家同构，区别仅在 `strategy`（NPC=算法、玩家=None）。
///
/// 权威账务状态：现金 `cash`、持仓 `positions`；可选持策略 `strategy`。
/// 账户是有身份的可变状态；未改变的已验证策略可在 tick 候选间共享只读存储。
#[derive(Clone)]
pub struct Account {
    /// 账户唯一 id（来自 orderbook.AccountId，撮合/结算跨模块统一引用）。
    id: AccountId,
    state: Arc<AccountState>,
}

/// Account 的可变状态仅在候选修改该账户时通过 COW 复制。
#[derive(Clone)]
struct AccountState {
    /// 账户种类：NPC 三类 + 玩家。
    kind: AccountKind,
    /// 现金（分）。全程 Money/i64，绝不存 f64（money 模块铁律）。
    cash: Money,
    /// 持仓表：股票代码 → Position。BTreeMap 保有序，便于聚合/快照。
    positions: BTreeMap<StockId, Position>,
    /// 策略：NPC 注入算法，玩家为 None（UI 动作直接产 Intent）。
    strategy: Option<StoredStrategy>,
}

impl Account {
    /// 身份在构造后不可变。
    pub fn id(&self) -> AccountId {
        self.id
    }

    pub fn kind(&self) -> AccountKind {
        self.state.kind
    }

    pub fn cash(&self) -> Money {
        self.state.cash
    }

    pub fn strategy(&self) -> Option<&StoredStrategy> {
        self.state.strategy.as_ref()
    }

    pub fn positions(&self) -> &BTreeMap<StockId, Position> {
        &self.state.positions
    }

    pub fn position(&self, code: &StockId) -> Option<&Position> {
        self.state.positions.get(code)
    }

    /// 仅在 save slot 完整校验后恢复账务事实；不重复校验以改变原首错顺序。
    pub(crate) fn restore_balances(&mut self, cash: Money, positions: BTreeMap<StockId, Position>) {
        let state = Arc::make_mut(&mut self.state);
        state.cash = cash;
        state.positions = positions;
    }

    /// 策略替换仍须通过 AccountBook::get_mut 使页面校验缓存失效。
    pub(crate) fn restore_strategy(&mut self, strategy: Option<StoredStrategy>) {
        Arc::make_mut(&mut self.state).strategy = strategy;
    }

    /// 现金直改（测试夹具与 runtime 驱动器回写共用；外部直改经会话
    /// `fixture_account_mut` X1 标记入口）。
    pub fn fixture_set_cash(&mut self, cash: Money) {
        Arc::make_mut(&mut self.state).cash = cash;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_kind(&mut self, kind: AccountKind) {
        Arc::make_mut(&mut self.state).kind = kind;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_strategy(&mut self, strategy: Option<StoredStrategy>) {
        self.restore_strategy(strategy);
    }

    /// 测试编排面（Sol 七审修复 3）：移除单股持仓条目（构造"从未持有"
    /// 首买形态）。
    #[cfg(test)]
    pub fn fixture_clear_position_for_test(&mut self, code: &StockId) {
        Arc::make_mut(&mut self.state).positions.remove(code);
    }

    pub fn fixture_set_positions(&mut self, positions: BTreeMap<StockId, Position>) {
        Arc::make_mut(&mut self.state).positions = positions;
    }

    #[cfg(test)]
    pub(crate) fn fixture_insert_position(&mut self, code: StockId, position: Position) {
        Arc::make_mut(&mut self.state)
            .positions
            .insert(code, position);
    }

    #[cfg(test)]
    pub(crate) fn fixture_clear_positions(&mut self) {
        Arc::make_mut(&mut self.state).positions.clear();
    }

    #[cfg(test)]
    pub(crate) fn fixture_remove_position(&mut self, code: &StockId) -> Option<Position> {
        Arc::make_mut(&mut self.state).positions.remove(code)
    }

    /// 构造：默认 `strategy=None`（玩家视角）。NPC 用 [`Self::set_strategy`] 注入。
    pub fn new(id: AccountId, kind: AccountKind, cash: Money) -> Self {
        Account {
            id,
            state: Arc::new(AccountState {
                kind,
                cash,
                positions: BTreeMap::new(),
                strategy: None,
            }),
        }
    }

    /// 注入策略（NPC 账户）。玩家不调用。
    pub fn set_strategy(&mut self, s: Box<dyn ProductionStrategy>) {
        self.restore_strategy(Some(StoredStrategy::production(s)));
    }

    pub(crate) fn clone_for_shadow(&self) -> Result<Self, crate::strategy::StrategyStateError> {
        if let Some(strategy) = &self.state.strategy {
            strategy.validate_for_shadow()?;
        }
        Ok(Self {
            id: self.id,
            state: Arc::clone(&self.state),
        })
    }

    /// 是否持有策略（NPC=true，玩家=false）。
    pub fn has_strategy(&self) -> bool {
        self.state.strategy.is_some()
    }

    /// 交易日结束后把当日买入股份转为下一交易日可卖。
    pub fn unlock_t1_positions(&mut self) {
        if !self
            .state
            .positions
            .values()
            .any(|position| position.t1_locked > 0)
        {
            return;
        }
        for position in Arc::make_mut(&mut self.state).positions.values_mut() {
            position.t1_locked = 0;
        }
    }

    /// 仅对本日所属交易所真实 open 的证券完成 T+1 解锁。
    pub(crate) fn unlock_t1_for_stocks(&mut self, stocks: &std::collections::BTreeSet<StockId>) {
        if !self
            .state
            .positions
            .iter()
            .any(|(stock, position)| stocks.contains(stock) && position.t1_locked > 0)
        {
            return;
        }
        for (stock, position) in &mut Arc::make_mut(&mut self.state).positions {
            if stocks.contains(stock) {
                position.t1_locked = 0;
            }
        }
    }

    /// 可卖股数（持仓 − T+1 锁定）；无持仓返回 0。
    pub fn sellable_qty(&self, code: &StockId) -> u64 {
        self.state
            .positions
            .get(code)
            .map(|p| p.sellable())
            .unwrap_or(0)
    }

    /// 派生只读成本价（分/股）；无持仓返回 None。
    pub fn cost_price(&self, code: &StockId) -> Option<Money> {
        self.state.positions.get(code).and_then(|p| p.cost_price())
    }

    /// 设一笔持仓：qty 股、成本价 cost_price。
    /// invested = qty × cost_price、recovered = 0、t1_locked = 0（全可卖，历史持仓）。
    /// 通用方法：新游戏随机分配 + 加载存档精确仓位 都走它。
    pub fn grant_position(
        &mut self,
        code: StockId,
        qty: u64,
        cost_price: Money,
    ) -> Result<(), AccountError> {
        let invested = cost_price.mul_shares(qty)?.cents();
        Arc::make_mut(&mut self.state).positions.insert(
            code,
            Position {
                qty,
                t1_locked: 0,
                invested_cents: invested,
                recovered_cents: 0,
            },
        );
        Ok(())
    }

    /// 一级市场 ETF 实物申购/赎回：从本账户原子扣除指定证券份额（零现金变化）。
    ///
    /// 按上交所/深交所 ETF 业务实施细则，当日买入的成份股可用于申购 ETF、当日买入的 ETF 可用于赎回，
    /// 因此校验总持仓 `qty >= deduct_qty`；扣减后维持 `t1_locked <= qty` 不变量，
    /// 并按比例返回划出的净投入成本（分），供换入标的继承账面成本。
    pub(crate) fn in_kind_deduct(
        &mut self,
        code: StockId,
        deduct_qty: u64,
    ) -> Result<i64, AccountError> {
        if deduct_qty == 0 {
            return Ok(0);
        }
        let state = Arc::make_mut(&mut self.state);
        let pos = state
            .positions
            .get_mut(&code)
            .ok_or(AccountError::NoPosition(code))?;
        if pos.qty < deduct_qty {
            return Err(AccountError::InsufficientShares {
                code,
                needed: deduct_qty,
                have: pos.qty,
            });
        }
        let net_invested = pos
            .invested_cents
            .saturating_sub(pos.recovered_cents)
            .max(0);
        let transferred_cost =
            ((net_invested as i128) * (deduct_qty as i128) / (pos.qty as i128)) as i64;
        let remain = pos.qty - deduct_qty;
        if remain == 0 {
            state.positions.remove(&code);
        } else {
            pos.qty = remain;
            pos.t1_locked = pos.t1_locked.min(remain);
            pos.invested_cents = pos.invested_cents.saturating_sub(transferred_cost);
        }
        Ok(transferred_cost)
    }

    /// 一级市场 ETF 实物申购/赎回：向本账户原子划入指定证券份额（零现金变化，按 A 股 ETF 申赎 T+0 细则当日可卖）。
    pub(crate) fn in_kind_credit(
        &mut self,
        code: StockId,
        credit_qty: u64,
        cost_cents: i64,
    ) -> Result<(), AccountError> {
        if credit_qty == 0 {
            return Ok(());
        }
        let state = Arc::make_mut(&mut self.state);
        let pos = state.positions.entry(code).or_insert(Position {
            qty: 0,
            t1_locked: 0,
            invested_cents: 0,
            recovered_cents: 0,
        });
        pos.qty = pos
            .qty
            .checked_add(credit_qty)
            .ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::PositionQtyAdd,
                operand: credit_qty as i64,
            })?;
        pos.invested_cents =
            pos.invested_cents
                .checked_add(cost_cents.max(0))
                .ok_or(MoneyError::Overflow {
                    op: crate::money::MoneyOp::InvestedCentsAdd,
                    operand: cost_cents.max(0),
                })?;
        Ok(())
    }

    /// 一级市场 ETF 涨停股现金替代：原子扣减账户现金（不透支，用于交付托管专户现金替代池）。
    pub(crate) fn in_kind_cash_debit(&mut self, cents: i64) -> Result<(), AccountError> {
        if cents <= 0 {
            return Ok(());
        }
        let state = Arc::make_mut(&mut self.state);
        if state.cash.cents() < cents {
            return Err(AccountError::InsufficientCash {
                needed: Money::from_cents(cents),
                have: state.cash,
            });
        }
        state.cash = Money::from_cents(state.cash.cents() - cents);
        Ok(())
    }

    /// 一级市场 ETF 赎回退还现金替代：原子增加账户现金（由托管专户现金替代池退回）。
    pub(crate) fn in_kind_cash_credit(&mut self, cents: i64) -> Result<(), AccountError> {
        if cents <= 0 {
            return Ok(());
        }
        let state = Arc::make_mut(&mut self.state);
        let next = state
            .cash
            .cents()
            .checked_add(cents)
            .ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::CashAdd,
                operand: cents,
            })?;
        state.cash = Money::from_cents(next);
        Ok(())
    }

    /// 买入结算：扣现金(成交额 + 佣金)、加持仓、累加 invested。
    ///
    /// - `cost = price.mul_shares(qty)`：成交额（分），透传 money 溢出错误（铁律二，绝不静默吞）。
    /// - `commission = config.commission(cost)?`：费用经 [`GameConfig`] 计算（max(费率, 下限)）。
    /// - `total = cost + commission`：现金需支付总额；`total > cash` → [`AccountError::InsufficientCash`]，
    ///   且**不修改任何状态**（无半成交、不透支）。
    /// - 持仓累加：`invested_cents += cost.cents()`（**仅成交额，佣金不计入成本价**，spec §3）、
    ///   `qty += qty`；`t1_enabled=true` 时买入股数进 `t1_locked`（T+1 当日不可卖）。
    ///
    /// 全程 `Money`/i64 整数分，无 f64；费用与成本分离（费用不进 invested）。
    pub fn apply_buy(
        &mut self,
        config: &GameConfig,
        code: StockId,
        price: Money,
        qty: u64,
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        config.validate()?;
        if qty == 0 || price.cents() <= 0 {
            return Err(AccountError::InvalidTrade { price, qty });
        }
        let cost = price.mul_shares(qty).map_err(AccountError::from)?;
        self.apply_buy_total(config, code, cost, qty, t1_enabled)
    }

    fn apply_buy_total(
        &mut self,
        config: &GameConfig,
        code: StockId,
        cost: Money,
        qty: u64,
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        let commission = config.commission(cost)?;
        let transfer_fee = config.transfer_fee(cost)?;
        self.apply_buy_settlement(
            code,
            SettlementTotals {
                gross: cost,
                commission,
                stamp_tax: Money::ZERO,
                transfer_fee,
                qty,
            },
            t1_enabled,
        )
    }

    fn apply_buy_settlement(
        &mut self,
        code: StockId,
        settlement: SettlementTotals,
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        let total = settlement
            .gross
            .add(settlement.commission)?
            .add(settlement.transfer_fee)?;
        if total > self.state.cash {
            return Err(AccountError::InsufficientCash {
                needed: total,
                have: self.state.cash,
            });
        }
        let new_cash = self.state.cash.sub(total)?;
        let current = self.state.positions.get(&code);
        let current_qty = current.map_or(0, |position| position.qty);
        let current_locked = current.map_or(0, |position| position.t1_locked);
        let current_invested = current.map_or(0, |position| position.invested_cents);
        let current_recovered = current.map_or(0, |position| position.recovered_cents);
        let new_qty = current_qty
            .checked_add(settlement.qty)
            .ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::PositionQtyAdd,
                operand: current_qty as i64,
            })?;
        let new_locked = if t1_enabled {
            current_locked
                .checked_add(settlement.qty)
                .ok_or(MoneyError::Overflow {
                    op: crate::money::MoneyOp::T1LockedAdd,
                    operand: current_locked as i64,
                })?
        } else {
            current_locked
        };
        let new_invested = current_invested
            .checked_add(settlement.gross.cents())
            .ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::InvestedCentsAdd,
                operand: current_invested,
            })?;
        let state = Arc::make_mut(&mut self.state);
        state.cash = new_cash;
        state.positions.insert(
            code,
            Position {
                qty: new_qty,
                t1_locked: new_locked,
                invested_cents: new_invested,
                recovered_cents: current_recovered,
            },
        );
        Ok(())
    }

    /// 卖出结算：校验可卖、加现金(成交额 − 佣金 − 印花税)、累加 recovered、减持仓（清仓则删除）。
    ///
    /// - `sellable = self.sellable_qty(&code)`：可卖 = 持仓 − T+1 锁定；无持仓返回 0。
    /// - `qty > sellable` → [`AccountError::InsufficientShares`]（含无持仓场景：sellable=0，
    ///   qty>0 必触发 `{have:0}`），且**不修改任何状态**（无半成交、不超卖，铁律二）。
    /// - `proceeds = price.mul_shares(qty)`：成交额（分），透传 money 溢出错误。
    /// - `commission = config.commission(proceeds)?`、`stamp = config.stamp_tax(proceeds)?`：费用经
    ///   [`GameConfig`] 计算（佣金取下限 max，印花无下限）。
    /// - `net = proceeds.sub(commission)?.sub(stamp)?`：净入账（成交额扣两项费用）。
    /// - `cash = cash.add(net)?`：现金按净额增加；recovered 只累加 **proceeds.cents()（成交额，
    ///   费用不进成本，spec §3）**；qty -= qty；qty==0 → 删除持仓（清仓，下次买入新建）。
    ///
    /// 全程 `Money`/i64 整数分，无 f64；费用与成本分离（费用不进 recovered）。
    pub fn apply_sell(
        &mut self,
        config: &GameConfig,
        code: StockId,
        price: Money,
        qty: u64,
    ) -> Result<(), AccountError> {
        config.validate()?;
        if qty == 0 || price.cents() <= 0 {
            return Err(AccountError::InvalidTrade { price, qty });
        }
        let proceeds = price.mul_shares(qty).map_err(AccountError::from)?;
        self.apply_sell_total(config, code, proceeds, qty)
    }

    fn apply_sell_total(
        &mut self,
        config: &GameConfig,
        code: StockId,
        proceeds: Money,
        qty: u64,
    ) -> Result<(), AccountError> {
        let commission = config.commission(proceeds)?;
        let stamp_tax = config.stamp_tax(proceeds)?;
        let transfer_fee = config.transfer_fee(proceeds)?;
        self.apply_sell_settlement(
            code,
            SettlementTotals {
                gross: proceeds,
                commission,
                stamp_tax,
                transfer_fee,
                qty,
            },
        )
    }

    fn apply_sell_settlement(
        &mut self,
        code: StockId,
        settlement: SettlementTotals,
    ) -> Result<(), AccountError> {
        let sellable = self.sellable_qty(&code);
        if settlement.qty > sellable {
            return Err(AccountError::InsufficientShares {
                code,
                needed: settlement.qty,
                have: sellable,
            });
        }
        let net = settlement
            .gross
            .sub(settlement.commission)?
            .sub(settlement.stamp_tax)?
            .sub(settlement.transfer_fee)?;
        let new_cash = self.state.cash.add(net)?;
        if new_cash.cents() < 0 {
            let needed = Money::ZERO.sub(net)?;
            return Err(AccountError::InsufficientCashForFees {
                needed,
                have: self.state.cash,
            });
        }
        let pos = self
            .state
            .positions
            .get(&code)
            .expect("sellable>0 => position exists");
        let new_recovered = pos
            .recovered_cents
            .checked_add(settlement.gross.cents())
            .ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::RecoveredCentsAdd,
                operand: pos.recovered_cents,
            })?;
        let new_qty = pos
            .qty
            .checked_sub(settlement.qty)
            .expect("sellable validation guarantees qty does not exceed position qty");
        let state = Arc::make_mut(&mut self.state);
        state.cash = new_cash;
        // 清仓：删除持仓（invested/recovered 归零，下次买入新建）。
        if new_qty == 0 {
            state.positions.remove(&code);
        } else {
            let pos = state
                .positions
                .get_mut(&code)
                .expect("position existed during precomputation");
            pos.qty = new_qty;
            pos.recovered_cents = new_recovered;
        }
        Ok(())
    }

    /// 应用 session 已按“委托累计成交额”算好的费用合计。
    pub(crate) fn apply_settlement(
        &mut self,
        side: Side,
        code: StockId,
        settlement: SettlementTotals,
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        if settlement.qty == 0
            || settlement.gross.cents() <= 0
            || settlement.commission.cents() < 0
            || settlement.stamp_tax.cents() < 0
            || settlement.transfer_fee.cents() < 0
        {
            return Err(AccountError::InvalidTrade {
                price: settlement.gross,
                qty: settlement.qty,
            });
        }
        match side {
            Side::Buy => self.apply_buy_settlement(code, settlement, t1_enabled),
            Side::Sell => self.apply_sell_settlement(code, settlement),
        }
    }

    /// 统一结算入口：按 `side` 分派买/卖。`t1_enabled` 仅对买入有效。
    pub fn apply_trade(
        &mut self,
        config: &GameConfig,
        side: Side,
        code: StockId,
        price: Money,
        qty: u64,
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        match side {
            Side::Buy => self.apply_buy(config, code, price, qty, t1_enabled),
            Side::Sell => self.apply_sell(config, code, price, qty),
        }
    }

    /// 原子结算同一账户、同一方向在一次撮合批次中的多个 fill。
    /// 成交额先汇总，佣金最低额只应用一次，避免成交拆分改变费用。
    pub fn apply_trade_batch(
        &mut self,
        config: &GameConfig,
        side: Side,
        code: StockId,
        fills: &[(Money, u64)],
        t1_enabled: bool,
    ) -> Result<(), AccountError> {
        config.validate()?;
        if fills.is_empty() {
            return Err(AccountError::InvalidTrade {
                price: Money::ZERO,
                qty: 0,
            });
        }
        let mut total = Money::ZERO;
        let mut total_qty = 0_u64;
        for (price, qty) in fills {
            if *qty == 0 || price.cents() <= 0 {
                return Err(AccountError::InvalidTrade {
                    price: *price,
                    qty: *qty,
                });
            }
            total = total.add(price.mul_shares(*qty)?)?;
            total_qty = total_qty.checked_add(*qty).ok_or(MoneyError::Overflow {
                op: crate::money::MoneyOp::TradeBatchQtyAdd,
                operand: total_qty as i64,
            })?;
        }
        match side {
            Side::Buy => self.apply_buy_total(config, code, total, total_qty, t1_enabled),
            Side::Sell => self.apply_sell_total(config, code, total, total_qty),
        }
    }

    /// 持仓市值 = 现价 × 总持仓(qty)。无持仓返回 None。
    pub fn market_value(&self, code: &StockId, price: Money) -> Result<Option<Money>, MoneyError> {
        self.state
            .positions
            .get(code)
            .map(|position| price.mul_shares(position.qty))
            .transpose()
    }

    /// 未实现盈亏 = (现价 − 成本价) × 总持仓。无持仓返回 None。
    pub fn unrealized_pnl(
        &self,
        code: &StockId,
        price: Money,
    ) -> Result<Option<Money>, MoneyError> {
        let Some(position) = self.state.positions.get(code) else {
            return Ok(None);
        };
        let Some(cost) = position.cost_price() else {
            return Ok(None);
        };
        let per_share = price.sub(cost)?;
        Ok(Some(per_share.mul_shares(position.qty)?))
    }
}

/// 单只股票的持仓。权威状态全整数分（invested/recovered 累加器），无 f64。
///
/// 成本价 = (invested − recovered) / qty（净投入/持仓模型，ADR-0005/spec §2）：
/// 卖出收回超过投入时分子为负 → 成本价为负（允许，反映已实现盈利超过成本）。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Position {
    /// 总持仓股数（含 t1_locked）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    qty: u64,
    /// 当日买入锁定（T+1 日终解锁；T+0 时始终 0）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    t1_locked: u64,
    /// 总买入成交额（分）。仅成交额，不含费用。
    #[serde(with = "crate::money::cents_decimal")]
    invested_cents: i64,
    /// 总卖出成交额（分）。仅成交额，不含费用。
    #[serde(with = "crate::money::cents_decimal")]
    recovered_cents: i64,
}

impl Position {
    /// 重建不可变账务事实。合法性由完整 save slot 校验统一判定，serde 接受集保持原样。
    pub fn from_restored_parts(
        qty: u64,
        t1_locked: u64,
        invested_cents: i64,
        recovered_cents: i64,
    ) -> Self {
        Self {
            qty,
            t1_locked,
            invested_cents,
            recovered_cents,
        }
    }

    pub fn qty(&self) -> u64 {
        self.qty
    }
    pub fn t1_locked(&self) -> u64 {
        self.t1_locked
    }
    pub fn invested_cents(&self) -> i64 {
        self.invested_cents
    }
    pub fn recovered_cents(&self) -> i64 {
        self.recovered_cents
    }

    /// 可卖股数 = 总持仓 − T+1 锁定。
    pub fn sellable(&self) -> u64 {
        self.qty
            .checked_sub(self.t1_locked)
            .expect("Position invariant violated: t1_locked exceeds qty")
    }

    /// 派生只读成本价（分/股）= (invested − recovered) / qty。
    /// qty == 0 → None。用纯整数银行家舍入（half-to-even），绝不引入 f64。
    pub fn cost_price(&self) -> Option<Money> {
        if self.qty == 0 {
            return None;
        }
        let n = self
            .invested_cents
            .checked_sub(self.recovered_cents)
            .expect("Position invariant violated: net invested cents overflowed i64");
        let c = round_half_to_even_i64(n, self.qty);
        Some(Money::from_cents(c))
    }
}

/// 纯整数银行家舍入（round-half-to-even）的 n / d，支持负分子。
/// 用 i128 的 div_euclidean/rem_euclidean 保证负数对称且大股数分母不溢出；半值（2*rem == d）时取偶数商。
fn round_half_to_even_i64(n: i64, d: u64) -> i64 {
    let n128 = i128::from(n);
    let d128 = i128::from(d);
    let floor = n128.div_euclid(d128); // 向下取整商（负数也正确）
    let rem = n128.rem_euclid(d128); // 非负余数 [0, d)
    let rounded = match (2 * rem).cmp(&d128) {
        std::cmp::Ordering::Less => floor,
        std::cmp::Ordering::Greater => floor + 1,
        std::cmp::Ordering::Equal => {
            // 恰好半：取偶数。floor 与 floor+1 二选一，谁偶取谁。
            if floor % 2 == 0 {
                floor
            } else {
                floor + 1
            }
        }
    };
    rounded as i64
}

#[cfg(test)]
mod shadow_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn quiet_shadow_shares_account_until_its_own_state_changes() {
        let code = StockId(0);
        let mut authority =
            Account::new(AccountId(1), AccountKind::Player, Money::from_cents(1_000));
        authority
            .grant_position(code, 100, Money::from_cents(10))
            .unwrap();
        let mut shadow = authority.clone_for_shadow().unwrap();
        assert!(Arc::ptr_eq(&authority.state, &shadow.state));
        shadow.unlock_t1_positions();
        assert!(Arc::ptr_eq(&authority.state, &shadow.state));

        shadow.fixture_set_cash(Money::from_cents(900));
        shadow
            .grant_position(code, 200, Money::from_cents(20))
            .unwrap();
        assert!(!Arc::ptr_eq(&authority.state, &shadow.state));
        assert_eq!(authority.cash(), Money::from_cents(1_000));
        assert_eq!(authority.positions()[&code].qty(), 100);
        assert_eq!(shadow.positions()[&code].qty(), 200);
    }

    #[test]
    fn restored_balances_and_t1_unlock_leave_shared_authority_unchanged() {
        let code = StockId(0);
        let mut authority =
            Account::new(AccountId(1), AccountKind::Player, Money::from_cents(1_000));
        authority
            .grant_position(code, 100, Money::from_cents(10))
            .unwrap();
        let mut shadow = authority.clone_for_shadow().unwrap();
        shadow.restore_balances(
            Money::from_cents(900),
            BTreeMap::from([(code, Position::from_restored_parts(200, 100, 2_000, 3_000))]),
        );
        assert!(!Arc::ptr_eq(&authority.state, &shadow.state));
        assert_eq!(authority.cash(), Money::from_cents(1_000));
        assert_eq!(authority.sellable_qty(&code), 100);
        assert_eq!(shadow.sellable_qty(&code), 100);
        assert_eq!(shadow.cost_price(&code), Some(Money::from_cents(-5)));
        shadow.unlock_t1_positions();
        assert_eq!(shadow.sellable_qty(&code), 200);
        assert_eq!(authority.positions()[&code].qty(), 100);
    }

    #[test]
    fn failed_settlement_does_not_copy_or_mutate_shared_account() {
        let authority = Account::new(AccountId(1), AccountKind::Player, Money::from_cents(1));
        let mut shadow = authority.clone_for_shadow().unwrap();
        let error = shadow
            .apply_settlement(
                Side::Buy,
                StockId(0),
                SettlementTotals {
                    gross: Money::from_cents(100),
                    qty: 1,
                    ..SettlementTotals::default()
                },
                true,
            )
            .unwrap_err();
        assert!(matches!(error, AccountError::InsufficientCash { .. }));
        assert!(Arc::ptr_eq(&authority.state, &shadow.state));
        assert_eq!(shadow.cash(), Money::from_cents(1));
        assert!(shadow.positions().is_empty());
    }

    #[test]
    fn account_and_position_support_quantities_above_u32_max() {
        let five_billion: u64 = 5_000_000_000;
        let code = StockId(0);
        let cfg = GameConfig::proposed_defaults();
        let mut acc = Account::new(
            AccountId(7),
            AccountKind::Player,
            Money::from_cents(1_000_000_000_000_000),
        );
        acc.apply_buy(&cfg, code, Money::from_cents(100), five_billion, true)
            .expect("超 u32::MAX 股买入应成功结算");
        let pos = acc.position(&code).unwrap();
        assert_eq!(pos.qty(), five_billion);
        assert_eq!(pos.t1_locked(), five_billion);
        assert_eq!(pos.sellable(), 0);
        assert_eq!(pos.cost_price(), Some(Money::from_cents(100)));

        // JSON 往返保持完整 64 位精度
        let json = serde_json::to_string(pos).unwrap();
        let restored: Position = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.qty(), five_billion);
        assert_eq!(restored.cost_price(), Some(Money::from_cents(100)));

        acc.unlock_t1_positions();
        assert_eq!(acc.sellable_qty(&code), five_billion);
        acc.apply_sell(&cfg, code, Money::from_cents(110), 1_000_000_000)
            .expect("部分卖出 10 亿股应成功结算");
        assert_eq!(acc.position(&code).unwrap().qty(), 4_000_000_000);
    }
}
