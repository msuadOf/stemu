//! 组线程 → 交易部线程的操作（`DeskIn`）与交易部 → 组线程的实体批次（`DeskBatch`）。
//!
//! 时序不变量（正确性基石，继承原型 `oworker.rs:16-19`）：交易部在 `DeskDone` 之前
//! flush 全部实体批次，协调者收齐全部 `DeskDone` 之后才广播下一 `Start` ⇒ 组线程
//! 收件箱中 tick N 的全部实体先于 `Start(N+1)` 入队（mpsc FIFO + happens-before）。
//!
//! 同一批次（及同一 channel 先后批次）FIFO：同 NPC 的 `CancelAll`/`Cancel` 恒先于其
//! `Place`（对齐撤单语义）。

use super::type_aliases::CandleProjection;
use super::{DeskReceipt, Entity, FillFact, OrderRef, Owner, StockIdx};

use crate::orderbook::Side;

/// 价格符号：组端看不到目标股活簿，符号在**交易部受理时**解析。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutedPrice {
    /// 限价（i64 分）。
    Fixed(i64),
    /// 本方最高可接受价（买单=涨停保护上限档；按 side 在交易部解析）。
    Highest,
    /// 本方最低可接受价（卖单=跌停保护下限档；按 side 在交易部解析）。
    Lowest,
    /// 市价=涨跌停保护逐档即成；未成交余量不进簿（原路退回）。
    Market,
}

/// 组线程 → 交易部线程的操作。资源在组端已实体化扣出，所有权随消息转移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeskIn {
    /// 公司来源的明确 Buy＋Fixed；实际资格与预算仍由唯一 group producer 校验。
    PlaceIssuerRepurchase {
        owner: Owner,
        request: super::RepurchaseRequestKey,
        price: i64,
        qty: u64,
        purse: i64,
    },
    /// 下单。买单 `purse` = 现金实体（最坏情况对价 + 佣金上限 + 过户费上限，已从组
    /// 账户实际扣除）；卖单 `purse` = 0、`qty` 股已从持仓实际扣除。
    Place {
        /// 玩家委托按资金与股份受理，NPC 仍执行板块申报上限。
        player_order: bool,
        motive: Option<super::opening_motive::OpeningMotive>,
        /// 下单账户身份。
        owner: Owner,
        /// 买卖方向。
        side: Side,
        /// 价格符号（交易部受理时解析为具体分价）。
        price: RoutedPrice,
        /// 申报数量（买入须整手；卖出零股须一次性——组端校验、交易部防御复核）。
        qty: u64,
        /// 随单现金实体（i64 分）。卖单恒为 0。
        purse: i64,
        /// 只读诊断来源，不参与路由、排序或资源判断。
        #[cfg(feature = "simulation-diagnostics")]
        source: super::diagnostics::OperationSource,
    },
    /// 账户复核自己的在簿买单。只撤严格低于新意愿的旧买价，不改同价优先权。
    CancelBidsBelow { owner: Owner, price: i64 },
    /// 对齐撤单：撤该 owner 在本交易部的全部挂单（实体原路回流）。
    CancelAll {
        /// 撤单账户身份。
        owner: Owner,
        /// 同一撤单操作也可来自脚本，须保留下发时的真实来源。
        #[cfg(feature = "simulation-diagnostics")]
        source: super::diagnostics::OperationSource,
    },
    /// 定向撤单（引擎语义：部分成交撤余量；已全成回显式业务失败回执）。
    Cancel {
        /// 撤单账户身份。
        owner: Owner,
        /// 目标挂单复合标识（StockIdx 前缀必须指向本交易部）。
        order: OrderRef,
        /// 只读撤单来源，不能从受理/终结事件猜测。
        #[cfg(feature = "simulation-diagnostics")]
        source: super::diagnostics::OperationSource,
    },
}

/// 交易部 → 组线程的一个上行批次：资源实体 + 事实流（成交/回执）。
/// 每交易部每 tick 每组至多一个非空批次（聚合 Vec，不逐条发消息）。
#[derive(Clone, Debug, Default)]
pub struct DeskBatch {
    /// 发方交易部的股索引（组端 primary/secondary 判定与在途登记用）。
    pub stock: StockIdx,
    /// 防御字段：产出该批次的 tick。组端核对属当前 tick，错配=显式失败。
    pub tick: u64,
    /// 防御字段：产出该批次的续行轮（普通 tick 首轮为 0）。错配=显式失败。
    pub round: u32,
    /// 资源实体（所有权转移）。
    pub entities: Vec<Entity>,
    /// 成交事实（信息回流）。
    pub fills: Vec<FillFact>,
    /// 受理/撤单回执（信息回流）。
    pub receipts: Vec<DeskReceipt>,
    /// 只追加真实公司来源，保原产生顺序；不再次落账账户资源。
    pub repurchase: Vec<super::RepurchaseSourceFact>,
}

/// `DeskBatch` 防御字段错配（显式失败载体，不静默落账）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeskBatchMismatch {
    /// 批次来自非目标交易部（stock 错配）。
    #[error("DeskBatch.stock 错配：expected={expected}, actual={actual}（批次来自非目标交易部）")]
    Stock {
        /// 期望的股索引。
        expected: StockIdx,
        /// 批次实际携带的股索引。
        actual: StockIdx,
    },
    /// 迟到/超前批次（tick 错配）。
    #[error(
        "DeskBatch.tick 错配：expected={expected}, actual={actual}（迟到/超前批次，不静默落账）"
    )]
    Tick {
        /// 期望的当前 tick。
        expected: u64,
        /// 批次实际携带的 tick。
        actual: u64,
    },
    /// 非当前续行轮（round 错配）。
    #[error("DeskBatch.round 错配：expected={expected}, actual={actual}（非当前续行轮）")]
    Round {
        /// 期望的当前轮次。
        expected: u32,
        /// 批次实际携带的轮次。
        actual: u32,
    },
}

impl DeskBatch {
    /// 组端防御核对：批次必须属于当前 `(stock, tick, round)`，任一错配即显式失败。
    /// 供组线程在落账 staging 前调用；返回 `Ok(())` 不代表实体语义已校验（那属于
    /// 组端落账与期末审计）。
    pub fn verify(&self, stock: StockIdx, tick: u64, round: u32) -> Result<(), DeskBatchMismatch> {
        if self.stock != stock {
            return Err(DeskBatchMismatch::Stock {
                expected: stock,
                actual: self.stock,
            });
        }
        if self.tick != tick {
            return Err(DeskBatchMismatch::Tick {
                expected: tick,
                actual: self.tick,
            });
        }
        if self.round != round {
            return Err(DeskBatchMismatch::Round {
                expected: round,
                actual: self.round,
            });
        }
        Ok(())
    }
}

// ═══════════════════════════════════════════════════════════════════
// 批 2：线程拓扑消息面（协调者 / 组线程 / 交易部线程）
// ═══════════════════════════════════════════════════════════════════

use super::{GroupIdx, LocalIdx};
use std::time::Duration;

/// worker 身份（错误上报与 Final 对账用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkerId {
    /// NPC 组线程。
    Group(GroupIdx),
    /// 交易部线程。
    Desk(StockIdx),
}

impl std::fmt::Display for WorkerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerId::Group(g) => write!(f, "group-{g}"),
            WorkerId::Desk(s) => write!(f, "desk-{s}"),
        }
    }
}

/// 分钟K交易阶段（B2 市场域观察面）：竞价分钟固定 565/900（旧契约
/// `HistoryTradingPhase` 语义——竞价成交按清算完成事实归一，不从指示
/// 价或成交时刻反推）。
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    ts_rs::TS,
)]
#[serde(rename_all = "PascalCase")]
#[ts(export)]
pub enum MinuteBarPhase {
    /// 开盘集合竞价（分钟 565）。
    OpenAuction,
    /// 连续竞价（墙钟分钟 570..=690 / 780..=900 开区间语义由校验面承载）。
    Continuous,
    /// 收盘集合竞价（分钟 900）。
    ClosingAuction,
}

/// 一个交易分钟的 OHLC+量+额+笔数桶（desk 权威聚合，B2 观察面）。
///
/// 语义合同（对照 18725d07 `MinuteBar` 基线）：
/// - 零成交分钟**不造 bar**（观察面占位收盘价由 `minute_closes` 承载——
///   两读面语义分离）；
/// - `turnover_cents` 用 u128（旧契约：合法成交额可超 u64，serde 面以
///   十进制字符串承载）；
/// - 全数值字段（engine 无字符串纪律）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct MinuteBarFact {
    /// 墙钟分钟（565 / 570..=690 / 780..=900）。
    pub minute_of_day: u16,
    /// 交易阶段。
    pub phase: MinuteBarPhase,
    /// 开盘价＝本分钟首笔成交价（`Money`：wire 面十进制字符串）。
    pub open: crate::money::Money,
    /// 最高价。
    pub high: crate::money::Money,
    /// 最低价。
    pub low: crate::money::Money,
    /// 收盘价＝本分钟末笔成交价。
    pub close: crate::money::Money,
    /// 累计成交量（股）。
    #[serde(with = "crate::u64_decimal")]
    #[ts(type = "string")]
    pub volume_shares: u64,
    /// 累计成交额（分，u128）。
    #[serde(with = "u128_decimal")]
    #[ts(type = "string")]
    pub turnover_cents: u128,
    /// 累计成交笔数。
    #[serde(with = "crate::u64_decimal")]
    #[ts(type = "string")]
    pub trade_count: u64,
}

/// 开盘集合竞价清算成交归一的固定墙钟分钟（09:25）。
pub const OPEN_AUCTION_BAR_MINUTE: u16 = 565;
/// 收盘集合竞价清算成交归一的固定墙钟分钟（15:00）。
pub const CLOSING_AUCTION_BAR_MINUTE: u16 = 900;

/// B2 分钟归一（单一事实源——desk `trade_minute_key` 与串行安装共用）：
/// 连续竞价 tick → 墙钟分钟。tick 覆盖分钟区间的首分钟：
/// idx = floor(cont_tick·240/continuous)，映射 570..=690 / 780..=900
/// （对齐旧管线 `CivilInstant.second_of_day()/60` 的归一语义）。
///
/// 调用方保证 tick 落在连续竞价窗（其他相位的成交属结构性错误，由
/// 调用方判别——desk 侧 `trade_minute_key` 全相位判别，串行侧按事件
/// 流相位判别）。
pub fn continuous_minute_of_day(
    ticks_per_day: u64,
    auction_ticks: u64,
    closing_auction_ticks: u64,
    tick: u64,
) -> Result<(u16, MinuteBarPhase), RuntimeError> {
    let continuous = ticks_per_day
        .checked_sub(auction_ticks)
        .and_then(|t| t.checked_sub(closing_auction_ticks))
        .unwrap_or(0);
    if continuous == 0 {
        return Err(RuntimeError::ProtocolInvariant {
            detail: "连续窗为 0 的局不可能产生连续成交（分钟归一无定义）".to_owned(),
        });
    }
    let day_tick = tick % ticks_per_day.max(1);
    let cont_tick = day_tick.saturating_sub(auction_ticks);
    if cont_tick >= continuous {
        return Err(RuntimeError::ProtocolInvariant {
            detail: format!(
                "连续成交 tick 超出连续窗：tick={tick}, cont={cont_tick}, continuous={continuous}"
            ),
        });
    }
    // u128 乘防溢出（与 desk 原实现同式）。
    let idx = u128::from(cont_tick) * u128::from(crate::observation::GAME_INTRADAY_MINUTES_PER_DAY)
        / u128::from(continuous);
    let wall = if idx < 120 {
        570 + idx
    } else if idx < 240 {
        780 + (idx - 120)
    } else {
        return Err(RuntimeError::ProtocolInvariant {
            detail: format!("游戏分钟 idx 越界：{idx}（映射域 0..240）"),
        });
    };
    u16::try_from(wall)
        .map(|minute| (minute, MinuteBarPhase::Continuous))
        .map_err(|_| RuntimeError::ProtocolInvariant {
            detail: format!("墙钟分钟越界：{wall}"),
        })
}

/// B2 分钟桶聚合（单一事实源——desk `apply_trade` 与串行安装共用）：
/// 同键合并 OHLCV（high/low 极值、close 覆盖、量/额/笔 checked 累加），
/// 新键追加。tick 单调 ⇒ 桶键单调；新键回退=结构性 bug 显式失败。
pub fn minute_bar_apply(
    bars: &mut Vec<MinuteBarFact>,
    minute_of_day: u16,
    phase: MinuteBarPhase,
    price: crate::money::Money,
    qty: u64,
) -> Result<(), RuntimeError> {
    // 价恒非负（Money 语义）；负值/转换溢出均为事实链破坏——显式报错
    // （复核修复：不静默钳 0 兜底）。
    let cents = u128::try_from(price.cents()).map_err(|_| RuntimeError::ProtocolInvariant {
        detail: format!("分钟桶成交价非法（负值或转 u128 溢出）：{}", price.cents()),
    })?;
    let turnover = cents * u128::from(qty);
    let same_bucket = bars
        .last()
        .is_some_and(|bar| (bar.minute_of_day, bar.phase) == (minute_of_day, phase));
    if same_bucket {
        let bar = bars.last_mut().expect("is_some_and 已核验");
        bar.high = bar.high.max(price);
        bar.low = bar.low.min(price);
        bar.close = price;
        bar.volume_shares = bar
            .volume_shares
            .checked_add(qty)
            .ok_or_else(|| over("分钟桶成交量溢出 u64"))?;
        bar.turnover_cents = bar
            .turnover_cents
            .checked_add(turnover)
            .ok_or_else(|| over("分钟桶成交额溢出 u128"))?;
        bar.trade_count = bar
            .trade_count
            .checked_add(1)
            .ok_or_else(|| over("分钟桶笔数溢出 u64"))?;
    } else {
        // 新键必须严格大于末键（tick 单调 ⇒ 桶键单调；回退=结构性 bug）。
        if bars
            .last()
            .is_some_and(|last| (last.minute_of_day, last.phase) >= (minute_of_day, phase))
        {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "分钟桶键回退：last={:?}, new=({minute_of_day:?}, {phase:?})",
                    bars.last().map(|b| (b.minute_of_day, b.phase))
                ),
            });
        }
        bars.push(MinuteBarFact {
            minute_of_day,
            phase,
            open: price,
            high: price,
            low: price,
            close: price,
            volume_shares: qty,
            turnover_cents: turnover,
            trade_count: 1,
        });
    }
    Ok(())
}

fn over(detail: &str) -> RuntimeError {
    RuntimeError::ProtocolInvariant {
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
mod minute_bar_wire_tests {
    use super::MinuteBarFact;
    use crate::money::Money;

    /// 旧基线 legal_trade_turnover_can_exceed_u64 的重立：合法成交额可
    /// 超 u64（4 笔×5e18 分=2e19>u64::MAX）——serde 面以十进制字符串
    /// 承载，roundtrip 逐位。
    #[test]
    fn turnover_exceeding_u64_roundtrips_as_decimal_string() {
        let fact = MinuteBarFact {
            minute_of_day: 570,
            phase: super::MinuteBarPhase::Continuous,
            open: Money::from_cents(5_000_000_000_000_000_000),
            high: Money::from_cents(5_000_000_000_000_000_000),
            low: Money::from_cents(5_000_000_000_000_000_000),
            close: Money::from_cents(5_000_000_000_000_000_000),
            volume_shares: 4,
            turnover_cents: 20_000_000_000_000_000_000_u128,
            trade_count: 4,
        };
        let value = serde_json::to_value(fact).unwrap();
        assert_eq!(value["turnover_cents"], "20000000000000000000");
        assert_eq!(
            serde_json::from_value::<MinuteBarFact>(value).unwrap(),
            fact
        );
        // 非规范形态显式拒绝（旧基线 minute_wire_rejects 形态）。
        let mut bad = serde_json::to_value(fact).unwrap();
        bad["turnover_cents"] = serde_json::json!(1);
        assert!(serde_json::from_value::<MinuteBarFact>(bad).is_err());
    }
}

/// u128 的十进制字符串 serde 约定（旧 wire 契约：成交额可超 u64，
/// JS Number 不安全——字符串承载；对齐 `crate::u64_decimal` 同式）。
mod u128_decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u128, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u128, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse::<u128>()
            .map_err(serde::de::Error::custom)
    }
}

/// 单股上一收束点公共态（协调者广播快照元素；字段对齐 `strategy::StockView`）。
#[derive(Clone, Debug, PartialEq)]
pub struct StockPublic {
    /// 已收束的申报窗虚拟参考价（分）和虚拟匹配量（股）。无价不合成。
    pub opening_indicative: Option<(i64, u64)>,
    /// 最新价（分）。
    pub last_price: i64,
    /// 交易部权威参考收盘价（分）。
    pub last_close: i64,
    /// 买一（分；空簿 None）。
    pub best_bid: Option<i64>,
    /// 卖一（分；空簿 None）。
    pub best_ask: Option<i64>,
    /// 本观察版本允许的最高买入限价（涨停 ∧ 笼子交集）。
    pub max_buy_price: i64,
    /// 本交易日的涨停价（符号价 purse 最坏情况基准）。
    pub daily_upper_limit: i64,
    /// 本交易日的跌停价（ADR-0022：Lowest 买等效跌停限价单——purse
    /// 按跌停预留即足够；Sol 复审修复 4）。
    pub daily_lower_limit: i64,
    /// 本观察版本允许的最低卖出限价。
    pub min_sell_price: i64,
    /// 最近 N 个 tick 收盘价（分）。
    pub recent_prices: Vec<i64>,
    /// 已完成标准交易分钟收盘（绝对分钟, 分）——P1-6 起带绝对键。
    pub minute_closes: Vec<(u64, i64)>,
    /// 当日分钟K桶（B2：真实成交聚合——零成交分钟不造 bar；Arc 共享
    /// 随发布/安装零深拷贝，成交轮 view 重建才换新）。
    pub minute_bars: std::sync::Arc<Vec<MinuteBarFact>>,
    /// D3a-2 观察基：已完成日 K（**不过滤**——行为路径口径同
    /// retained_behavior_daily_closes_history；尾部 250 窗）。不含活动 K。
    pub daily_bars: Vec<(i64, i64, i64, i64, u64)>,
    /// 当日活动 K（存在即有；volume>0 时供 current_day_open/技术面样本）。
    pub daily_active: Option<(i64, i64, i64, i64, u64)>,
    /// candle 退役刀 1（观察面扩字段）：当日活动 K 的累计成交额（分）
    /// ——desk 侧 market.turnover_today 同源（DeskCandles active 8 元组
    /// 第 7 位同值）；install_candles 的 trade_stats 源。
    pub daily_active_turnover_cents: i64,
    /// candle 退役刀 1：当日活动 K 的累计成交笔数——market.trade_count
    /// 同源（8 元组第 8 位同值）。
    pub daily_active_trade_count: u64,
    /// 已完成日总数（绝对索引基——trading_day = total−kept+offset）。
    pub daily_total_completed: u64,
    /// 历史累计 traded 日数（volume>0——技术面 valid_sample_count 口径）。
    pub daily_total_traded: u64,
    /// 日累计成交量（股）。
    pub volume_today: u64,
    /// 前五档买卖失衡 [-1,1]。
    pub order_book_imbalance: f64,
    /// D5 attention 公开可见性门禁：收盘竞价公开截点（老单 serial<
    /// 截点公开；连续段=0）——session 侧公开投影的截点源。
    pub public_cutoff_serial: u64,
    /// 买盘深度前五档（价高→低，每价聚合总量；TickFrame MarketSnap 映射）。
    pub depth_bids: Vec<(i64, u64)>,
    /// 卖盘深度前五档（价低→高）。
    pub depth_asks: Vec<(i64, u64)>,
}

impl StockPublic {
    /// 当日尚无真实成交时，以昨收／除权参考价观察和估值，保留 last_price 原始成交事实。
    pub fn observation_price(&self) -> i64 {
        if self.daily_active_trade_count == 0 {
            self.last_close
        } else {
            self.last_price
        }
    }
}

/// tick 广播快照（批 4：附带全股上一收束点公共态，组端只读；批 8b 起
/// stocks 经 Arc 共享——广播免逐组 clone）。
#[derive(Clone, Debug, PartialEq)]
pub struct TickSnapshot {
    /// 同次 Start 前由真实 Session 公司事实生产；只读 cut，不进入账本或存档。
    pub repurchase_eligibility:
        std::collections::BTreeMap<crate::plans::PlanId, RepurchaseEligibility>,
    /// 同拍唯一 owner 的 before/after 时钟，Continue 复用同一 Arc。
    pub calendar: std::sync::Arc<super::MarketTickContext>,
    /// 当前 tick。
    pub tick: u64,
    /// 市场分钟数。
    pub market_minute: u32,
    /// 当前自然日（D3a-2c 件2：组线程组装 RootReadContext 的时间面——
    /// 自然日与交易日计数分离，不能从 tick 推导，由协调者自会话同步）。
    pub civil_date: crate::calendar::CivilDate,
    /// 全股公共态（下标=StockIdx）。
    pub stocks: std::sync::Arc<Vec<StockPublic>>,
}

/// 公司域权益（日结 AdminBatch 条目；组端按可逆日志落账）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminRight {
    /// 现金股利入账（除权除息后；单位分）。
    CashDividend {
        /// 组内名册下标。
        local: LocalIdx,
        /// 来源股（诊断面）。
        stock: StockIdx,
        /// 派息金额（分，正）。
        amount: i64,
    },
    /// 送转股到账（可卖——A 股送转股上市日可卖，不入 T+1 冻结；登记简化）。
    ShareSplit {
        /// 组内名册下标。
        local: LocalIdx,
        /// 来源股。
        stock: StockIdx,
        /// 送转股数（正）。
        bonus_qty: u64,
    },
    /// 权益扣税（现金扣减，如送转个税差别化扣缴）。
    WithholdingTax {
        /// 组内名册下标。
        local: LocalIdx,
        /// 来源股。
        stock: StockIdx,
        /// 扣税额（分，正）。
        amount: i64,
    },
}

/// 单个 live World 内的行政事务编号；不进入存档或 PlanId 分配。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AdminTransactionId(pub(crate) u64);

/// 构造期从实际 AccountBook 与公司目录派生的专户身份；不证明方案已批准。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AdminTreasuryBinding {
    pub owner: Owner,
    pub account: crate::AccountId,
    pub issuer: crate::company::CompanyId,
    pub stock: StockIdx,
}

/// Created 引用只在本组原 flat operations 中有效，不是持久身份或第二个 allocator。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminPlanReference {
    Existing(crate::plans::PlanId),
    CreatedInThisPrepare { operation_index: u32 },
}

/// 只表达明确输入的限制来源；未知事实不能转成 Clear。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepurchaseMaterialRestriction {
    Clear,
    Restricted,
    NotModelled,
}

/// 现场资格来自 Session 的完整 Simple 状态与本拍同源 CivilInstant。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepurchaseEligibility {
    pub as_of: crate::CivilInstant,
    pub issuance_in_progress: Option<bool>,
    pub material_restriction: RepurchaseMaterialRestriction,
    pub announced: bool,
}

/// 不含公司 event 字符串的不可变执行读面；金额为 Money 分，数量为当前单位股数。
/// 已消费基线只能由唯一公司 book 重放，组不得自增另一份 spent/remaining。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepurchaseExecutionProjection {
    pub account: crate::AccountId,
    pub issuer: crate::company::CompanyId,
    pub stock: StockIdx,
    pub announced: bool,
    pub announced_on: crate::calendar::CivilDate,
    pub window_start_on: crate::calendar::CivilDate,
    pub window_deadline_on: crate::calendar::CivilDate,
    pub exchange: crate::calendar::CalendarExchange,
    pub purpose: crate::company::issuer_repurchase::RepurchasePurpose,
    pub funding_amount: crate::Money,
    pub price_cap: crate::Money,
    pub max_shares: u64,
    pub unit_as_of: crate::calendar::CivilDate,
    pub unit_revision: u64,
    pub book_through_cursor: u64,
    pub book_gross: crate::Money,
    pub book_fees: crate::Money,
    pub recycled: crate::Money,
    pub inventory_shares: u64,
    pub last_order_day: Option<crate::calendar::CivilDate>,
    pub eligibility_revision: u64,
    pub eligibility_as_of: crate::calendar::CivilInstant,
    /// None 表示尚无可信发行实施 source；不能解释为允许执行。
    pub issuance_in_progress: Option<bool>,
    pub material_restriction: RepurchaseMaterialRestriction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepurchaseProjectionInput {
    pub local: LocalIdx,
    pub stock: StockIdx,
    pub issuer: crate::company::CompanyId,
    pub execution_plan: AdminPlanReference,
    pub projection: RepurchaseExecutionProjection,
}

/// 外层只负责按真实组路由；每组 reference 继续指该组原 operations 的绝对下标。
#[derive(Clone, Debug)]
pub struct RepurchasePreparePayload {
    pub groups: Vec<(GroupIdx, Vec<RepurchaseProjectionInput>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedRepurchasePlan {
    pub group: GroupIdx,
    pub operation_index: u32,
    pub local: LocalIdx,
    pub stock: StockIdx,
    pub issuer: crate::company::CompanyId,
    pub plan_id: crate::plans::PlanId,
}

/// 已由交易部真实回流并经组端校验的有序来源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepurchasePreparedFact {
    pub cursor: u64,
    pub tick: u64,
    pub round: u32,
    pub source: super::RepurchaseSourceFact,
}

/// Prepare 时的只读来源快照；读取本身不确认或删除尾流。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepurchasePreparedSource {
    pub consumed_cursor: u64,
    pub tail_cursor: u64,
    pub facts: Vec<RepurchasePreparedFact>,
    pub child_active: bool,
}

/// 只在 Prepare 回执携带；完整 book 保留历史及唯一 OwnerSequence。
#[derive(Clone, Debug)]
pub struct PreparedRepurchaseResult {
    pub sources: std::collections::BTreeMap<crate::plans::PlanId, RepurchasePreparedSource>,
    pub book: crate::plans::PlanBook,
    pub created: Vec<CreatedRepurchasePlan>,
    /// 本次输入行解析后的完整字段集合，keys 恰为本次 touched 计划；组权威仍保留全部投影。
    pub projections:
        std::collections::BTreeMap<crate::plans::PlanId, RepurchaseExecutionProjection>,
}

/// 已由上层确定合法到账时点的数值操作，金额为分、数量为股。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminOperation {
    /// 来源已完整确认、资金精确回收且无残票后，关闭 canonical 公司计划。
    CloseIssuerRepurchase {
        local: LocalIdx,
        stock: StockIdx,
        execution_plan: crate::plans::PlanId,
    },
    /// 必须在同一次 Prepare 中配对一次正额 Credit 和完整执行读投影。
    OpenIssuerRepurchase {
        local: LocalIdx,
        stock: StockIdx,
        issuer: crate::company::CompanyId,
    },
    /// Simple 已批准回购的合成预算；批准与精确额度仍须由同事务 inspect 核验。
    SyntheticBudgetCredit {
        local: LocalIdx,
        stock: StockIdx,
        execution_plan: AdminPlanReference,
        amount: i64,
    },
    /// 回收本计划的精确未用预算；不得按共享账户现金推断回收额。
    SyntheticBudgetRecycle {
        local: LocalIdx,
        stock: StockIdx,
        execution_plan: crate::plans::PlanId,
        amount: i64,
    },
    /// 配股缴款只扣本人raw可用现金，金额为分。
    PaymentDebit {
        local: LocalIdx,
        stock: StockIdx,
        amount: i64,
    },
    /// 配股失败仅退回实缴本金，金额为分。
    SubscriptionRefund {
        local: LocalIdx,
        stock: StockIdx,
        amount: i64,
    },
    /// 新股按实缴总额增加成本，不重复扣款或增加买入冻结。
    SharesWithCost {
        local: LocalIdx,
        stock: StockIdx,
        qty: u64,
        subscription_cost: i64,
    },
    CashDividend {
        local: LocalIdx,
        stock: StockIdx,
        amount: i64,
    },
    ShareSplit {
        local: LocalIdx,
        stock: StockIdx,
        bonus_qty: u64,
    },
    WithholdingTax {
        local: LocalIdx,
        stock: StockIdx,
        amount: i64,
    },
    ShareReduction {
        local: LocalIdx,
        stock: StockIdx,
        qty: u64,
    },
}

impl AdminOperation {
    pub(crate) fn coordinates(self) -> (LocalIdx, StockIdx) {
        match self {
            Self::CloseIssuerRepurchase { local, stock, .. }
            | Self::OpenIssuerRepurchase { local, stock, .. }
            | Self::SyntheticBudgetCredit { local, stock, .. }
            | Self::SyntheticBudgetRecycle { local, stock, .. }
            | Self::PaymentDebit { local, stock, .. }
            | Self::SubscriptionRefund { local, stock, .. }
            | Self::SharesWithCost { local, stock, .. }
            | Self::CashDividend { local, stock, .. }
            | Self::ShareSplit { local, stock, .. }
            | Self::WithholdingTax { local, stock, .. }
            | Self::ShareReduction { local, stock, .. } => (local, stock),
        }
    }
}

/// 单个真实观察点携带构造期 catalog 中全部 live StockId 的同源 as-of 输入。
/// 逐股日期、行情、发行人/spec 必须完整，不随个人 cadence 缩小；publication 不创建观察点。
#[derive(Clone, Debug)]
pub struct InformationObservation {
    pub clock: super::InformationClockContext,
    pub through: crate::calendar::CivilInstant,
    pub as_of_anchors: std::collections::BTreeMap<
        crate::StockId,
        crate::observation::information_clock::InformationTradingAnchor,
    >,
    pub market: std::sync::Arc<crate::strategy::MarketView>,
    pub company_facts: std::sync::Arc<crate::company::CompanyReadFacts>,
    /// CivilDayEnd 在同一私有候选内完成获知后裁剪两类记忆；普通观察不改变裁剪时点。
    pub memory_retention: InformationMemoryRetention,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InformationMemoryRetention {
    Preserve,
    CivilDayEnd,
    CivilDayEndWithPlanArchive,
}

/// Some 即有信息作用域；observation=None 仍向全部 live 组安装库及 current facts。
/// 首片仅支持同事务最终资产 working 对应的一个真实观察点；不承诺多 hook civil 原子性。
/// observation=None 不要求 market/day，不声称发生过本人观察。
#[derive(Clone, Debug)]
pub struct InformationPreparePayload {
    /// 仅本次 Admin 的股份单位转换；必须绑定同次真实 Desk 除权请求。
    pub price_unit_changes: Vec<DeskExRightsRequest>,
    pub library: std::sync::Arc<crate::information::PublicLibrary>,
    pub current_facts: std::sync::Arc<crate::company::CompanyReadFacts>,
    pub observation: Option<InformationObservation>,
}

/// 个人快照含未变字段；按实际组内 local、AccountId 返回，不广播全局 local。
#[derive(Clone, Debug)]
pub struct PreparedInformationResult {
    pub personals: Vec<(
        LocalIdx,
        crate::AccountId,
        super::world::BeliefParticipantSnapshot,
    )>,
    pub observed_through: Option<crate::calendar::CivilInstant>,
    pub library: std::sync::Arc<crate::information::PublicLibrary>,
    pub current_facts: std::sync::Arc<crate::company::CompanyReadFacts>,
}

/// 信息 prepare 的缺事实、身份与观察顺序拒绝，均发生在 commit 前。
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum InformationPrepareError {
    #[error("缺少逐股 information anchor：{stock:?}")]
    MissingInformationAnchor { stock: crate::StockId },
    #[error("缺少 as-of 行情：{stock:?}")]
    MissingMarket { stock: crate::StockId },
    #[error("观察行情 tick 与组静点不一致：expected={expected}, actual={actual}")]
    MarketTickMismatch { expected: u64, actual: u64 },
    #[error(transparent)]
    CompanyFacts(#[from] crate::company::CompanyReadFactsError),
    #[error("个人态或名册不一致：{detail}")]
    Identity { detail: String },
    #[error("观察点不得倒退已提交水位")]
    ObservationOrder,
    #[error("单点观察 facts 与 commit current facts 不一致")]
    ObservationFactsMismatch,
    #[error("信息重估失败：account={account:?}，{detail}")]
    Revaluation {
        account: crate::AccountId,
        detail: String,
    },
}

/// 每个公共阶段在本组的操作数；原 typed operands 仍只保留在 flat operations。
#[derive(Clone, Debug)]
pub(crate) struct AdminStageLayout {
    pub counts: Vec<usize>,
    pub tax_stages: std::collections::BTreeSet<u32>,
}

/// 仅在对应 working 的 checked apply 成功后记录原 flat 位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparedAdminOperationPosition {
    pub stage_index: u32,
    pub operation_index: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedTaxStageAccounts {
    pub stage_index: u32,
    pub accounts: Vec<(
        LocalIdx,
        std::sync::Arc<super::group::GroupAccount>,
        std::sync::Arc<super::group::GroupAccount>,
    )>,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedGroupAdminStages {
    pub operation_indices: Vec<PreparedAdminOperationPosition>,
    pub tax_stages: Vec<PreparedTaxStageAccounts>,
}

/// 组端账户候选；locals 递增且只含本事务触达账户。
#[derive(Clone, Debug)]
pub struct AdminGroupCandidate {
    pub(crate) mirror_domains: super::source::MirrorDomains,
    pub(crate) stages: Option<PreparedGroupAdminStages>,
    pub information: Option<PreparedInformationResult>,
    pub repurchase: Option<PreparedRepurchaseResult>,
    pub group: GroupIdx,
    pub accounts: Vec<(LocalIdx, std::sync::Arc<super::group::GroupAccount>)>,
    pub state_hash: u64,
}

/// 除权参考价由发行候选计算；交易部校验同一收盘来源后才允许提交。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeskExRightsRequest {
    pub stock: StockIdx,
    pub expected_last_close: i64,
    pub reference_price: i64,
}

/// 交易部从真实行情准备的除权公开视图。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DeskExRightsCandidate {
    pub request: DeskExRightsRequest,
    pub view: StockPublic,
}

/// 只在同步行政作用域内交付，不代表已经向宿主发布。
#[derive(Clone, Debug)]
pub struct AdminCandidate {
    pub id: AdminTransactionId,
    pub groups: Vec<AdminGroupCandidate>,
    pub(crate) desks: Vec<DeskExRightsCandidate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminPhase {
    Prepare,
    Commit,
    Abort,
}

/// 仅短 fixture 使用；经真实组通道设置，生产构建无此类型。
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminFault {
    StagePrepareCorruption(u8),
    RepurchasePrepareCorruption(u8),
    RepurchaseInControlReceipt,
    Panic(std::sync::Arc<String>),
    WrongId,
    WrongGroup,
    WrongLocals,
    Missing,
    Duplicate,
}

/// 自动市场日终持有已提交原始 TickArc；手动日终只持有同 owner 的 DayArc。
#[derive(Clone, Debug)]
pub enum DayEndCalendar {
    MarketTick(std::sync::Arc<super::MarketTickContext>),
    ManualDayEnd(std::sync::Arc<super::MarketDayContext>),
}

impl PartialEq for DayEndCalendar {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::MarketTick(a), Self::MarketTick(b)) => std::sync::Arc::ptr_eq(a, b),
            (Self::ManualDayEnd(a), Self::ManualDayEnd(b)) => std::sync::Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for DayEndCalendar {}

impl DayEndCalendar {
    pub(crate) fn day(&self) -> &std::sync::Arc<super::MarketDayContext> {
        match self {
            Self::MarketTick(tick) => tick.day(),
            Self::ManualDayEnd(day) => day,
        }
    }
}

/// 日结指令（F §6.2 步骤 2/3）：组端 Drain 回流落账 → T+1 解冻 → 权益落账
/// （全部记逆操作，日结失败可整体冲回）→ 回执 GroupDayDone。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayEndDirective {
    /// 发送方认证的实际自然日期；接收方须与绑定 owner 共同校验。
    pub civil_date: crate::calendar::CivilDate,
    /// 显式区分市场末拍与手动日终，不用共享 day 代替本股时钟。
    pub calendar: DayEndCalendar,
    /// 日终 tick（本交易日最后一 tick）。
    pub tick: u64,
    /// 交易日序号。
    pub day: u32,
    /// 本组权益批次（公司域事务产出）。
    pub rights: Vec<AdminRight>,
}

/// 错路由测试见证：来自真实扣资后的组缓冲，不伪造 purse 或账户余额。
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct MisroutedOpsForTest {
    pub tick: u64,
    pub round: u32,
    pub source_stock: StockIdx,
    pub target_stock: StockIdx,
    pub ops: Vec<DeskIn>,
    pub accounts: Vec<std::sync::Arc<super::group::GroupAccount>>,
}

/// 发送故障测试见证：真实扣资后、原最终 flush 前的完整缓冲与账户。
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct GroupFlushWitnessForTest {
    pub tick: u64,
    pub round: u32,
    pub stock: StockIdx,
    pub ops: Vec<DeskIn>,
    pub accounts: Vec<std::sync::Arc<super::group::GroupAccount>>,
}

/// 组线程收件消息（coordinator 的控制消息与交易部的实体批次共用一个 mpsc；
/// FIFO + 收束因果序保证批次先于下一 Start 被处理）。
pub(crate) enum GroupIn {
    /// 行政静点操作；事务生命周期不进入普通 tick 日志。
    AdminPrepare {
        id: AdminTransactionId,
        operations: Vec<AdminOperation>,
        stage_layout: Option<AdminStageLayout>,
        information: Option<InformationPreparePayload>,
        information_clock: Option<super::world::AuthenticatedInformationClock>,
        repurchase: Option<Vec<RepurchaseProjectionInput>>,
    },
    AdminCommit {
        id: AdminTransactionId,
    },
    AdminAbort {
        id: AdminTransactionId,
    },
    #[cfg(test)]
    AdminFaultForTest {
        phase: AdminPhase,
        fault: AdminFault,
    },
    /// 仅下一轮最终 flush 搬移一批真实 Ops；各股 final marker 仍按原协议各一次。
    #[cfg(test)]
    MisrouteOpsOnceForTest {
        from: StockIdx,
        to: StockIdx,
        witness: std::sync::mpsc::Sender<MisroutedOpsForTest>,
        after_final_flush: std::sync::mpsc::Receiver<()>,
    },
    /// 仅测试：本组各股 final 全部真实发送成功后才发一次信号。
    #[cfg(test)]
    SignalFinalFlushOnceForTest {
        sent: std::sync::mpsc::Sender<()>,
    },
    /// 仅测试：断开本组已有的交易部 sender clone，保留 World 的 Start 通道。
    #[cfg(test)]
    DisconnectDeskSenderForTest {
        stock: StockIdx,
        witness: std::sync::mpsc::Sender<GroupFlushWitnessForTest>,
        after_final_flush: std::sync::mpsc::Receiver<()>,
    },
    /// tick 开始：隐式转正上一 tick（落账 staging 后丢弃可逆日志）+ 本轮决策。
    Start {
        /// tick 编号。
        tick: u64,
        /// 广播快照。
        snapshot: std::sync::Arc<TickSnapshot>,
    },
    /// 同 tick 续行轮：组先落账本轮实体（记逆操作，Abort 可冲回）再续行决策。
    Continue {
        /// tick 编号。
        tick: u64,
        /// 轮次。
        round: u32,
    },
    /// 交易部实体批次（进 staging，Start/Continue 时落账）。
    Batch(DeskBatch),
    #[cfg(test)]
    EchoTickForTest,
    /// 撤销 working overlay，回到上一收敛态（可逆日志逆序回放 + 清 staging）。
    Abort {
        /// 被撤销的 tick。
        tick: u64,
    },
    /// 仅撤销 Seal 之后的日结增量，不得倒放已发布的普通 tick。
    AbortDayEnd {
        tick: u64,
    },
    /// 日结相位（F §6.2）：Drain 回流落账 → T+1 解冻 → AdminBatch 权益落账
    /// （全部进可逆日志）→ GroupDayDone 回执。
    DayEnd(Box<DayEndDirective>),
    /// 关停：上交 `GroupFinal` 后退出。
    Shutdown,
    /// 外部计划注入（翻转批玩家意图路由：协调者/驱动器向组注入本 tick
    /// 计划——消费一次即清）。
    /// 玩家外部意图路由（D2；D5 终程补 Cancel 面）：下单计划+定向撤单
    ///（OrderId 低 48 位=desk serial——组端直转 DeskIn::Cancel）。
    ExternalPlan {
        ops: Vec<super::decision::PendingOp>,
        cancels: Vec<(super::LocalIdx, super::StockIdx, u64)>,
    },
    /// 一级市场 ETF 实物申购/赎回（含涨停股现金替代）原子持仓与现金划转；
    /// 按 A 股 ETF 实时申赎规则，贷记份额当日可卖，扣减份额同步裁剪 `frozen_today <= shares`。
    ApplyEtfInKindTransfer {
        local: super::LocalIdx,
        /// `(stock, qty_delta, cost_delta_cents)`：负数扣减、正数贷记。
        transfers: Vec<(super::StockIdx, i64, i64)>,
        /// 现金替代变动（分）：负数表示申购向托管专户实缴现金替代，正数表示赎回退还现金替代。
        cash_delta_cents: i64,
    },
    /// 观察基读面（D3a-1：price_paths 上行——计划链端口径/测试面）。
    EchoObservations,
    /// 信念个人态读面（D3a-2b：构造投影同源校验/后续驱动面）。
    EchoBelief,
    /// 已验证静点的完整个人态读取；不消费 dirty/pending。
    EchoPersonalFull {
        source: super::source::WorldMirrorSource,
    },
    /// 静点只读捕获当前共同输入及最后成功观察，不消费 dirty/pending。
    EchoInformationHandover {
        source: super::source::WorldMirrorSource,
    },
    /// 仅 prepared 世界首个 Start 前安装完整初值；不是常态 INFO 或 Admin。
    InstallInitialInformationHandover {
        source: super::source::WorldMirrorSource,
        roster: Vec<(crate::AccountId, bool)>,
        handover: super::information_handover::GroupInformationHandover,
        library: std::sync::Arc<crate::information::PublicLibrary>,
        facts: std::sync::Arc<crate::company::CompanyReadFacts>,
        accounts: Vec<(crate::AccountId, super::group::GroupAccount)>,
        personals: Vec<(
            crate::AccountId,
            Option<super::world::BeliefParticipantSnapshot>,
        )>,
        /// 完整移交的内部 (next_due, seed)；不使用 EchoAttention 的布局编码。
        attention: Vec<(crate::AccountId, u64, u64)>,
        inherited_calendar: Option<super::world::InheritedCalendarCommit>,
    },
    /// 信息投递（Belief-1b·下：稀疏——仅披露 tick 下行。携带库 Arc
    /// 刷新+per-NPC 注意力**镜像快照**（candidate 域=组权威值，见
    /// 设计注记）+issuer/spec 快照+时刻。组内纯函数推进，上行仅
    /// information 域回写）。
    InformationDelivery {
        /// 观察时刻（披露相位）。
        now: crate::calendar::CivilInstant,
        /// 本次真实 Calendar 来源与完整逐股锚。
        clock: super::world::AuthenticatedInformationClock,
        /// 库刷新（Arc 共享——稀疏）。
        library: std::sync::Arc<crate::information::PublicLibrary>,
        /// per-NPC（组内下标, AccountId, 注意力镜像快照——AccountId
        /// 供纯函数的获知登记/错误上下文；id_map 在驱动器侧）。
        attentions: Vec<(
            LocalIdx,
            crate::AccountId,
            crate::session::NpcAttentionState,
        )>,
    },
    /// 计划簿生产通道（D3a-2c 件5：组内 PlanBook 上行——plans_debug
    /// 投影源）。⑤b 收袋刀：组端 dirty 门控——簿未变时回空簿（驱动器
    /// 「空簿不覆盖」使 session 镜像保持现值==未变组簿，等价已论证）；
    /// 读面（幂等全量）用 [`Self::EchoPlansFull`]。
    EchoPlans,
    /// 计划簿读面（⑤b）：无条件全量上行——不受生产通道 dirty 门控
    /// 影响（测试/诊断读面幂等合同保持；同 collect_group_attention
    /// 全量面 vs EchoAttentionSparse 生产面的分离先例）。
    EchoPlansFull,
    /// 行政静点只读真实来源，不确认 cursor。
    EchoRepurchase,
    /// 受理事实下行（Sol 整改注入通道配套：desk 的 Accepted lifecycle
    /// 经协调者转发组——受理即身份（OrderRef 合成），不等首笔 fill；
    /// 生产通道非测试面）。
    #[expect(
        dead_code,
        reason = "当前生产以 AcceptedBatch 批发但保留单条受理载荷及 group consumer 的 adopt 语义"
    )]
    ChildAccepted {
        /// 股索引。
        stock: StockIdx,
        /// 挂单所有者。
        owner: Owner,
        /// desk 本地序号（OrderRef.1——身份合成输入）。
        order_serial: u64,
    },
    /// 受理事实**按组批发**下行（P1-A 性能修复：逐笔×全组广播在
    /// lifecycle≈数百条/tick×组数时产生数千次通道唤醒，协调者单线程
    /// 满负荷成为 wall 关键路径——见 .tmp/perf-p0-diff-profile.md）。
    /// 语义等价约定：entries 保持该轮 desk_lifecycle 原序、只含
    /// owner.0==接收组的条目；组侧逐条走与 [`GroupIn::ChildAccepted`]
    /// 完全相同的消费路径（Observed 记录+adopt）——"每轮受理在
    /// Continue 前到达"的 Sol 三审时序裁决不变（D3a sol3_continuation
    /// 守卫测试仍绿）。
    AcceptedBatch {
        /// 本组真实入簿回报，保留委托方向和限价供本人复核。
        entries: Vec<DeskLifecycleFact>,
    },
    /// D3b 件 5：个人态注入通道（cfg(test)）——restructure fixture 的
    /// 组内等价（session 版 personal.install 的下行面；组权威个人态
    /// 覆盖+Personal undo 可逆，Abort 冲回后需重发）。
    #[cfg(test)]
    InstallPersonal {
        /// 组内名册下标。
        local: super::LocalIdx,
        /// 完整个人态快照（六件）。
        snapshot: super::world::BeliefParticipantSnapshot,
    },
    /// D3b 复审注入通道（cfg(test)）：直接向组簿施加计划事件
    ///（Paused/Revised/Terminated 等——restructure fixture 的组内
    /// 等价；PlanEvent 语义由 plan_book.apply 权威承载，可逆日志覆盖）。
    #[cfg(test)]
    ApplyPlanEvents {
        /// (计划 id, 事件) 序列——逐条 apply，失败显式上报。
        events: Vec<(crate::plans::PlanId, crate::plans::PlanEvent)>,
    },
    /// D5 #4 fixture 通道（cfg(test)）：显式推远 next_due（组权威调度面
    /// 的测试控制——"无 due tick"形态构造；效果入可逆日志，Abort 冲回
    /// 后指令失效需重发）。
    #[cfg(test)]
    DeferDueForTest {
        /// 组内名册下标。
        locals: Vec<super::LocalIdx>,
        /// 目标 tick（next_due=max(现值, 目标)——只推远不提前）。
        tick: u64,
    },
    /// 测试控制面（Sol 中点整改注入通道——cfg(test) 语义）：显式强制
    /// 到期指令（账户位+目标 tick；组线程验证目标晚于已转正 tick 后
    /// 前移 next_due——不每 tick 偷用 session 镜像；效果入可逆日志，
    /// Abort 冲回后指令失效需重发）。
    #[cfg(test)]
    ForceDue {
        /// 组内名册下标。
        locals: Vec<super::LocalIdx>,
        /// 目标 tick（组验证 > 已转正 tick）。
        tick: u64,
        /// D5 #2：强制观察（绕 observe 门仍消费 rng 续流+wait 采样——
        /// fixture 的"到期即决策"语义；生产 force 无此面）。
        ensure_observe: bool,
    },
    /// D3b 件 4 fixture 通道（cfg(test)）：复审候选注入——chain_
    /// restructure 测试的 drive_once(人工 assessments) 组内等价
    ///（session 版 collect_plan_lifecycle_actions 直调的输入面；组内
    /// 复审块+开仓循环用注入值替代 observe 产物，一次消费即清）。
    #[cfg(test)]
    InjectReviewAssessments {
        /// 目标账户（组侧经投影名册映射位）。
        account: crate::AccountId,
        /// 注入候选（与 observe 的 lifecycle_assessments 同构）。
        assessments: std::collections::BTreeMap<crate::StockId, crate::plans::CandidateAssessment>,
    },
    /// D3b 件 4 fixture 通道（cfg(test))：组簿测试变换——session 侧
    /// restore_child_remaining_qty/record_child_fill 等手工簿推进的组内
    /// 等价（镜像簿写入组权威不感知；变换经簿快照 undo 可逆）。
    #[cfg(test)]
    MutatePlanBookForTest {
        owner: crate::AccountId,
        mutate: Box<dyn FnOnce(&mut crate::plans::PlanBook) + Send>,
    },
    /// D3b 件 4 fixture 通道（cfg(test)）：观察基分钟序列注入——
    /// set_urgency_minutes 的组内等价（组观察基=observation_inputs，
    /// session 侧分钟缓存组内不感知；直改 session tick 会与世界权威
    /// 锁步漂移）。
    #[cfg(test)]
    InjectObservationMinutes {
        /// 股下标。
        stock: u16,
        /// 分钟序列（绝对分钟, 收盘分）。
        minutes: Vec<(u64, i64)>,
    },
    /// D3b 件 4 fixture 通道（cfg(test)）：belief 簿测试变换——session
    /// 侧 observe_equity 等手工 belief 面直改的组内等价（account→local
    /// 组侧经投影名册映射）。
    #[cfg(test)]
    MutateBeliefForTest {
        /// 目标账户。
        account: crate::AccountId,
        /// belief 簿变换（experience/policy 等面的闭包直施）。
        mutate: Box<dyn FnOnce(&mut crate::strategy::BeliefBook) + Send>,
    },
    /// step_frame 接轨前置约束① fixture 通道（cfg(test)）：强制本组
    /// 下一次轮上报 `continuation=true`（一次消费即清——驱动 Continue
    /// 轮的确定性触发；生产 continuation 由组内计划链上报，测试通道
    /// 只补触发面不改语义）。
    #[cfg(test)]
    ForceContinuationForTest,
    /// Seal 攻顶批 1 旋钮通道（cfg(test)）：组端分片构建的突变判别
    /// 注入（tamper=首条目 cash+1/skip_last=丢末条目）——分片内容源
    /// 与 dirty 集完整性合同的红证面；生产恒不发送。
    #[cfg(test)]
    SetSealKnobsForTest {
        /// 篡改首条目现金 +1 分。
        tamper: bool,
        /// 丢末条目（dirty 集完整性）。
        skip_last: bool,
    },
    /// 开仓派生读面（D3a-2c：组线程组装 RootReadContext+DecisionChain
    /// Observation 直调 observe——红证/读面上行；生产驱动接线随件4）。
    EchoOpenDerivation,
    /// Q2 Seal 收尾确认（终轮 converge 后由协调者广播）：组 drain 本拍
    /// 全部批次（S4 锁步不变量：协调者收齐全部 DeskReport ⇒ desk 批次
    /// 已 FIFO 入组收件箱先于 Seal）→ apply_staging 落账（S2：落账点
    /// 唯一化，从下一 Start 前移到 Seal）→ SealAck 上行。Abort 语义=
    /// tick 级可重试（worker 回滚存活，非永久关停）。
    Seal {
        /// tick 编号。
        tick: u64,
        /// 终轮轮次。
        round_final: u32,
    },
    /// 账户快照请求（驱动器纵切/测试面；生产热路径不开）。
    EchoAttention,
    /// P2-3e：稀疏注意力上行请求（生产安装段——只回本 tick 演进位
    ///（evaluate 消费过 RNG/重排 next_due 的位）；全量读面用
    /// EchoAttention 不变。B fixture due≈20-40/tick vs 名册 20000——
    /// 全量上行+逐位 get_mut 写是驱动线程 attention 面 ~10% 主源）。
    EchoAttentionSparse,
    EchoAccounts,
    /// P2-4a：账户稀疏回声请求（生产回写段——只回 dirty 集指名的账户，
    /// 驱动器按「本 tick 事实 owner ∪ 上一拍事实 owner」计算请求集；
    /// 日结 force_full 走 EchoAccounts 全量）。全量读面/调试纵切用
    /// EchoAccounts 不变。回执集与请求集的精确一致由收集端校验
    /// （缺项=RuntimeError 不静默）。
    EchoAccountsSparse {
        /// 请求的组内下标（升序去重——驱动器 dirty 扫描天然有序）。
        wanted: Vec<super::LocalIdx>,
    },
    /// K 线投影请求（驱动器回写 candle_book；轻量）。
    #[allow(
        dead_code,
        reason = "K 线请求由协调者发往交易部；组收到时须保留显式错路由错误"
    )]
    EchoCandles,
    /// D5 #4 retail 链：本拍零售决策 trace 请求（组回 RetailTraces——
    /// 驱动器投影 session.last_retail_decisions 的瞬态读面）。
    EchoRetailTraces,
}

/// D5 envelope 投影：desk 在途单快照（owner/价格/量/费用累计——
/// session 信封账本重建的输入）。P2-4b：PartialEq 供驱动器跨拍差分
///（增量维护信封账本——增/删/改三分类）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestingFact {
    pub owner: Owner,
    pub side: Side,
    pub price: i64,
    pub qty: u64,
    /// 买腿 purse（卖恒 0）。
    pub purse: i64,
    pub filled_value: i64,
    /// 累计成交数量（Sol 五审件 1：真实数量贯穿——价优下不可由
    /// filled_value 反推）。
    pub filled_qty: u64,
    pub charged_commission: i64,
    pub charged_stamp_tax: i64,
    pub charged_transfer_fee: i64,
    pub order_serial: u64,
}

/// P2-4b：信封账本增量维护的差分条目（驱动器对相邻两拍在途单快照
/// 差分产物；键=(股下标, Owner, side, order_serial)）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestingDeltaEntry {
    /// 新挂出（本拍在册、上一拍不在）。
    Added { stock: StockIdx, fact: RestingFact },
    /// 已离册（上一拍在册、本拍不在——成交清余量/撤单/到期/日终清簿）。
    Removed {
        stock: StockIdx,
        owner: super::Owner,
        side: Side,
        order_serial: u64,
    },
    /// 在册但数值面变化（部分成交改 qty/filled_value/purse/charged）。
    Changed { stock: StockIdx, fact: RestingFact },
}

/// P2-4b：一拍差分结果。full_rebuild=true 表示基线缺失（构造后首拍/
/// 红证强制）——调用方走全量重建路径并以此拍建立基线。
#[derive(Clone, Debug, Default)]
pub struct RestingDelta {
    pub full_rebuild: bool,
    pub entries: Vec<RestingDeltaEntry>,
}

impl RestingDelta {
    pub fn is_empty(&self) -> bool {
        !self.full_rebuild && self.entries.is_empty()
    }
}

/// 交易部收件消息。
#[cfg(test)]
#[derive(Debug)]
pub enum DeskFatalCleanupEventForTest {
    AbortApplied {
        stock: StockIdx,
        tick: u64,
        cur_tick: u64,
        calendar_tick: Option<u64>,
    },
    OpsDequeued {
        stock: StockIdx,
        tick: u64,
        round: u32,
        group: GroupIdx,
        final_flush: bool,
        ops_len: usize,
        cur_tick: u64,
    },
}

/// 仅具名失败拍使用的有界观察门；不替代真实消息、回滚或处理结果。
#[cfg(test)]
pub struct DeskFatalCleanupProbeForTest {
    pub tick: u64,
    pub events: std::sync::mpsc::Sender<DeskFatalCleanupEventForTest>,
    pub after_abort: std::sync::mpsc::Receiver<()>,
}

pub enum DeskMsg {
    /// 行政事务的除权参考价，Prepare 不改变交易权威。
    ExRightsPrepare {
        id: AdminTransactionId,
        request: DeskExRightsRequest,
    },
    ExRightsComplete {
        id: AdminTransactionId,
        phase: AdminPhase,
    },
    #[cfg(test)]
    InstallFatalCleanupProbeForTest(DeskFatalCleanupProbeForTest),
    /// spawn 已验证的静点；只在任何 Start 前绑定一次 source owner。
    BindCalendar {
        day: std::sync::Arc<super::MarketDayContext>,
    },
    /// D5 envelope 投影：在途单快照请求（desk 回 DeskResting）。
    EchoResting,
    /// tick 起点（D4：协调者在组 Start 前广播——交易部每 tick 必推进
    /// begin_tick：到期撤销/开盘清算/行情快照不再依赖"本 tick 恰有 Ops
    /// 到达"，相位计时（ExpiryShadow/StockProcessing）每 tick 有 span）。
    Start {
        /// tick 编号。
        tick: u64,
        /// Session 预先验证的同拍上下文。
        calendar: std::sync::Arc<super::MarketTickContext>,
    },
    /// 一组本轮的一批操作。`final_flush` = 该组本轮最后一批（可空——提交完成标记）；
    /// 交易部收齐全部组的 final_flush 即本轮撮合输入完毕（先 flush 实体批次再上报）。
    Ops {
        /// tick 编号。
        tick: u64,
        /// 轮次。
        round: u32,
        /// 发方组索引。
        group: GroupIdx,
        /// 操作批次。
        ops: Vec<DeskIn>,
        /// 本组本轮提交标记。
        final_flush: bool,
    },
    /// 撤销 working overlay（撤销日志逆序回放 + 清实体出口缓冲）。
    Abort {
        /// 被撤销的 tick。
        tick: u64,
    },
    /// 仅撤销已经开始的 Drain；未进入日结的交易部保留普通 tick。
    AbortDayEnd { tick: u64 },
    /// 市场日终只消费本日最后一拍已完成的同 owner DayContext。
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "保留携带同 owner DayContext 的 typed 日终入口，交易部仍执行完整来源校验"
        )
    )]
    DrainMarket {
        tick: u64,
        day: std::sync::Arc<super::MarketDayContext>,
    },
    /// 显式关停/旧 raw fixture 清簿；不得猜作新市场会话。
    Drain,
    /// 关停：上交 `DeskFinal` 后退出。
    Shutdown,
    /// K 线投影请求（驱动器回写 candle_book）。
    EchoCandles,
}

/// pending 门在分派 Start 前采集的来源事实；不改变原 RuntimeError 类型。
#[derive(Clone, Debug)]
pub struct PendingStartRejection {
    pub group: GroupIdx,
    pub tick: u64,
    pub prior_tick: u64,
    pub calendar: std::sync::Arc<super::MarketTickContext>,
    pub error: RuntimeError,
}

/// worker → 协调者的上行消息；panic payload 的 Debug 不展开载荷。
pub(crate) enum UpMsg {
    /// 同一个行政事务的交易部除权回执。
    DeskAdminReceipt {
        id: AdminTransactionId,
        stock: StockIdx,
        phase: AdminPhase,
        result: Result<DeskExRightsCandidate, RuntimeError>,
    },
    /// 仅 pending 门在分派 Start 前产生；该组尚未发送本轮任何 Ops 或 final。
    PendingStartRejected(PendingStartRejection),
    /// 三阶段显式回执；Prepare 业务拒绝不终止 worker。
    AdminReceipt {
        id: AdminTransactionId,
        group: GroupIdx,
        phase: AdminPhase,
        result: Result<AdminGroupCandidate, RuntimeError>,
    },
    /// actor 完成日结专用撤销后确认；desk 确认构成组撤销的数据面屏障。
    DayEndAborted { who: WorkerId, tick: u64 },
    #[cfg(test)]
    GroupTickForTest {
        group: GroupIdx,
        tick: u64,
        committed_tick: u64,
    },
    /// D5 envelope 投影：在途单快照回执（附 desk 真实 next_serial——
    /// Sol 四轮修复：序号游标贯通存档恢复，空簿也保留已耗序号）。
    DeskResting {
        stock: StockIdx,
        orders: Vec<RestingFact>,
        next_serial: u64,
    },
    /// 组线程本轮报告（每轮一条）。
    GroupReport(GroupReport),
    /// 交易部本轮报告（每轮一条，实体批次已先于此发出）。
    DeskReport(DeskReport),
    /// 日终清簿完成（fee_sink 日结上交 + 行情快照供候选投影）。
    DeskDrained {
        /// 完成清簿的交易部。
        stock: StockIdx,
        /// 费用桶累计（守恒审计：日结上交）。
        fee_sink: i64,
        /// 日终最新价（昨收基准）。
        last_price: i64,
        /// 清算、清余单及桶提取后的下一 Start 决策观察基；不单独发布 PublishedTick。
        drained_view: std::sync::Arc<StockPublic>,
        /// 清簿撤单事实（OrderCanceled 映射输入）。
        drained_lifecycle: Vec<DeskLifecycleFact>,
        /// Sol 六审段 1.2 取证修复：日结 Drain 的收盘竞价清算事实
        ///（末拍 AuctionTick/AuctionCompleted——此前 Drain 只上行
        /// lifecycle，竞价事实无人收集）。
        drained_auction: Vec<DeskAuctionFact>,
        /// B2：当日分钟K桶（roll_day 清桶前的唯一窗口——保留历史冻结
        /// 的数据源；desk 应答后桶随下一 tick 日界重置）。
        drained_minute_bars: Vec<MinuteBarFact>,
        /// 日界批：收盘竞价清算成交（`roll_day` 先于 Drain 的生产时序下
        /// 原随下一拍 DeskReport 迟到——receipt civil_date 取组装时点
        /// 成次日；应答捎带后 `trade_facts` 已 take，杜绝双报）。
        drained_trades: Vec<DeskTradeFact>,
        /// 本次 Drain 自产的默认生命周期，不与 Tick ordinal 混域。
        drained_retail: Vec<super::retail_lifecycle::RawFact>,
        #[cfg(feature = "simulation-diagnostics")]
        drained_causal: Vec<super::diagnostics::DeskCausalFact>,
        /// 日界批：当日终 K（含收盘段——desk `drain_all` 收盘清算的
        /// reroll 产出；仅本次 Drain 实际执行收盘清算时携带（closing=0
        /// 几何/未跨日手动日结=None）。install 面/`DayBoundary` 事件的
        /// 权威补真值源。
        drained_day_candle: Option<DeskDayCandleFinal>,
    },
    /// 组日结完成（权益落账后的账户投影）。
    GroupDayDone {
        /// 组索引。
        group: GroupIdx,
        /// 交易日序号。
        day: u32,
        /// 落账后账户投影（候选组装输入）。
        accounts: Vec<super::group::GroupAccount>,
        /// 落账后态哈希。
        state_hash: u64,
    },
    /// 组线程期末上交。
    GroupFinal(Box<super::group::GroupFinalState>),
    /// 交易部期末上交。
    DeskFinal(Box<super::desk::DeskFinalState>),
    /// 交易部 K 线投影回执（EchoCandles 应答：历史 K+活动 K）。
    DeskCandles {
        /// 股索引。
        stock: StockIdx,
        /// 已完成日 K（time, O, H, L, C, volume）。
        history: Vec<CandleProjection>,
        /// 活动 K。
        active: Option<CandleProjection>,
    },
    /// 投递完成回执（Belief-1b·下：组内纯函数推进后的注意力态——
    /// 驱动器**仅回写 information 域**，不触碰 candidate/heap）。
    GroupDeliveryDone {
        /// 组索引。
        group: GroupIdx,
        /// 逐组内下标的更新后注意力态与完整个人态；驱动在同一 tick
        /// 安装到 Session，避免 11:00 获知等到下一 Start 才可见。
        updates: Vec<(
            LocalIdx,
            crate::session::NpcAttentionState,
            super::world::BeliefParticipantSnapshot,
        )>,
        /// 组权威非即时 cadence 的最近到期时点；None=无非即时账户。
        information_check_floor: Option<crate::calendar::CivilInstant>,
    },
    GroupPersonalFull {
        group: GroupIdx,
        source: super::source::WorldMirrorSource,
        slots: Vec<(
            LocalIdx,
            crate::AccountId,
            Option<super::world::BeliefParticipantSnapshot>,
        )>,
    },
    GroupInformationHandover {
        group: GroupIdx,
        source: super::source::WorldMirrorSource,
        handover: super::information_handover::GroupInformationHandover,
        library: std::sync::Arc<crate::information::PublicLibrary>,
        facts: std::sync::Arc<crate::company::CompanyReadFacts>,
        /// 真实内部 profile RNG；未混入或消除任何新旧拓扑编码。
        profiles: Vec<(crate::AccountId, u64, u64)>,
    },
    GroupInformationHandoverInstalled {
        group: GroupIdx,
        source: super::source::WorldMirrorSource,
    },
    /// 信念个人态回执（EchoBelief 应答）。P2-2a：**稀疏上行**——只含
    /// 本 tick dirty（生产演进面触碰）且在册的条目 `(组内下标, 快照)`；
    /// 驱动器侧增量维护全量缓存（collect_belief 读面语义不变）。省组端
    /// 全名册深拷贝上行（组线程 clone 族+缺页税的大头，见
    /// .tmp/perf-p2-p0-breakdown.md 与 P2-1ab 后复采样）。
    GroupBelief {
        /// 组索引。
        group: GroupIdx,
        /// 本 tick 演进位快照（稀疏——组内下标+快照）。
        states: Vec<(LocalIdx, super::world::BeliefParticipantSnapshot)>,
    },
    /// 计划簿回执（D3a-2c 件5：组内 PlanBook 克隆——交付点投影源）。
    GroupPlans {
        /// 组索引。
        group: GroupIdx,
        /// 组内计划簿。
        plans: crate::plans::PlanBook,
    },
    /// 开仓派生读面回执（D3a-2c：组线程直调 observe 的派生——红证/读面。
    /// market/now=组内实际消费的观察输入（红证同输入锚——广播快照为
    /// 本 tick Start 时刻的上一收束点，与驱动器最新公共态差一个 tick）。
    GroupOpenDerivations {
        /// 组索引。
        group: GroupIdx,
        /// 组内消费的市场视图（广播快照转换）。
        market: crate::strategy::MarketView,
        /// 组内消费的观察时刻。
        now: crate::calendar::CivilInstant,
        /// 每 belief 位的派生记录（观察输入+评估输出+个人态演进前后）。
        derivations: Vec<super::world::OpenDerivationRecord>,
    },
    /// 观察基回执（D3a-2：每股链观察——价格路径+技术面）。
    GroupObservations {
        /// 组索引。
        group: GroupIdx,
        /// 每股 (PricePathObservation, TechnicalObservation)。
        observations: Vec<(
            crate::observation::PricePathObservation,
            crate::observation::TechnicalObservation,
        )>,
    },
    /// 组注意力调度回执（P1-10：逐账户 next_due 上行）。
    GroupRepurchase {
        group: super::GroupIdx,
        rows: std::collections::BTreeMap<
            crate::plans::PlanId,
            (RepurchaseExecutionProjection, RepurchasePreparedSource),
        >,
    },
    GroupAttention {
        /// 组索引。
        group: GroupIdx,
        /// 逐账户（组内下标, next_due tick, 注意力 rng 续传态——D5 #2
        /// 起 evaluate 共享流写回 session rng_state 同源）。
        attention: Vec<(LocalIdx, u64, u64)>,
    },
    /// Q2 Seal 收尾确认回执：组已完成终轮落账（apply_staging）+
    /// 分片构建（P2-5 接入面）。final_hash=Seal 落账后的组态哈希
    ///（观察点——与报告的 committed_hash 口径不同：含本拍成交）。
    SealAck {
        /// 组索引。
        group: GroupIdx,
        /// tick 编号。
        tick: u64,
        /// Seal 落账后组态哈希。
        #[expect(
            dead_code,
            reason = "SealAck 保留 Seal 后观测哈希；当前协调者只用 Ack 收束而未读取该观测值"
        )]
        final_hash: u64,
        /// Q2 批 3+Seal 攻顶 A-1：账户稀疏分片（Seal 落账后的 undo 集
        /// 口径——决策扣除/本拍全部成交/日结全含；替代驱动器
        /// EchoAccountsSparse 独立往返。全量读面走 EchoAccounts 全量
        /// 通道。A-1：条目 Arc 共享（组端写点 COW——分片构建免全量
        /// GroupAccount 深拷贝的搬运税）。
        accounts_sparse:
            std::sync::Arc<Vec<(LocalIdx, std::sync::Arc<super::group::GroupAccount>)>>,
        /// Sol 复核阻断 P1-2：belief 稀疏分片随 SealAck 上行（构建点=
        /// Seal 的 apply_deferred 之后——含清仓经历转移行；此前随
        /// GroupReport 决策相构建早于延迟相，终轮清仓后发布/session
        /// 仍留持仓经历）。稀疏语义不变（dirty ∪ 跨 Start pending）。
        belief_sparse: std::sync::Arc<Vec<(LocalIdx, super::world::BeliefParticipantSnapshot)>>,
    },
    /// D5 #4 retail 链：本拍零售决策 trace 回执（瞬态——每拍清+装）。
    RetailTraces {
        /// 组索引。
        group: GroupIdx,
        /// 本拍 trace（账户序）。
        traces: Vec<crate::session::RetailDecisionTrace>,
    },
    /// 组账户快照回执（EchoAccounts 应答）。
    GroupEcho {
        /// 组索引。
        group: GroupIdx,
        /// 当前账户全量快照。
        accounts: Vec<super::group::GroupAccount>,
    },
    /// P2-4a：组账户稀疏回声回执（EchoAccountsSparse 应答——只含请求
    /// 指名的账户，(组内下标, 账户) 按请求序）。
    GroupEchoSparse {
        /// 组索引。
        group: GroupIdx,
        /// 请求指名的账户（序=请求序——收集端逐位核对）。
        accounts: Vec<(super::LocalIdx, super::group::GroupAccount)>,
    },
    /// worker 显式失败上抛（铁律二：不静默；尽力发送，通道已断由看门狗兜底）。
    Failed {
        /// 失败 worker。
        who: WorkerId,
        /// 失败详情。
        error: RuntimeError,
    },
    /// worker panic 运输：payload 原样上抛，协调者收齐 Final 后 `resume_unwind`。
    TaskDied {
        /// panic 的 worker（已回滚自身 overlay 并上交 Final 后退出）。
        who: WorkerId,
        /// 原 panic payload（不吞、不改写）。
        payload: Box<dyn std::any::Any + Send>,
    },
}

impl std::fmt::Debug for UpMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpMsg::DeskAdminReceipt {
                id,
                stock,
                phase,
                result,
            } => write!(
                f,
                "DeskAdminReceipt({id:?}, stock={stock}, phase={phase:?}, ok={})",
                result.is_ok()
            ),
            UpMsg::PendingStartRejected(rejection) => write!(
                f,
                "PendingStartRejected(group={}, tick={}, prior_tick={}, error={:?})",
                rejection.group, rejection.tick, rejection.prior_tick, rejection.error
            ),
            UpMsg::AdminReceipt {
                id,
                group,
                phase,
                result,
            } => write!(
                f,
                "AdminReceipt({id:?}, group={group}, phase={phase:?}, ok={})",
                result.is_ok()
            ),
            UpMsg::DayEndAborted { who, tick } => write!(f, "DayEndAborted({who}, tick={tick})"),
            #[cfg(test)]
            UpMsg::GroupTickForTest {
                group,
                tick,
                committed_tick,
            } => {
                write!(
                    f,
                    "GroupTickForTest(group={group}, tick={tick}, committed={committed_tick})"
                )
            }
            UpMsg::DeskResting {
                stock,
                orders,
                next_serial,
            } => {
                write!(
                    f,
                    "DeskResting(stock={}, n={}, next_serial={})",
                    stock,
                    orders.len(),
                    next_serial
                )
            }
            UpMsg::GroupReport(r) => write!(
                f,
                "GroupReport(group={}, tick={}, round={})",
                r.group, r.tick, r.round
            ),
            UpMsg::DeskReport(r) => write!(
                f,
                "DeskReport(stock={}, tick={}, round={})",
                r.stock, r.tick, r.round
            ),
            UpMsg::DeskDrained { stock, .. } => write!(f, "DeskDrained(stock={stock})"),
            UpMsg::GroupFinal(x) => write!(f, "GroupFinal(group={})", x.group),
            UpMsg::GroupDayDone { group, day, .. } => {
                write!(f, "GroupDayDone(group={group}, day={day})")
            }
            UpMsg::GroupPlans { group, .. } => {
                write!(f, "GroupPlans(group={group})")
            }
            UpMsg::GroupOpenDerivations {
                group, derivations, ..
            } => {
                write!(
                    f,
                    "GroupOpenDerivations(group={group}, n={})",
                    derivations.len()
                )
            }
            UpMsg::DeskFinal(x) => write!(f, "DeskFinal(stock={})", x.stock),
            UpMsg::GroupObservations { group, .. } => {
                write!(f, "GroupObservations(group={group})")
            }
            UpMsg::GroupBelief { group, states } => {
                write!(f, "GroupBelief(group={group}, n={})", states.len())
            }
            UpMsg::GroupPersonalFull { group, slots, .. } => {
                write!(f, "GroupPersonalFull(group={group}, n={})", slots.len())
            }
            UpMsg::GroupInformationHandover { group, .. } => {
                write!(f, "GroupInformationHandover(group={group})")
            }
            UpMsg::GroupInformationHandoverInstalled { group, .. } => {
                write!(f, "GroupInformationHandoverInstalled(group={group})")
            }
            UpMsg::GroupDeliveryDone { group, updates, .. } => {
                write!(f, "GroupDeliveryDone(group={group}, n={})", updates.len())
            }
            UpMsg::GroupRepurchase { group, .. } => write!(f, "GroupRepurchase(group={group})"),
            UpMsg::GroupAttention { group, .. } => write!(f, "GroupAttention(group={group})"),
            UpMsg::RetailTraces { group, .. } => write!(f, "RetailTraces(group={group})"),
            UpMsg::GroupEcho { group, .. } => write!(f, "GroupEcho(group={group})"),
            UpMsg::SealAck { group, tick, .. } => {
                write!(f, "SealAck(group={group}, tick={tick})")
            }
            UpMsg::GroupEchoSparse { group, .. } => write!(f, "GroupEchoSparse(group={group})"),
            UpMsg::DeskCandles { stock, .. } => write!(f, "DeskCandles(stock={stock})"),
            UpMsg::Failed { who, .. } => write!(f, "Failed({who}, ..)"),
            UpMsg::TaskDied { who, .. } => write!(f, "TaskDied({who}, ..)"),
        }
    }
}

/// 仅测试：真实 lifecycle collector 动作成功施加后的观察，不是额外派生。
#[cfg(test)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanLifecycleWitnessForTest {
    pub kind: &'static str,
    pub plan_id: crate::plans::PlanId,
    pub stock: crate::StockId,
    pub event_trading_day: u64,
    pub caller_trading_day: u64,
    pub last_event_after: u64,
    pub review_day_after: u64,
}

/// 组线程本轮报告。
/// P1-2（Sol 复核）：belief 稀疏分片改随 SealAck 上行（Seal 的
/// apply_deferred 后构建——含清仓经历行）；报告不再携带分片。
#[derive(Clone, Debug, PartialEq)]
pub struct GroupReport {
    /// 仅本轮真实 collect→apply 成功后的动作见证。
    #[cfg(test)]
    pub lifecycle_actions_for_test: Vec<PlanLifecycleWitnessForTest>,
    /// 仅本轮真实 observe 产生的增量；不含 Echo 派生或旧 trace。
    #[cfg(feature = "simulation-diagnostics")]
    pub decision_traces: Vec<super::diagnostics::GroupDecisionTrace>,
    /// 组索引。
    pub group: GroupIdx,
    /// tick 编号。
    pub tick: u64,
    /// 轮次。
    pub round: u32,
    /// 本轮发出的操作数（含对齐撤单）。
    pub ops_sent: u64,
    /// 严格所有权下被跳过的单量（资金/可卖不足，显式计数不静默）。
    pub skipped: u64,
    /// 本组是否还有续行需求（计划续行；协调者据此决定 Continue）。
    pub continuation: bool,
    /// 本轮到期 NPC 数（attention 简化 due 检查）。
    pub due_npcs: u64,
    /// 本轮实际调用 decide_data 次数。
    pub decide_calls: u64,
    /// 被登记跳过的 Cancel 意图数（OrderRef 跟踪随批 6 接线，不静默）。
    pub cancel_intents_skipped: u64,
    /// 组端业务拒绝回执（Sol 复审修复 2：资金/可卖/零股校验与竞价×
    /// 市价相位门禁——玩家逐请求可见结果；order 序号=0 哨兵=未入簿
    /// 无 desk serial，desk serial 从 1 起（P1-9）不冲突）。
    pub rejections: Vec<DeskReceipt>,
    /// 提交态哈希（Start 转正后立即计算；回滚后 Final 哈希应与之相等）。
    pub committed_hash: u64,
}

/// 双腿成交事实（批 8b 撮合域接线地基）：单笔成交的 maker/taker 双方身份
/// ——`FillFact` 是单腿视角（计划续行），本事实是事件域（TickFrame
/// `Event::Trade` 需要 maker+taker）与守恒审计的输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeskTradeFact {
    /// 股索引。
    pub stock: StockIdx,
    /// 成交价（分）。
    pub price: i64,
    /// 成交量（股）。
    pub qty: u64,
    /// 卖腿（maker）所有者（ADR-0042 腿方向语义——与到簿先后无关）。
    pub maker: Owner,
    /// 买腿（taker）所有者。
    pub taker: Owner,
    /// taker 方向（成交方向=taker side）。
    pub taker_side: Side,
    /// maker 腿本笔实收费用合计（分；maker 恒为卖方——佣金+印花+过户
    /// 封顶分配实收；Sol 五审同拍公开期末投影的现金推导源）。
    pub maker_fees_cents: i64,
    /// taker 腿本笔实收费用合计（分；taker 恒为买方——佣金+过户边际）。
    pub taker_fees_cents: i64,
    /// B2 件 3：maker（卖）腿实收费用三分项（扣费处直录——封顶分配
    /// 实收口径；合计 ≡ `maker_fees_cents`）。个人域交割单 actual_fees
    /// 的数据源（对照 18725d07 旧收据逐位）。
    pub maker_fee_split: crate::fees::FeeComponents,
    /// B2 件 3：taker（买）腿实收费用三分项（边际佣金+边际过户、印花
    /// 税恒 0——A 股印花税单边卖出）。
    pub taker_fee_split: crate::fees::FeeComponents,
    /// maker 腿订单 desk 序号（Sol 六审：执行腿同拍投影按真实订单
    /// 身份推进——OrderRef.1）。
    pub maker_order_serial: u64,
    /// taker 腿订单 desk 序号。
    pub taker_order_serial: u64,
}

/// 日界批：当日终 K（`DeskDrained.drained_day_candle` 的载荷——desk
/// `drain_all` 完成收盘清算、自然日日末归档前取得的真实投影；含收盘
/// 竞价段，install 面/`DayBoundary` 事件的权威补真值源）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeskDayCandleFinal {
    /// 开盘价（分）。
    pub open: i64,
    /// 最高价（分）。
    pub high: i64,
    /// 最低价（分）。
    pub low: i64,
    /// 收盘价（分——收盘竞价成交价，无成交=最后成交价）。
    pub close: i64,
    /// 成交量（股）。
    pub volume: u64,
    /// 成交额（分——`trade_stats` 口径）。
    pub turnover_cents: i64,
    /// 成交笔数。
    pub trade_count: u64,
}

/// 集合竞价事实（批 8f：AuctionTick/AuctionCompleted 事件输入）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeskAuctionFact {
    pub opening_book: Option<crate::session::OpeningBook>,
    /// 股索引。
    pub stock: StockIdx,
    /// tick。
    pub tick: u64,
    /// 交易阶段（开盘 CallAuction/收盘 ClosingAuction）。
    pub phase: crate::TradingPhase,
    /// 指示价（竞价窗内虚拟撮合预演；无交叉 None）。
    pub indicative_price: Option<i64>,
    /// 配对量。
    pub matched_volume: u64,
    /// 是否为完成撮合（true=AuctionCompleted；false=竞价窗 AuctionTick）。
    pub completed: bool,
    /// 竞价失衡（买超减卖超，AuctionCompleted 携带）。
    pub imbalance: u64,
}

/// 挂单生命周期事实（批 8e 事件契约：OrderAccepted/OrderCanceled 输入）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeskLifecycleFact {
    /// 股索引。
    pub stock: StockIdx,
    /// 所有者。
    pub owner: Owner,
    /// 本地序号（OrderRef.1）。
    pub order_serial: u64,
    /// 剩余量。
    pub remaining: u64,
    /// 方向（Accepted 用）。
    pub side: Side,
    /// 限价（Accepted 用）。
    pub price: i64,
    /// 种类。
    pub kind: LifecycleKind,
}

/// 生命周期种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifecycleKind {
    /// 挂簿受理（余量进簿）。
    Accepted,
    /// 撤单终结。
    Cancelled,
    /// 到期终结。
    Expired,
}

/// 交易部本轮报告。
#[derive(Clone, Debug, PartialEq)]
pub struct DeskReport {
    /// 股索引。
    pub stock: StockIdx,
    /// tick 编号。
    pub tick: u64,
    /// 轮次。
    pub round: u32,
    /// 挂单数（本收束点）。
    pub resting_count: u64,
    /// 本轮实体流出条数。
    pub entities_out: u64,
    /// 本轮回执数。
    pub receipts_out: u64,
    /// 提交态哈希（隐式转正后立即计算；回滚后 Final 哈希应与之相等）。
    pub committed_hash: u64,
    /// 本轮成交事实数（双边计数）。
    pub fills_out: u64,
    /// 最新价（分）。
    pub last_price: i64,
    /// 日内最高（分）。
    pub day_high: i64,
    /// 日内最低（分）。
    pub day_low: i64,
    /// 日累计成交量（股）。
    pub volume_today: u64,
    /// 日累计成交笔数。
    pub trade_count: u64,
    /// 费用桶累计（双边实收费用，守恒审计输入）。
    pub fee_sink: i64,
    /// 本收束点公共态（协调者安装进下一 tick 广播快照）。刀 2b（协调
    /// 者刀单②续）：Arc 共享——converge 收集/发布分片安装免逐轮深拷贝
    ///（desk 端缓存条目直通；内容语义不变——Arc 的 PartialEq 委托内值）。
    pub view: std::sync::Arc<StockPublic>,
    /// 本轮双腿成交事实（TickFrame 事件映射输入；按成交序）。
    pub trades: Vec<DeskTradeFact>,
    /// 原报告内的默认 minimal 生命周期；TradeRef 不跨报告解析。
    pub retail: Vec<super::retail_lifecycle::RawFact>,
    /// 本轮生命周期事实（受理/撤单/到期）。
    pub lifecycle: Vec<DeskLifecycleFact>,
    /// 本轮回执明细（IntentRejected 映射输入）。
    pub receipts_out_list: Vec<DeskReceipt>,
    /// 本轮竞价事实（拍卖窗 indicative/完成撮合）。
    pub auction: Vec<DeskAuctionFact>,
    /// P2-3（视图内生战役）：在途单观察面随报告上行（替代驱动器每拍
    /// EchoResting 独立往返——组装与 DeskResting 应答逐字同源）。终轮
    /// 报告的分片进发布版本；Abort 时随 evidence 丢弃。
    pub resting_orders: std::sync::Arc<Vec<RestingFact>>,
    /// desk 序号游标（真实已耗序号——空簿也保留；save 投影权威源）。
    pub next_serial: u64,
    /// 本轮单股真实操作顺序；成功后 move 消费，失败随 candidate 丢弃。
    #[cfg(feature = "simulation-diagnostics")]
    pub causal: Vec<super::diagnostics::DeskCausalFact>,
}

/// 只记录已经观察到的 join 失败分类，不携带可重抛的 native panic payload。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerJoinDiagnostic {
    /// 兼容既有 wire 名称；判据是可运输原 panic 对象，不是目标平台。
    NativePanic,
    WorkerPanic {
        code: u32,
    },
    WorkerHardTrap {
        code: u32,
    },
    Transport,
}

impl From<&libos::thread_facade::JoinFailure> for WorkerJoinDiagnostic {
    fn from(error: &libos::thread_facade::JoinFailure) -> Self {
        use libos::thread_facade::{JoinFailureClass, WorkerDeathKind};
        match error.class() {
            JoinFailureClass::PanicPayload => Self::NativePanic,
            JoinFailureClass::WorkerDied(death) => match death.kind {
                WorkerDeathKind::Panic => Self::WorkerPanic { code: death.code },
                WorkerDeathKind::HardTrap => Self::WorkerHardTrap { code: death.code },
            },
            JoinFailureClass::Transport => Self::Transport,
        }
    }
}

/// 运行时显式失败（不静默吞错）。panic 原载荷仍只走 `TaskDied` 或 unwind。
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum RuntimeError {
    /// worker 入口没有正常返回；分类与诊断文本分开，不能从文本推测分类。
    #[error("worker {who} join 失败：{detail}")]
    WorkerJoinFailed {
        who: WorkerId,
        diagnostic: WorkerJoinDiagnostic,
        detail: String,
    },
    /// World 尚未形成时的主错误与全部已启动 worker 的回收结果。
    #[error(
        "{primary}；World 构造已 join {joined_workers} 个 worker；回收错误={cleanup_errors:?}"
    )]
    ConstructionFailure {
        primary: String,
        joined_workers: usize,
        cleanup_errors: Vec<String>,
    },
    /// wasm 宿主永久 abort，与 tick Abort、相位超时及通道断连分开报告。
    #[error("wasm 宿主已永久终止：phase={phase:?}, who={who:?}")]
    HostAborted {
        phase: super::watchdog::Phase,
        who: Option<WorkerId>,
    },
    #[error("组 {group} 信息 prepare 失败：{error}")]
    InformationPrepare {
        group: GroupIdx,
        error: InformationPrepareError,
    },
    /// 看门狗超时（携带相位上下文——相位感知，不静默放大全局阈值）。
    #[error("看门狗超时：phase={phase:?}, waited={waited:?}：{detail}")]
    Watchdog {
        /// 超时相位。
        phase: super::watchdog::Phase,
        /// 本次接收使用的相位超时预算。
        waited: Duration,
        /// 上下文详情。
        detail: String,
    },
    /// 通道断连（worker 过早退出或收束期收到非期望消息）。
    #[error("通道断连：who={who:?}, stage={stage}")]
    Disconnected {
        /// 断连关联 worker（None=无法定位）。
        who: Option<WorkerId>,
        /// 发生阶段。
        stage: String,
    },
    /// worker 显式失败上抛。
    #[error("worker {who} 显式失败：{error}")]
    WorkerFailed {
        /// 失败 worker。
        who: WorkerId,
        /// 失败详情。
        error: Box<RuntimeError>,
    },
    /// tick 收束前校验失败（PreCommit 注入点）→ Abort。
    #[error("tick {tick} 第 {round} 轮校验失败：{detail}")]
    TickValidation {
        /// 失败 tick。
        tick: u64,
        /// 失败轮次。
        round: u32,
        /// 失败详情。
        detail: String,
    },
    /// 同 tick 续行轮数超上限（计划链异常形状，显式登记不静默）。
    #[error("tick {tick} 续行轮数超上限 {rounds_cap}（计划链异常形状）")]
    RoundsExceeded {
        /// 失败 tick。
        tick: u64,
        /// 轮数上限。
        rounds_cap: u32,
    },
    /// 日结校验失败（候选组装/对账失败 → Abort 冲回，日历不推进）。
    #[error("日结 {day} 校验失败：{detail}")]
    DayEndValidation {
        /// 失败交易日。
        day: u32,
        /// 失败详情。
        detail: String,
    },
    /// 消息发送失败（对端已退出）。
    #[error("发送失败：{detail}")]
    SendFailed {
        /// 失败详情。
        detail: String,
    },
    /// 协议不变量破坏（tick/轮次错序、防御字段错配等结构性 bug）。
    #[error("协议不变量破坏：{detail}")]
    ProtocolInvariant {
        /// 破坏详情。
        detail: String,
    },
}

impl DeskBatch {
    /// 组端防御核对（组无法预知发方交易部，只核对 tick/轮归属）：批次必须属于
    /// `(tick, round)`，错配即显式失败。
    pub fn verify_tick_round(&self, tick: u64, round: u32) -> Result<(), DeskBatchMismatch> {
        if self.tick != tick {
            return Err(DeskBatchMismatch::Tick {
                expected: tick,
                actual: self.tick,
            });
        }
        if self.round != round {
            return Err(DeskBatchMismatch::Round {
                expected: round,
                actual: self.round,
            });
        }
        Ok(())
    }
}
