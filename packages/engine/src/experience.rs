//! 独立散户账户的最小、可恢复经历状态。
//!
//! 真实成交、真实观察与已批准的行政股份核减可以修改对应状态；委托意图本身不构成经历。
//! 个人价格记忆（本人所见锚点与公开历史读取事件）在 [`price_memory`]
//! 子模块；经历反馈（受挫日期/生命周期/冷静期历史与衰减读取）在
//! [`feedback`] 子模块；个人关注列表（发现、保留与淡出）在
//! [`watchlist`] 子模块；`experience.rs` 保持模块入口（Rust 2018 布局），
//! 全部原有公共路径不变。

mod feedback;
mod history_reads;
mod position_transition;
pub(crate) mod buy_average;
mod price_memory;
mod retention;
mod shared_history;
mod watchlist;

pub use feedback::{
    ExitRecord, ExperienceFeedback, ExperienceMoment, FailureEventRecord, HoldingEpoch,
    OwnObservation, FAILURE_DECAY_TRADING_DAYS, LONG_STUCK_TRADING_DAYS,
};
pub use history_reads::{HistoryReadError, PersonalHistoryReadLedger, StockHistoryRead};
pub use price_memory::{PersonalPriceMemory, PriceMemoryError, StockPriceMemory};
pub use shared_history::AppendOnlyHistory;
pub use watchlist::{PersonalWatchlist, WatchedStock, WatchlistError};

use std::collections::{BTreeMap, BTreeSet};

use crate::calendar::CivilDate;
use crate::{Money, Side, StockId};
use position_transition::PositionExperienceTransition;

pub const POST_EXIT_COOLDOWN_MINUTES: u64 = 120;
pub const MAX_UNHELD_WATCHLIST_STOCKS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExperienceError {
    #[error("{field} must be positive, got {cents} cents")]
    NonPositiveMoney { field: &'static str, cents: i64 },
    #[error("{side:?} fill has invalid position transition {before_qty} -> {after_qty}")]
    InvalidPositionTransition {
        side: Side,
        before_qty: u64,
        after_qty: u64,
    },
    #[error("price unit change rejects {price_cents} cents × {numerator}/{denominator}")]
    InvalidPriceUnitChange {
        price_cents: i64,
        numerator: u64,
        denominator: u64,
    },
    #[error("retail experience counter overflow")]
    CounterOverflow,
    #[error("institutional fee history overflow")]
    InstitutionalFeesOverflow,
    #[error("market-minute overflow from {minute} + {increment}")]
    MarketMinuteOverflow { minute: u64, increment: u64 },
    #[error("civil clock cannot go backwards: attempted {attempted} after last {last}")]
    CivilTimeWentBackwards {
        attempted: CivilDate,
        last: CivilDate,
    },
    #[error("market-minute clock cannot go backwards: attempted {attempted} after last {last}")]
    MarketMinuteWentBackwards { attempted: u64, last: u64 },
    #[error("trading-day clock cannot go backwards: attempted {attempted} after last {last}")]
    TradingDayWentBackwards { attempted: u64, last: u64 },
    #[error(
        "as-of {as_of:?} precedes recorded experience {latest:?}; the state holds future-dated experience"
    )]
    AsOfBeforeLatestEvent {
        as_of: feedback::ExperienceMoment,
        latest: feedback::ExperienceMoment,
    },
    #[error("stock {code} already has an active holding epoch; its exit lifecycle is missing")]
    ActiveEntryAlreadyExists { code: StockId },
    #[error("stock {code} has no active holding epoch; its entry lifecycle is missing")]
    NoActiveEntry { code: StockId },
    #[error("inconsistent experience feedback state: {detail}")]
    InconsistentFeedback { detail: String },
}

/// 一只股票的成交与观察经历。退出后仍暂存，用于冷静期和关注列表。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RetailStockExperience {
    /// 本持仓周期的个人加权买价，单位为十亿分之一分，缺字段沿用入场参照。
    #[serde(default, skip_serializing_if = "Option::is_none", with = "buy_average")]
    #[ts(optional, type = "string")]
    pub average_buy_nano_cents: Option<i128>,
    pub entry_reference_price: Option<Money>,
    pub peak_price_since_entry: Option<Money>,
    pub last_buy_price: Option<Money>,
    pub adverse_move_recorded: bool,
    #[serde(with = "optional_u64_decimal")]
    #[ts(type = "string | null")]
    pub last_buy_order_id: Option<u64>,
    #[serde(with = "optional_u64_decimal")]
    #[ts(type = "string | null")]
    pub last_sell_order_id: Option<u64>,
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub last_trade_market_minute: u64,
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub last_observed_market_minute: u64,
    #[serde(with = "optional_u64_decimal")]
    #[ts(type = "string | null")]
    pub cooldown_until_market_minute: Option<u64>,
}

/// 每个自然人散户独立持有的最小经历；不与其他账户共享。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RetailExperienceState {
    pub reference_equity: Option<Money>,
    pub peak_equity: Option<Money>,
    pub consecutive_failed_buys: u16,
    pub stocks: BTreeMap<StockId, RetailStockExperience>,
    /// 经历反馈事实：受挫事件日期、持仓生命周期、退出/冷静期
    /// 历史。默认空表示新账户或尚未登记双时钟事件，序列化时省略空反馈；
    /// 衰减只作用于读取档位，不删除这里登记的任何事实。
    #[serde(default, skip_serializing_if = "ExperienceFeedback::is_empty")]
    pub feedback: ExperienceFeedback,
}

impl RetailExperienceState {
    /// D5 #4 retail 链：组权威行与镜像行合并（组行值权威；保留组行没有
    /// 的股键——同拍投影段的首买 init 在组内观察接管前的承载面；组内
    /// capture 的 initialize 同键幂等不双载）。
    pub fn merged_with_group_authority(self, group: &Self) -> Self {
        let mut stocks = group.stocks.clone();
        for (code, entry) in self.stocks {
            stocks.entry(code).or_insert(entry);
        }
        Self {
            reference_equity: group.reference_equity,
            peak_equity: group.peak_equity,
            consecutive_failed_buys: group.consecutive_failed_buys,
            stocks,
            feedback: group.feedback.clone(),
        }
    }

    /// 行政核减使真实持仓归零时结束当前观察态；不捏造成交、盈亏或退出冷静期。
    /// 历史受挫与退出记录保留，只有当前持仓生命周期结束。
    pub(crate) fn end_holding_after_share_reduction(&mut self, code: &StockId) {
        if let Some(stock) = self.stocks.get_mut(code) {
            stock.average_buy_nano_cents = None;
            stock.entry_reference_price = None;
            stock.peak_price_since_entry = None;
            stock.last_buy_price = None;
            stock.last_buy_order_id = None;
            stock.last_sell_order_id = None;
            stock.adverse_move_recorded = false;
            stock.cooldown_until_market_minute = None;
        }
        self.feedback.stocks.remove(code);
    }

    /// 资本行为只转换当前价格单位；订单身份、时钟、epoch 及历史记录原样保留。
    pub(crate) fn reanchor_holding_prices(
        &mut self,
        code: &StockId,
        numerator: u64,
        denominator: u64,
    ) -> Result<(), ExperienceError> {
        let mut stock = self.stocks.get(code).cloned();
        if let Some(stock) = &mut stock {
            if let Some(value) = stock.average_buy_nano_cents {
                stock.average_buy_nano_cents = Some(buy_average::reanchor(value, numerator, denominator)?);
            }
            for price in [
                &mut stock.entry_reference_price,
                &mut stock.peak_price_since_entry,
                &mut stock.last_buy_price,
            ]
            .into_iter()
            .flatten()
            {
                *price = reanchor_price(*price, numerator, denominator)?;
            }
        }
        let mut epoch = self.feedback.stocks.get(code).cloned();
        if let Some(observation) = epoch
            .as_mut()
            .and_then(|epoch| epoch.last_own_observation.as_mut())
        {
            observation.price = reanchor_price(observation.price, numerator, denominator)?;
        }
        if let Some(stock) = stock {
            self.stocks.insert(*code, stock);
        }
        if let Some(epoch) = epoch {
            self.feedback.stocks.insert(*code, epoch);
        }
        Ok(())
    }

    pub fn new(reference_equity: Money) -> Result<Self, ExperienceError> {
        require_positive("reference equity", reference_equity)?;
        Ok(Self {
            reference_equity: Some(reference_equity),
            peak_equity: Some(reference_equity),
            consecutive_failed_buys: 0,
            stocks: BTreeMap::new(),
            feedback: ExperienceFeedback::default(),
        })
    }

    pub fn without_equity_reference() -> Self {
        Self {
            reference_equity: None,
            peak_equity: None,
            consecutive_failed_buys: 0,
            stocks: BTreeMap::new(),
            feedback: ExperienceFeedback::default(),
        }
    }

    pub fn observe_equity(&mut self, equity: Money) -> Result<(), ExperienceError> {
        require_positive("observed equity", equity)?;
        if self.reference_equity.is_none() {
            self.reference_equity = Some(equity);
        }
        self.peak_equity = Some(self.peak_equity.map_or(equity, |peak| peak.max(equity)));
        Ok(())
    }

    /// 为开局已分配的真实持仓建立参照；它不是一笔游戏内成交，不产生买入成败。
    pub fn initialize_holding(
        &mut self,
        code: &StockId,
        entry_reference_price: Option<Money>,
        current_price: Money,
        market_minute: u64,
    ) -> Result<(), ExperienceError> {
        require_positive("initial holding price", current_price)?;
        if let Some(reference) = entry_reference_price {
            require_positive("initial entry reference", reference)?;
        }
        self.stocks.insert(
            *code,
            RetailStockExperience {
                entry_reference_price,
                peak_price_since_entry: Some(current_price).max(entry_reference_price),
                last_observed_market_minute: market_minute,
                ..RetailStockExperience::default()
            },
        );
        Ok(())
    }

    pub fn observe_position(
        &mut self,
        code: &StockId,
        price: Money,
        market_minute: u64,
    ) -> Result<(), ExperienceError> {
        require_positive("observed position price", price)?;
        PositionExperienceTransition::from_maps(&mut self.stocks, &mut self.feedback.stocks, code)
            .observe_retail_position(price, market_minute, &mut self.consecutive_failed_buys)?;
        Ok(())
    }

    /// 记录一次真实的个股查看。未持仓时只更新关注列表，不凭空生成成交经历。
    pub fn observe_stock(&mut self, code: &StockId, market_minute: u64) {
        self.stocks
            .entry(*code)
            .or_default()
            .last_observed_market_minute = market_minute;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_fill(
        &mut self,
        code: &StockId,
        side: Side,
        price: Money,
        before_qty: u64,
        after_qty: u64,
        cost_before: Option<Money>,
        market_minute: u64,
    ) -> Result<(), ExperienceError> {
        self.record_fill_with_order(
            code,
            side,
            price,
            before_qty,
            after_qty,
            cost_before,
            market_minute,
            None,
        )
    }

    /// 记录一次已结算订单的成交；同一订单的跨 tick 部分成交只构成一次心理决策。
    #[allow(clippy::too_many_arguments)]
    pub fn record_fill_with_order(
        &mut self,
        code: &StockId,
        side: Side,
        price: Money,
        before_qty: u64,
        after_qty: u64,
        cost_before: Option<Money>,
        market_minute: u64,
        order_id: Option<u64>,
    ) -> Result<(), ExperienceError> {
        require_positive("fill price", price)?;
        if let Some(cost) = cost_before {
            require_positive("cost before fill", cost)?;
        }
        let valid_transition = match side {
            Side::Buy => after_qty > before_qty,
            Side::Sell => after_qty < before_qty,
        };
        if !valid_transition {
            return Err(ExperienceError::InvalidPositionTransition {
                side,
                before_qty,
                after_qty,
            });
        }

        PositionExperienceTransition::from_maps(&mut self.stocks, &mut self.feedback.stocks, code)
            .record_retail_fill(
                side,
                price,
                before_qty,
                after_qty,
                cost_before,
                market_minute,
                order_id,
                &mut self.consecutive_failed_buys,
            )?;
        Ok(())
    }

    pub fn is_in_post_exit_cooldown(&self, code: &StockId, market_minute: u64) -> bool {
        self.stocks
            .get(code)
            .and_then(|stock| stock.cooldown_until_market_minute)
            .is_some_and(|until| market_minute < until)
    }

    pub fn prune_watchlist(&mut self, held: &BTreeSet<StockId>) {
        let mut unheld: Vec<_> = self
            .stocks
            .iter()
            .filter(|(code, _)| !held.contains(*code))
            .map(|(code, stock)| {
                (
                    stock
                        .last_trade_market_minute
                        .max(stock.last_observed_market_minute),
                    *code,
                )
            })
            .collect();
        unheld.sort_by(|left, right| right.cmp(left));
        for (_, code) in unheld.into_iter().skip(MAX_UNHELD_WATCHLIST_STOCKS) {
            self.stocks.remove(&code);
        }
    }
}

/// 统一按整数半偶舍入落分；零价或溢出拒绝整笔候选，不静默补为一分。
pub(crate) fn reanchor_price(
    price: Money,
    numerator: u64,
    denominator: u64,
) -> Result<Money, ExperienceError> {
    let invalid = || ExperienceError::InvalidPriceUnitChange {
        price_cents: price.cents(),
        numerator,
        denominator,
    };
    if price <= Money::ZERO || numerator == 0 || denominator == 0 {
        return Err(invalid());
    }
    let scaled = i128::from(price.cents())
        .checked_mul(i128::from(numerator))
        .ok_or_else(invalid)?;
    let divisor = i128::from(denominator);
    let quotient = scaled / divisor;
    let remainder = scaled % divisor;
    let rounded = quotient
        + i128::from(remainder * 2 > divisor || (remainder * 2 == divisor && quotient % 2 == 1));
    let cents = i64::try_from(rounded)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(invalid)?;
    Ok(Money::from_cents(cents))
}

fn require_positive(field: &'static str, value: Money) -> Result<(), ExperienceError> {
    if value.cents() <= 0 {
        return Err(ExperienceError::NonPositiveMoney {
            field,
            cents: value.cents(),
        });
    }
    Ok(())
}

mod u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse::<u64>()
            .map_err(serde::de::Error::custom)
    }
}

pub(crate) mod optional_u64_decimal {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value.map(|minute| minute.to_string()).serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<String>::deserialize(deserializer)?
            .map(|value| value.parse::<u64>().map_err(serde::de::Error::custom))
            .transpose()
    }
}
