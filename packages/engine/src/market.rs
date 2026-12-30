//! 单只股票的市场状态层（ADR-0005 §3）：包装 OrderBook + 价格/涨跌停边界。
//!
//! 设计见 docs/superpowers/specs/2026-06-29-market-design.md。
//! 只做单股状态：涨跌停拒单、last_price 记录、日终重置。
//! 不碰 account 结算、不碰全 tick 编排（session/simulator）。

use crate::account::StockId;
use crate::money::{Money, MoneyError};
use crate::orderbook::{
    AccountId, MatchResult, Order, OrderBook, OrderBookDelta, OrderError, OrderId, Side,
};
use crate::strategy::LimitPrice;
use std::collections::BTreeMap;
use thiserror::Error;

pub(crate) type MarketDepth = (Vec<(Money, u64)>, Vec<(Money, u64)>);

/// market 操作失败。绝不静默吞掉（铁律二）。
#[derive(Debug, Error)]
pub enum MarketError {
    /// 下单价超出涨跌停范围 [down_stop, up_stop]。
    #[error("limit exceeded for {code:?}: price {price:?} not in [{down:?}, {up:?}]")]
    LimitExceeded {
        code: StockId,
        price: Money,
        down: Money,
        up: Money,
    },
    /// 透传 orderbook 错误（非法价格/数量/tick）。
    #[error(transparent)]
    OrderBook(#[from] OrderError),
    /// 透传 money 错误（涨跌停价/apply_rate 溢出）。
    #[error(transparent)]
    Money(#[from] MoneyError),
    /// 市场构造参数非法（limit_pct 不在 (0,1)、initial_price 非正等）。
    #[error("invalid market params: {reason}")]
    InvalidParams { reason: String },
    /// 权威价格状态必须为正，否则无法计算交易边界。
    #[error("invalid price state: {field}={value:?} (must be positive)")]
    InvalidPriceState { field: &'static str, value: Money },
}

/// 单只证券的日价格闭区间。无需建立订单簿即可在同一报价版本上复用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DailyPriceLimits {
    lower: Money,
    upper: Money,
}

impl DailyPriceLimits {
    /// 按市场的昨收、涨跌幅比例和最小价位推导边界，含至少移动一档的处理。
    pub fn new(last_close: Money, limit_pct: f64, tick: Money) -> Result<Self, MarketError> {
        let bps = Market::limit_bps(limit_pct)?;
        if tick <= Money::ZERO {
            return Err(OrderError::InvalidTick { tick }.into());
        }
        Ok(Self {
            lower: Market::price_bound(last_close, tick, 10_000 - bps, false)?,
            upper: Market::price_bound(last_close, tick, 10_000 + bps, true)?,
        })
    }

    /// 使用调用方已取得的闭区间进行预算。这里只校验区间，不改写市场的涨跌停。
    pub fn from_bounds(lower: Money, upper: Money) -> Result<Self, MarketError> {
        if lower <= Money::ZERO || lower > upper {
            return Err(MarketError::InvalidParams {
                reason: format!("日价格区间非法，下限 {lower:?}，上限 {upper:?}"),
            });
        }
        Ok(Self { lower, upper })
    }

    pub fn lower(self) -> Money {
        self.lower
    }

    pub fn upper(self) -> Money {
        self.upper
    }
}

/// 单只股票的市场状态。
///
/// 包装 [`OrderBook`]，叠加涨跌停边界与最新价/昨收价记录。价格全程
/// [`Money`]（i64 分），绝不存 f64（money 模块铁律）；`limit_pct` 仅在
/// 构造期转换为整数基点，非权威价格状态。
///
/// 非显式派生 `Debug`：内部 `OrderBook` 已实现 `Debug`，编译器可自动派生；
/// 此处保持裸结构体以匹配既有模块风格，需要时上层按只读访问器取值。
#[derive(Clone, Debug)]
pub struct Market {
    /// 股票代码。
    code: StockId,
    /// 委托其撮合的订单簿。
    book: OrderBook,
    /// 最新成交价（成交驱动更新；首日 = initial_price）。
    last_price: Money,
    /// 昨日收盘价（涨跌停基准；日终重置为 last_price）。
    last_close: Money,
    /// 涨跌停比例（基点，10%=1000），避免边界价格使用浮点运算。
    limit_bps: u32,
    /// 申报价格最小变动单位。
    tick: Money,
    /// 进入 Auction 时已经受理的下一 seq 截点；不保存第二份订单或可变盘口。
    /// Closing 的公开连续余单取 seq < 截点，Opening 由 PhasePolicy 隐藏全部未清算单。
    auction_public_cutoff_sequence: u64,
}

/// The changed part of one stock book after a tick-private worker round.
/// Order identities locate rows; they do not assign trading priority.
#[derive(Clone, Debug)]
pub(crate) struct MarketDelta {
    code: StockId,
    before_last_price: Money,
    after_last_price: Money,
    last_close: Money,
    book: OrderBookDelta,
}

/// 涨跌停/价格笼子边界价的整数推导核心（单位：分）。
///
/// 语义与 [`Market`] 的 `price_bound` 完全一致，提取为共享纯函数供两处复用：
/// （1）涨跌停推导参考；（2）公司行为偏好封顶的跌停链迭代
/// （`company::simple::preferences`：闭式线性下界在低价域被证伪，跌停敞口
/// 余量必须按本核心逐日迭代推导）。
/// 推导：`reference × ratio_bps / 10000` 按正数四舍五入（half-up）取至最小
/// 价位；**涨/跌幅度不足一个价位（舍入结果未离开昨收）时强制至少移动一个
/// 价位**；最低不低于一个价位。
/// 返回 `None` 表示输入非法（reference/tick 非正）或推导溢出，由调用方
/// 显式映射为既有错误（铁律二：不静默吞错）。
pub(crate) fn price_bound_cents(
    reference_cents: i64,
    ratio_bps: u32,
    tick_cents: i64,
    upward: bool,
) -> Option<i64> {
    if reference_cents <= 0 || tick_cents <= 0 {
        return None;
    }
    let denominator = i128::from(10_000_u32) * i128::from(tick_cents);
    let numerator = i128::from(reference_cents) * i128::from(ratio_bps);
    let rounded_ticks = (numerator + denominator / 2) / denominator;
    let rounded_cents = i64::try_from(rounded_ticks.checked_mul(i128::from(tick_cents))?).ok()?;
    let mut bound = rounded_cents.max(tick_cents);
    if upward && bound <= reference_cents {
        bound = reference_cents.checked_add(tick_cents)?;
    } else if !upward && bound >= reference_cents {
        bound = (reference_cents - tick_cents).max(tick_cents);
    }
    Some(bound)
}

/// 在安装除权参考价前检查次日涨跌停和双向价格笼子的可计算性。
pub(crate) fn validate_ex_reference_cents(
    reference: i64,
    tick: i64,
    limit_bps: u32,
) -> Result<(), &'static str> {
    let upper = 10_000_u32.checked_add(limit_bps).ok_or("涨跌停比例溢出")?;
    let lower = 10_000_u32.checked_sub(limit_bps).ok_or("涨跌停比例非法")?;
    for (ratio, upward) in [
        (upper, true),
        (lower, false),
        (10_200, true),
        (9_800, false),
    ] {
        price_bound_cents(reference, ratio, tick, upward).ok_or("除权价格边界非法或溢出")?;
    }
    reference.checked_add(10).ok_or("除权价格笼子上界溢出")?;
    Ok(())
}

impl Market {
    pub(crate) fn hash_projection(&self) -> impl serde::Serialize + '_ {
        (
            &self.code,
            self.last_price,
            self.last_close,
            self.limit_bps,
            self.tick,
            self.auction_public_cutoff_sequence,
            self.book.hash_projection(),
        )
    }
    /// 构造。校验 `limit_pct`∈(0,1)、`initial_price`>0。
    /// `last_close = last_price = initial_price`（首日无昨收，以开盘价为准）。
    ///
    /// 防御式（铁律二）：任一参数非法 → 显式 [`MarketError::InvalidParams`]，
    /// 绝不静默 clamp 到默认值。tick 非法透传 [`OrderBook::new`] 的
    /// [`MarketError::OrderBook`]。
    pub fn new(
        code: StockId,
        initial_price: Money,
        limit_pct: f64,
        tick: Money,
    ) -> Result<Market, MarketError> {
        let limit_bps = Self::limit_bps(limit_pct)?;
        if initial_price.cents() <= 0 {
            return Err(MarketError::InvalidParams {
                reason: format!("initial_price {:?} must be > 0", initial_price),
            });
        }
        let book = OrderBook::new(tick)?;
        Ok(Market {
            code,
            book,
            last_price: initial_price,
            last_close: initial_price,
            limit_bps,
            tick,
            auction_public_cutoff_sequence: 0,
        })
    }

    fn limit_bps(limit_pct: f64) -> Result<u32, MarketError> {
        if !(limit_pct > 0.0 && limit_pct < 1.0) {
            return Err(MarketError::InvalidParams {
                reason: format!("limit_pct {limit_pct} not in (0,1)"),
            });
        }
        let scaled_limit = limit_pct * 10_000.0;
        let rounded_limit = scaled_limit.round();
        if (scaled_limit - rounded_limit).abs() > 1e-9 {
            return Err(MarketError::InvalidParams {
                reason: format!("limit_pct {limit_pct} must be an exact basis-point rate"),
            });
        }
        Ok(rounded_limit as u32)
    }

    /// 涨停价：昨收按涨幅计算后以正数四舍五入取至最小价位；不足一价位时至少上移一档。
    pub fn up_stop(&self) -> Result<Money, MarketError> {
        Self::price_bound(self.last_close, self.tick, 10_000 + self.limit_bps, true)
    }

    /// 跌停价：昨收按跌幅计算后以正数四舍五入取至最小价位；最低不小于一个价位。
    pub fn down_stop(&self) -> Result<Money, MarketError> {
        Self::price_bound(self.last_close, self.tick, 10_000 - self.limit_bps, false)
    }

    /// 连续竞价限价申报的基准价。
    ///
    /// 依据上交所《交易规则（2026 年修订）》3.3.14：买入依次取卖一、买一、最新成交、
    /// 前收；卖出依次取买一、卖一、最新成交、前收。本模型的 `last_price` 在当日无成交时
    /// 等于前收，因此覆盖最后两级回退。规则原文：
    /// <https://www.sse.com.cn/lawandrules/sselawsrules2025/trade/universal/c/c_20260331_10808286.shtml>
    pub fn continuous_limit_reference(&self, side: Side) -> Money {
        match side {
            Side::Buy => self.best_ask().or_else(|| self.best_bid()),
            Side::Sell => self.best_bid().or_else(|| self.best_ask()),
        }
        .unwrap_or(self.last_price)
    }

    /// 连续竞价价格笼子的买入上限或卖出下限。
    ///
    /// 买入上限取“参考价的 102%”与“参考价加十个最小价位”中的较高者；
    /// 卖出下限取“参考价的 98%”与“参考价减十个最小价位”中的较低者。
    pub fn continuous_limit_bound(&self, side: Side) -> Result<Money, MarketError> {
        let reference = self.continuous_limit_reference(side);
        let ten_ticks = self.tick.mul_shares(10)?;
        match side {
            Side::Buy => Ok(Self::price_bound(reference, self.tick, 10_200, true)?
                .max(reference.add(ten_ticks)?)),
            Side::Sell => Ok(Self::price_bound(reference, self.tick, 9_800, false)?
                .min(reference.sub(ten_ticks)?.max(self.tick))),
        }
    }

    /// 当前限价委托可使用的买入最高价或卖出最低价。
    ///
    /// 日涨跌停始终生效；调用方仅在连续竞价且配置开启时传入 `apply_price_cage`。
    pub fn limit_order_price_bound(
        &self,
        side: Side,
        apply_price_cage: bool,
    ) -> Result<Money, MarketError> {
        let daily_bound = match side {
            Side::Buy => self.up_stop()?,
            Side::Sell => self.down_stop()?,
        };
        if !apply_price_cage {
            return Ok(daily_bound);
        }
        let cage_bound = self.continuous_limit_bound(side)?;
        Ok(match side {
            Side::Buy => daily_bound.min(cage_bound),
            Side::Sell => daily_bound.max(cage_bound),
        })
    }

    /// 受理时把符号限价解析成当前权威价格；Fixed 保持原值，由后续委托校验处理。
    pub fn resolve_limit_price(
        &self,
        side: Side,
        price: LimitPrice,
        apply_price_cage: bool,
    ) -> Result<Money, MarketError> {
        match price {
            LimitPrice::Fixed(price) => Ok(price),
            LimitPrice::Highest => match side {
                Side::Buy => self.limit_order_price_bound(Side::Buy, apply_price_cage),
                Side::Sell => self.up_stop(),
            },
            LimitPrice::Lowest => match side {
                Side::Buy => self.down_stop(),
                Side::Sell => self.limit_order_price_bound(Side::Sell, apply_price_cage),
            },
        }
    }

    /// 涨跌停边界：直接委托 [`price_bound_cents`] 共享纯函数（单一事实源，
    /// 与 `company::simple::preferences` 的跌停链迭代同核心）；本方法只负责
    /// 把 domain 错误映射为既有 [`MarketError`] 形态（行为不变）。
    fn price_bound(
        reference: Money,
        tick: Money,
        ratio_bps: u32,
        upward: bool,
    ) -> Result<Money, MarketError> {
        price_bound_cents(reference.cents(), ratio_bps, tick.cents(), upward)
            .map(Money::from_cents)
            .ok_or_else(|| {
                if reference.cents() <= 0 {
                    MarketError::InvalidPriceState {
                        field: "reference",
                        value: reference,
                    }
                } else {
                    MoneyError::Overflow {
                        op: crate::money::MoneyOp::PositiveHalfUpBound,
                        operand: reference.cents(),
                    }
                    .into()
                }
            })
    }

    /// 最新成交价（只读）。
    pub fn last_price(&self) -> Money {
        self.last_price
    }

    /// 昨日收盘价（只读）。
    pub fn last_close(&self) -> Money {
        self.last_close
    }

    /// 股票代码（只读引用）。
    pub fn code(&self) -> &StockId {
        &self.code
    }

    // ── 经过上层校验的恢复事实与竞价结果写入口 ──

    /// 完整 save slot 校验后同时恢复两项权威价格事实。
    pub(crate) fn restore_prices(&mut self, last_price: Money, last_close: Money) {
        self.last_price = last_price;
        self.last_close = last_close;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_last_price(&mut self, price: Money) {
        self.last_price = price;
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_last_close(&mut self, price: Money) {
        self.last_close = price;
    }

    /// 下单：涨跌停校验（超限拒单，book 不变）→ 委托 book 撮合 → 末笔成交更新 last_price。
    ///
    /// 防御式（铁律二）：价格超 `[down_stop, up_stop]` → 显式 [`MarketError::LimitExceeded`]，
    /// **不静默 clamp 价格**，且 book 不被改动；`book.place` 的非法价格/数量错误经 `#[from]` 透传。
    ///
    /// 闭区间 `[down_stop, up_stop]`：边界价合法（涨停价买、跌停价卖接受）。
    /// `Money` 已 `derive(Ord)`，可直接比较。
    /// 末笔成交价成为新的 last_price（成交驱动；无成交则 last_price 不变）。
    pub fn place(&mut self, order: Order) -> Result<MatchResult, MarketError> {
        self.place_inner(order, false)
    }

    pub(crate) fn place_recording(&mut self, order: Order) -> Result<MatchResult, MarketError> {
        self.place_inner(order, true)
    }

    fn place_inner(
        &mut self,
        order: Order,
        record_makers: bool,
    ) -> Result<MatchResult, MarketError> {
        let up = self.up_stop()?;
        let down = self.down_stop()?;
        if order.price < down || order.price > up {
            return Err(MarketError::LimitExceeded {
                code: self.code,
                price: order.price,
                down,
                up,
            });
        }
        let result = if record_makers {
            self.book.place_recording(order)?
        } else {
            self.book.place(order)?
        };
        // 末笔成交价成为新的 last_price（成交驱动）。
        if let Some(last) = result.trades.last() {
            self.last_price = last.price;
        }
        Ok(result)
    }

    /// 返回当前撮合模式（透传底层 OrderBook）。
    pub fn matching_mode(&self) -> crate::orderbook::MatchingMode {
        self.book.mode()
    }

    /// 设置撮合模式（透传底层 OrderBook）。
    pub fn set_matching_mode(
        &mut self,
        mode: crate::orderbook::MatchingMode,
    ) -> Result<(), crate::orderbook::OrderError> {
        let before = self.book.mode();
        self.book.set_mode(mode)?;
        if before != mode {
            self.auction_public_cutoff_sequence = if mode == crate::orderbook::MatchingMode::Auction
            {
                self.book.next_sequence()
            } else {
                0
            };
        }
        Ok(())
    }

    pub(crate) fn auction_public_cutoff_sequence(&self) -> u64 {
        self.auction_public_cutoff_sequence
    }

    /// 恢复受理时序事实；合法性在安装到 authority 之前由存档完整校验确认。
    pub(crate) fn restore_auction_public_cutoff_sequence(
        &mut self,
        cutoff: u64,
    ) -> Result<(), MarketError> {
        // D5 attention：runtime 形态（desk 簿权威——restore 时 session 簿
        // 恒空、next_sequence=0）——空簿时截点不与本簿对拍（desk 恢复
        // 域接管；旧簿单恢复后仍按原校验）。
        if cutoff > self.book.next_sequence() && self.book.next_sequence() > 0 {
            return Err(MarketError::InvalidParams {
                reason: "公开可见性截点超过 book 下一受理序号".to_owned(),
            });
        }
        self.auction_public_cutoff_sequence = cutoff;
        Ok(())
    }

    pub(crate) fn depth_before_sequence(&self, cutoff: u64) -> MarketDepth {
        let mut bids = BTreeMap::<Money, u64>::new();
        let mut asks = BTreeMap::<Money, u64>::new();
        for order in self.resting_order_refs().filter(|order| order.seq < cutoff) {
            let level = match order.side {
                Side::Buy => &mut bids,
                Side::Sell => &mut asks,
            }
            .entry(order.price)
            .or_default();
            *level = level
                .checked_add(u64::from(order.qty))
                .expect("公开盘口数量不能溢出");
        }
        (bids.into_iter().rev().collect(), asks.into_iter().collect())
    }

    /// 集合竞价清算：在清算价批量撮合，并由末笔清算价更新 last_price。
    pub fn execute_auction_clearing(
        &mut self,
        exchange: crate::StockExchange,
    ) -> Result<crate::orderbook::AuctionClearingResult, MarketError> {
        let result = self
            .book
            .execute_auction_clearing(self.last_close, exchange)?;
        if let Some(price) = result.price {
            self.last_price = price;
        }
        Ok(result)
    }

    /// 集合竞价参考价（不产生 Trades，不修改状态）。
    pub fn indicative_clearing_price(
        &self,
        exchange: crate::StockExchange,
    ) -> Result<Option<Money>, MarketError> {
        Ok(self
            .book
            .indicative_clearing_price(self.last_close, exchange)?)
    }

    pub(crate) fn auction_indicative(
        &self,
        exchange: crate::StockExchange,
    ) -> Result<(Option<(Money, u64)>, u64), MarketError> {
        Ok(self.book.auction_indicative(self.last_close, exchange)?)
    }

    /// 买盘最优价（透传 book）。空簿返回 None。
    pub fn best_bid(&self) -> Option<Money> {
        self.book.best_bid()
    }

    /// 卖盘最优价（透传 book）。空簿返回 None。
    pub fn best_ask(&self) -> Option<Money> {
        self.book.best_ask()
    }

    /// 订单簿只读引用（上层按需取盘口深度等）。
    pub fn book(&self) -> &OrderBook {
        &self.book
    }

    /// 返回账户在本股票上的全部未成交委托，用于上层冻结资产核算。
    pub fn resting_orders_for(&self, owner: AccountId) -> Vec<Order> {
        self.book.resting_orders_for(owner)
    }

    /// 返回该市场全部未成交委托，供无损存档与恢复。
    pub fn resting_orders(&self) -> Vec<Order> {
        self.book.resting_orders()
    }

    pub(crate) fn resting_order_refs(&self) -> impl Iterator<Item = &Order> {
        self.book.resting_order_refs()
    }

    pub(crate) fn resting_order_by_id(&self, id: OrderId) -> Option<&Order> {
        self.book.resting_order_by_id(id)
    }

    pub(crate) fn book_next_sequence(&self) -> u64 {
        self.book.next_sequence()
    }

    pub(crate) fn restore_resting_orders(
        &mut self,
        orders: &[Order],
        next_seq: u64,
    ) -> Result<(), MarketError> {
        self.book.restore_resting_orders(orders, next_seq)?;
        Ok(())
    }

    pub(crate) fn changed_orders_since(
        &self,
        before_last_price: Money,
        before_last_close: Money,
        before_next_seq: u64,
        originals: BTreeMap<OrderId, Option<Order>>,
    ) -> Result<MarketDelta, MarketError> {
        if self.last_close != before_last_close {
            return Err(MarketError::OrderBook(OrderError::ProjectionMismatch {
                reason: crate::orderbook::ProjectionMismatchKind::YesterdayCloseChanged,
                context: Vec::new(),
            }));
        }
        Ok(MarketDelta {
            code: self.code,
            before_last_price,
            after_last_price: self.last_price,
            last_close: self.last_close,
            book: self.book.changed_orders_since(before_next_seq, originals),
        })
    }

    pub(crate) fn apply_changed_orders(&mut self, delta: MarketDelta) -> Result<(), MarketError> {
        if self.code != delta.code
            || self.last_price != delta.before_last_price
            || self.last_close != delta.last_close
        {
            return Err(MarketError::OrderBook(OrderError::ProjectionMismatch {
                reason: crate::orderbook::ProjectionMismatchKind::MarketVersionDiffers,
                context: Vec::new(),
            }));
        }
        self.book.apply_changes(delta.book)?;
        self.last_price = delta.after_last_price;
        Ok(())
    }

    pub fn filled_order_owner(&self, id: OrderId) -> Option<AccountId> {
        self.book.filled_order_owner(id)
    }

    pub fn filled_orders(&self) -> Vec<(OrderId, AccountId)> {
        self.book.filled_orders()
    }

    pub(crate) fn restore_filled_orders(
        &mut self,
        entries: impl IntoIterator<Item = (OrderId, AccountId)>,
    ) -> Result<(), MarketError> {
        self.book.restore_filled_orders(entries)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn record_filled_order(
        &mut self,
        id: OrderId,
        owner: AccountId,
    ) -> Result<(), MarketError> {
        self.book.restore_filled_orders([(id, owner)])?;
        Ok(())
    }

    pub fn resting_order_count(&self) -> usize {
        self.book.resting_order_count()
    }

    /// 撤销一笔连续竞价委托；返回原委托供上层校验所有权和释放冻结量。
    pub fn cancel(&mut self, id: OrderId) -> Result<Order, MarketError> {
        Ok(self.book.cancel(id)?)
    }

    /// 日终：`last_close = last_price`，为次日重置涨跌停基准。
    ///
    /// 涨跌停价以 `last_close` 为基准（见 [`Self::up_stop`] / [`Self::down_stop`]），
    /// 日终把昨收对齐到当日最新成交价，使次日 ±`limit_pct` 区间跟随当日收盘。
    pub fn end_of_day(&mut self) {
        self.last_close = self.last_price;
        self.book.clear();
    }

    /// 无成交日保留当前参考价，避免除权后的旧成交价覆盖新基准。
    pub(crate) fn end_of_day_with_trades(&mut self, traded: bool) {
        if traded {
            self.last_close = self.last_price;
        }
        self.book.clear();
    }

    /// 在串行候选中安装已验证的除权参考价。
    pub(crate) fn install_ex_reference(
        &mut self,
        expected_close: Money,
        reference: Money,
    ) -> Result<(), MarketError> {
        if self.last_close != expected_close || self.book.resting_order_count() != 0 {
            return Err(MarketError::InvalidParams {
                reason: "除权时收盘价或订单簿不一致".into(),
            });
        }
        validate_ex_reference_cents(reference.cents(), self.tick.cents(), self.limit_bps).map_err(
            |reason| MarketError::InvalidParams {
                reason: reason.into(),
            },
        )?;
        self.last_close = reference;
        Ok(())
    }

    /// 卖盘深度（透传 book）：按价低→高，每价位聚合总数量。空簿返回空 Vec。
    pub fn ask_depth(&self) -> Vec<(Money, u64)> {
        self.book.ask_depth()
    }

    pub fn ask_depth_limited(&self, max_levels: usize) -> Vec<(Money, u64)> {
        self.book.ask_depth_limited(max_levels)
    }

    /// 买盘深度（透传 book）：按价高→低，每价位聚合总数量。空簿返回空 Vec。
    pub fn bid_depth(&self) -> Vec<(Money, u64)> {
        self.book.bid_depth()
    }

    pub fn bid_depth_limited(&self, max_levels: usize) -> Vec<(Money, u64)> {
        self.book.bid_depth_limited(max_levels)
    }
}

#[cfg(test)]
mod price_limit_state_tests {
    use super::*;
    use crate::LimitPrice;

    fn mk_market() -> Market {
        // last_close=last_price=10.00，limit=0.10，tick=0.01
        Market::new(
            StockId(0),
            Money::from_cents(1000),
            0.10,
            Money::from_cents(1),
        )
        .unwrap()
    }

    fn sell(id: u64, price_cents: i64, qty: u64) -> Order {
        Order {
            id: OrderId(id),
            side: Side::Sell,
            price: Money::from_cents(price_cents),
            qty,
            original_qty: qty,
            filled_qty: 0,
            filled_value: Money::ZERO,
            owner: AccountId(2),
            seq: 0,
        }
    }

    #[test]
    fn symbolic_limit_prices_resolve_at_the_current_authoritative_boundary() {
        let mut market = mk_market();
        for (side, price, caged, uncaged) in [
            (Side::Buy, LimitPrice::Highest, 1020, 1100),
            (Side::Sell, LimitPrice::Lowest, 980, 900),
            (Side::Sell, LimitPrice::Highest, 1100, 1100),
            (Side::Buy, LimitPrice::Lowest, 900, 900),
        ] {
            assert_eq!(
                market.resolve_limit_price(side, price, true).unwrap(),
                Money::from_cents(caged)
            );
            assert_eq!(
                market.resolve_limit_price(side, price, false).unwrap(),
                Money::from_cents(uncaged)
            );
        }
        assert_eq!(
            market
                .resolve_limit_price(Side::Buy, LimitPrice::Fixed(Money::from_cents(1_007)), true)
                .unwrap(),
            Money::from_cents(1_007)
        );
        market.place(sell(1, 1_050, 100)).unwrap();
        assert_eq!(
            market
                .resolve_limit_price(Side::Buy, LimitPrice::Highest, true)
                .unwrap(),
            Money::from_cents(1_071)
        );
        market.fixture_set_last_close(Money::from_cents(i64::MAX));
        assert!(market
            .resolve_limit_price(Side::Buy, LimitPrice::Highest, true)
            .is_err());
        assert_eq!(
            market
                .resolve_limit_price(Side::Buy, LimitPrice::Fixed(Money::from_cents(1_007)), true)
                .unwrap(),
            Money::from_cents(1_007)
        );
    }

    #[test]
    fn price_limit_overflow_is_an_explicit_error_not_a_panic() {
        let mut market = mk_market();
        market.fixture_set_last_close(Money::from_cents(i64::MAX));
        assert!(market.up_stop().is_err());
    }

    #[test]
    fn ex_reference_checks_all_boundaries_before_installing() {
        assert!(validate_ex_reference_cents(1000, 1, 1000).is_ok());
        assert!(validate_ex_reference_cents(0, 1, 1000).is_err());
        assert!(validate_ex_reference_cents(i64::MAX, 1, 1000).is_err());
    }

    #[test]
    fn no_trade_day_preserves_the_ex_reference() {
        let mut market = mk_market();
        market.fixture_set_last_close(Money::from_cents(900));
        market.end_of_day_with_trades(false);
        assert_eq!(market.last_close(), Money::from_cents(900));
        market.end_of_day_with_trades(true);
        assert_eq!(market.last_close(), Money::from_cents(1000));
    }

    #[test]
    fn ex_reference_install_checks_close_book_and_overflow() {
        let mut market = mk_market();
        assert!(market
            .install_ex_reference(Money::from_cents(999), Money::from_cents(900))
            .is_err());
        assert!(market
            .install_ex_reference(Money::from_cents(1000), Money::from_cents(i64::MAX))
            .is_err());
        assert_eq!(market.last_close(), Money::from_cents(1000));
        market.place(sell(1, 1_050, 100)).unwrap();
        assert!(market
            .install_ex_reference(Money::from_cents(1000), Money::from_cents(900))
            .is_err());
        market.cancel(OrderId(1)).unwrap();
        market
            .install_ex_reference(Money::from_cents(1000), Money::from_cents(900))
            .unwrap();
        assert_eq!(market.last_close(), Money::from_cents(900));
        assert_eq!(market.last_price(), Money::from_cents(1000));
    }

    #[test]
    fn legal_limit_order_prices_keep_the_wider_ten_tick_cage_and_propagate_errors() {
        let mut market = Market::new(
            StockId(0),
            Money::from_cents(285),
            0.10,
            Money::from_cents(1),
        )
        .unwrap();
        assert_eq!(
            market.limit_order_price_bound(Side::Buy, true).unwrap(),
            Money::from_cents(295)
        );
        assert_eq!(
            market.limit_order_price_bound(Side::Sell, true).unwrap(),
            Money::from_cents(275)
        );
        market.fixture_set_last_close(Money::from_cents(i64::MAX));
        assert!(market.limit_order_price_bound(Side::Buy, true).is_err());
        assert!(market.limit_order_price_bound(Side::Buy, false).is_err());
    }
}
