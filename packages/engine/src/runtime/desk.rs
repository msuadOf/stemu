//! 交易部线程（一股一线程，独占撮合）——批 3 引擎化。
//!
//! 业务语义照搬现引擎（脊树），执行形态改为交易部线程私有：
//! - 簿：双边 `BTreeMap<价, VecDeque<DeskOrder>>` 价格档 × 到达序 FIFO——价格时间
//!   优先（taker 逐档吃对面最优，同价先到先成交），对齐 `orderbook.rs place_inner`
//!   与统一簿 RestingKey 语义；成交价恒取 maker 价。
//! - 校验：相位门禁（`pipeline/phase.rs` PhasePolicy 语义）→ 单笔上限（主板/
//!   创业板差异，`session.rs SecurityCategory::max_order_qty`）→ 买入整手 →
//!   价格合法（正数 + tick 整数倍）→ 涨跌停带（闭区间，`market.rs place_inner`）→
//!   价格笼子（仅连续竞价 + 开关，参考价对手一档→本方一档→最新价，±2% 与十个
//!   最小价位取宽，`market.rs continuous_limit_*`）。
//! - 费用：`runtime/fees.rs`（照搬 config.rs/transition.rs，银行家舍入同口径）。
//! - 集合竞价：申报只积累不撮合；开盘竞价在相位离开申报窗的首个 tick 一次清算
//!   （`orderbook/auction_clearing.rs select_clearing` 沪深选价规则直接复用），
//!   余单保留原档转连续；收盘竞价在 Drain 时一次清算后清簿。
//! - T+1：卖出可卖校验在组端（持仓知识），交易部无账户视图（F §7 行 6/7）。
//! - 失败原子性：撤销日志覆盖簿/序号/计数/费用桶/行情（快照条目）——Abort 逆序
//!   回放 + 清出口缓冲；转正 = 下一 tick 首批 Ops（隐式）。

use super::fees::{buy_purse_limit, buyer_charge, seller_charge, FeeQuote};
use super::protocol::{
    DeskBatch, DeskIn, DeskMsg, DeskReport, RoutedPrice, RuntimeError, UpMsg, WorkerId,
};
use super::type_aliases::CandleProjection;
use super::watchdog::worker_recv;
use super::{DeskReceipt, Entity, FillFact, OrderRef, Owner, ReceiptKind, StockIdx};
use crate::config::GameConfig;
use crate::money::Money;
use crate::observation::completed_market_minute_count;
use crate::orderbook::auction_clearing::{select_clearing, ClearingOrder, ClearingSelection};
use crate::orderbook::Side;
use crate::StockExchange;
use libos::wait::coordinator::CoordinatorSender;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
mod repurchase;

#[cfg(test)]
pub(crate) mod repurchase_group_fixture;

/// 构造期迁入的在途挂单种子（adopt：会话旧簿单直入 desk 初始簿——
/// 先于本 tick 新单（到簿序对齐旧管线；此前经 ExternalPlan 消息链晚于
/// 外部新单，maker/taker 身分颠倒）。
#[derive(Clone, Copy, Debug)]
pub struct DeskRestingSeed {
    pub owner: Owner,
    pub side: Side,
    pub price: i64,
    pub qty: u64,
    /// 买腿 purse（卖恒 0）——adopt 单的 live 资源面。
    pub purse: i64,
    /// 累计成交额（分）——Sol 五审件 1：restore 接管链贯穿累计费用
    ///（此前归零使续填重算最低佣金、purse 不足显式失败）。
    pub filled_value: i64,
    /// 累计成交数量（真实数量贯穿——存档链以此为准，价优下不可由
    /// filled_value 反推）。
    pub filled_qty: u64,
    /// 累计实收费用分项（卖腿封顶分配/买腿审计面的续填基准）。
    pub charged_commission: i64,
    pub charged_stamp_tax: i64,
    pub charged_transfer_fee: i64,
    /// D5 restore 链最后一层：受理事实已随此前世界交付（save 前的事件
    /// 历史含 Accepted——restore 重放即重复）。true=直入不记 Accepted
    /// 生命周期事实；false=live 构造期 adopt 形态（受理事实照记）。
    pub accepted_delivered: bool,
    /// D5 复核修复（Major 1）：desk 本地序号（restore 形态=在途单原
    /// serial（公开截点域延续——重编会使 cutoff 语义失真）；adopt
    /// 形态=构造期自然序。
    pub serial: u64,
}

/// D5 restore 链最后一层：日内行情聚合种子（save 点的 desk 行情权威
/// 投影——活动 K/日内高低调/分钟收盘/昨收。此前 restore 后 desk 行情
/// 从构造零点起，续拍把当日聚合覆盖回零起点，save 对拍显红）。
#[derive(Clone, Debug)]
pub struct DeskMarketSeed {
    /// 最新价（活动 K close）。
    pub last_price: i64,
    /// 昨收（日 K 历史末条 close；首日=初始价）。
    pub last_close: i64,
    /// 日内最高。
    pub day_high: i64,
    /// 日内最低。
    pub day_low: i64,
    /// 日累计成交量（股）。
    pub volume_today: u64,
    /// 日累计成交额（分）。
    pub turnover_today: i64,
    /// 日累计成交笔数。
    pub trade_count: u64,
    /// 活动 K（o/h/l/c/v）。
    pub candle: Option<(i64, i64, i64, i64, u64)>,
    /// 分钟收盘（绝对交易分钟, 分）。
    pub minute_closes: Vec<(u64, i64)>,
    /// 当日分钟K桶（B2：save 点 desk 权威投影——restore 链续接）。
    pub minute_bars: Vec<super::protocol::MinuteBarFact>,
}

/// 每股交易部构造参数（世界构造期确定，运行期不变）。
#[derive(Clone, Debug)]
pub struct DeskSetup {
    /// 股索引。
    pub stock: StockIdx,
    /// 上市交易所（集合竞价选价规则差异：沪同价取中间价 / 深距离规则）。
    pub exchange: StockExchange,
    /// 初始价（分；`last_price`/`last_close` 初值，首日无昨收以开盘价为准）。
    pub initial_price: i64,
    /// 涨跌幅（基点：主板 1000 / 创业板 2000）。
    pub limit_bps: u32,
    /// 限价单笔申报上限（主板 1_000_000 / 创业板 300_000）。
    pub max_order_qty_limit: u32,
    /// 市价单笔申报上限（主板 1_000_000 / 创业板 150_000）。
    pub max_order_qty_market: u32,
    /// 是否免征卖出印花税（宽基股票型 ETF 为 true，普通股票为 false）。
    pub stamp_tax_exempt: bool,
    /// 每交易日 tick 数。
    pub ticks_per_day: u64,
    /// 开盘集合竞价窗口 tick 数（前 2/3 申报、后 1/3 盘前；0=全天连续，测试形态）。
    pub auction_ticks: u64,
    /// 收盘集合竞价窗口 tick 数。
    pub closing_auction_ticks: u64,
    /// 挂单 TTL（tick）。
    pub order_ttl_ticks: u64,
    /// tick 内价格历史容量。
    pub history_len: usize,
    /// D0：起始已转正 tick（恢复/接管对齐——Ops 的 tick 连续性按绝对
    /// tick 推导）。
    pub initial_tick: u64,
    /// 可选：显式指定当日开盘基准 tick（用于日内热切换 tick 粒度后重建 DeskState 对齐 day_start_tick）。
    pub initial_day_start_tick: Option<u64>,
    /// D5 adopt：构造期直入簿的会话旧簿在途单。
    pub initial_orders: Vec<DeskRestingSeed>,
    /// D5 restore 等价：种子 tick 价格历史。
    pub initial_recent_prices: Vec<i64>,
    /// D3a-2：种子日 K（会话预置历史投影——(open, high, low, close,
    /// volume)，不过滤；desk 为链观察的日 K 权威承载）。
    pub initial_daily_bars: Vec<(i64, i64, i64, i64, u64)>,
    /// D3a-2：种子历史之外的累计 traded 日数（种子内的 traded 由
    /// initial_daily_bars 自行统计——避免双计）。
    pub initial_traded_days: u64,
    /// D5 restore 链最后一层：日内行情聚合种子（save 点投影；None=
    /// live 构造/无会话来源，desk 从构造零点起）。
    pub initial_market: Option<DeskMarketSeed>,
    /// D5 attention：收盘竞价公开截点种子（restore 链）。
    pub initial_public_cutoff: u64,
    /// 序号游标种子（恢复链——空簿保留已耗序号；Sol 四轮修复）。
    pub initial_next_serial: u64,
}

/// 交易相位（照搬 `session.rs TradingPhase` 的 tick 推导）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeskPhase {
    /// 开盘集合竞价申报期（09:15–09:25：前 2/3 窗口）。
    CallAuction,
    /// 盘前（09:25–09:30：不接受申报）。
    PreOpen,
    /// 连续竞价。
    Continuous,
    /// 收盘集合竞价（14:57–15:00：限价申报、不可撤、日终一次撮合）。
    ClosingAuction,
}

/// tick→交易相位纯函数（照搬 `GameSession::phase`）。
/// desk 与 World 初次广播共用同一规则，防止"相位判断两套口径"漂移。
pub fn phase_at_tick(
    ticks_per_day: u64,
    auction_ticks: u64,
    closing_auction_ticks: u64,
    tick: u64,
) -> DeskPhase {
    let day_tick = tick % ticks_per_day;
    let entry = auction_ticks - auction_ticks / 3;
    if day_tick < entry {
        DeskPhase::CallAuction
    } else if day_tick < auction_ticks {
        DeskPhase::PreOpen
    } else if day_tick >= ticks_per_day - closing_auction_ticks {
        DeskPhase::ClosingAuction
    } else {
        DeskPhase::Continuous
    }
}

impl DeskSetup {
    /// tick 对应交易相位（照搬 `GameSession::phase`）。
    pub fn phase_at(&self, tick: u64) -> DeskPhase {
        phase_at_tick(
            self.ticks_per_day,
            self.auction_ticks,
            self.closing_auction_ticks,
            tick,
        )
    }

    /// 相位是否允许撤单（照搬 PhasePolicy::allows_cancel：开盘竞价前 1/3 可撤、
    /// 连续可撤、盘前与收盘竞价不可撤）。
    pub fn allows_cancel(&self, tick: u64) -> bool {
        match self.phase_at(tick) {
            DeskPhase::CallAuction => tick % self.ticks_per_day < self.auction_ticks / 3,
            DeskPhase::Continuous => true,
            DeskPhase::PreOpen | DeskPhase::ClosingAuction => false,
        }
    }

    /// 本 tick 是否为连续竞价价格笼子生效窗口。
    pub fn cage_applies(&self, tick: u64) -> bool {
        self.phase_at(tick) == DeskPhase::Continuous
    }

    /// 连续竞价每分钟的 tick 换算输入。
    fn continuous_ticks_per_day(&self) -> u64 {
        self.ticks_per_day
            .checked_sub(self.auction_ticks)
            .and_then(|t| t.checked_sub(self.closing_auction_ticks))
            .unwrap_or(0)
    }

    /// B2 分钟归一：连续竞价 tick → 墙钟分钟。单一事实源纯函数
    /// （`protocol::continuous_minute_of_day`——串行安装同函数；desk 无
    /// 墙钟，映射由 tick 承载，与 `finish_round` 分钟收盘回填同一 idx
    /// 口径：tick T 覆盖游戏分钟 [floor(cT·240/c), floor((cT+1)·240/c))
    /// 的首分钟）。
    fn continuous_minute_of_day(
        &self,
        tick: u64,
    ) -> Result<(u16, super::protocol::MinuteBarPhase), RuntimeError> {
        super::protocol::continuous_minute_of_day(
            self.ticks_per_day,
            self.auction_ticks,
            self.closing_auction_ticks,
            tick,
        )
    }
}

/// 挂单：资源实体随单驻留交易部（买单 purse=剩余可花；卖单 qty=剩余股数）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeskOrder {
    pub motive: Option<super::opening_motive::OpeningMotive>,
    /// 复合挂单标识。
    pub order_ref: OrderRef,
    /// 所有者。
    pub owner: Owner,
    /// 方向。
    pub side: Side,
    /// 限价（分；符号已解析）。
    pub price: i64,
    /// 剩余数量。
    pub qty: u64,
    /// 买腿剩余可花（卖恒 0）。
    pub purse: i64,
    /// 累计成交额（分）。
    pub filled_value: i64,
    /// 累计成交数量（Sol 五审件 1：真实数量贯穿——价优成交下
    /// filled_value÷限价不可反推，存档/restore 链以此为准）。
    pub filled_qty: u64,
    /// 卖腿累计实收费用（分项）。
    pub charged_commission: i64,
    /// 卖腿累计实收印花税。
    pub charged_stamp_tax: i64,
    /// 卖腿累计实收过户费。
    pub charged_transfer_fee: i64,
    /// 到期 tick。
    pub expire_tick: u64,
}

/// 活动日 K（字段对齐 `session.rs DailyCandle` 的行情面）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeskCandle {
    /// 开盘价。
    pub open: i64,
    /// 最高价。
    pub high: i64,
    /// 最低价。
    pub low: i64,
    /// 收盘价（最新价）。
    pub close: i64,
    /// 成交量（股）。
    pub volume: u64,
}

/// 行情面（desk 私有常驻，不每 tick 重建）。
#[derive(Clone, Debug)]
pub struct DeskMarket {
    /// 最新成交价（成交驱动；初值=initial_price）。
    pub last_price: i64,
    /// 昨收（涨跌停基准）。
    pub last_close: i64,
    /// 日内最高（含昨收锚定：无成交时=last_close）。
    pub day_high: i64,
    /// 日内最低。
    pub day_low: i64,
    /// 日累计成交量（股）。
    pub volume_today: u64,
    /// 日累计成交额（分）——活动 K trade_stats 口径。
    pub turnover_today: i64,
    /// 日累计成交笔数。
    pub trade_count: u64,
    /// 活动日 K。
    pub candle: Option<DeskCandle>,
    /// 分钟收盘（绝对交易分钟，无成交分钟沿用当时最新价——对齐
    /// `observation.rs MarketMinuteClose` 语义）。
    pub minute_closes: Vec<(u64, i64)>,
    /// 当日分钟K桶（B2 观察面：真实成交聚合 OHLC+量+额+笔数，按键
    /// （minute_of_day, phase）严格递增；零成交分钟不造 bar——占位收盘
    /// 由 `minute_closes` 承载，两读面语义分离）。
    pub minute_bars: Vec<super::protocol::MinuteBarFact>,
    /// tick 收盘价历史（容量 history_len）。
    pub recent_prices: VecDeque<i64>,
    /// 已完成交易日 K 历史（日界时活动 K 入列）。
    pub candles: Vec<DeskCandle>,
    /// 历史累计 traded 日数（volume>0；D3a-2 技术面 valid_sample_count）。
    pub traded_days_total: u64,
}

/// 行情快照（撤销日志条目）。
#[derive(Clone, Debug)]
struct MarketSnapshot {
    public_cutoff_serial: u64,
    last_phase: Option<DeskPhase>,
    last_price: i64,
    last_close: i64,
    day_high: i64,
    day_low: i64,
    volume_today: u64,
    trade_count: u64,
    candle: Option<DeskCandle>,
    minute_len: usize,
    recent_len: usize,
    candles_len: usize,
    turnover_today: i64,
    /// B2：分钟K桶尾长（Abort 回滚 truncate 基准）。
    bars_len: usize,
}

/// Drain 可逆行情：只备份活动段及会被覆写的归档尾 K，不复制全部历史。
#[derive(Clone, Debug)]
struct DrainMarketSnapshot {
    market: DeskMarket,
    candles_len: usize,
    rolled_day_bars: Option<Vec<super::protocol::MinuteBarFact>>,
    drain_cleared_closing: Option<super::protocol::DeskDayCandleFinal>,
    bars_shipped_today: bool,
    opening_cleared: bool,
}

/// 撤销日志条目（逆序回放恢复；覆盖面=全部可变状态）。
#[derive(Clone, Debug)]
enum DeskUndo {
    /// 仅撤回真实订单的来源关联；订单数量、资金和费用仍由原 undo 负责。
    RepurchaseRequest {
        order: OrderRef,
        before: Option<super::RepurchaseRequestKey>,
    },
    /// 失败回滚恢复上一拍的同 owner 时钟。
    Calendar(Option<Arc<super::MarketTickContext>>),
    /// 新挂入订单（回滚=移除）。
    Inserted(DeskOrder),
    /// 移除订单（回滚=放回档尾原序由 FIFO 保证——移除只发生在档首，放回档首）。
    Removed(DeskOrder),
    /// 订单字段被改（回滚=按 order_ref 原位恢复字段值）。
    Mutated(DeskOrder),
    /// 本地序号前进。
    Serial,
    /// resting 计数变动。
    RestingCount(i64),
    /// 累计跳过计数变动。
    Skipped(u64),
    /// 到期/撤单计数变动。
    Expired(u64),
    Cancelled(u64),
    /// 费用桶累计变动。
    FeeSink(i64),
    /// 行情快照（tick 起始整面）。
    Market(MarketSnapshot),
    /// 本 tick 首次采样；回滚同时恢复满窗口移出的头价。
    RecentPriceAppend {
        evicted_front: Option<i64>,
    },
    /// Continue 仅更新本 tick 尾价，不能另造一个时间样本。
    RecentPriceTail {
        previous: i64,
    },
    /// 日结副作用前的行情与跨日暂存；下一 Start 随 undo 一并退役。
    DrainMarket(Box<DrainMarketSnapshot>),
}

/// 交易部期末上交状态。
#[derive(Clone, Debug)]
pub struct DeskFinalState {
    #[cfg(test)]
    pub cur_tick_for_test: u64,
    /// 真实 Start 成功末尾的协议观察；Abort 后仍保留交付事实，不是 working 游标。
    #[cfg(test)]
    pub last_applied_start_for_test: Option<u64>,
    /// fatal 后也由真实 Final 观察私有 serial，不能用旧公开镜像推断。
    #[cfg(test)]
    pub next_serial_for_test: u64,
    /// 股索引。
    pub stock: StockIdx,
    /// 期末挂单（Drain 后为空）。
    pub resting: Vec<DeskOrder>,
    /// 累计受理拒绝数。
    pub skipped_orders: u64,
    /// 累计到期撤销数。
    pub expired_orders: u64,
    /// 累计撤单数。
    pub cancelled_orders: u64,
    /// 费用桶（守恒审计：双边实收费用累计）。
    pub fee_sink: i64,
    /// 期末行情。
    pub market: DeskMarket,
    /// 当前态哈希。
    pub state_hash: u64,
    /// 提交态哈希。
    pub committed_hash: u64,
    /// Abort 回滚完成时刻的态哈希（回滚等价判据：应等于 `committed_hash`；
    /// 之后的 Drain 关停属于合法的后续状态变化，不污染本判据。None=无 Abort）。
    pub rollback_hash: Option<u64>,
}

/// 交易部私有状态。
pub struct DeskState {
    calendar_owner: Option<Arc<crate::session::market_calendar_context::MarketCalendarSource>>,
    initial_calendar_day: Option<Arc<super::MarketDayContext>>,
    calendar_tick: Option<Arc<super::MarketTickContext>>,
    setup: DeskSetup,
    pending_ex_rights: Option<(
        super::protocol::AdminTransactionId,
        super::protocol::DeskExRightsCandidate,
    )>,
    config: Arc<GameConfig>,
    bids: BTreeMap<i64, VecDeque<DeskOrder>>,
    asks: BTreeMap<i64, VecDeque<DeskOrder>>,
    next_serial: u64,
    /// D5 attention 公开可见性门禁：收盘竞价公开截点（连续→收盘竞价
    /// 切换时点的 next_serial——老单（serial<截点）公开、竞价新单隐藏；
    /// A 股收盘集合竞价时段不揭示新申报的真实制度面）。
    public_cutoff_serial: u64,
    /// 上拍相位（公开截点的切换检测）。
    last_phase: Option<DeskPhase>,
    undo: Vec<DeskUndo>,
    sealed_drain_tick: Option<u64>,
    out: Vec<Vec<Entity>>,
    fills_out: Vec<Vec<FillFact>>,
    receipts_out: Vec<Vec<DeskReceipt>>,
    repurchase_out: Vec<Vec<super::RepurchaseSourceFact>>,
    /// 来源冷元数据，不另存数量、预算或资金；只随真实取号和 Closed 增删。
    repurchase_requests: BTreeMap<OrderRef, super::RepurchaseRequestKey>,
    flushed: Vec<bool>,
    pending_ops: Vec<Vec<DeskIn>>,
    cur_tick: u64,
    /// 当日开盘起始全局 tick，支持跨日切换 ticks_per_day 后不依赖 tick % ticks_per_day。
    day_start_tick: u64,
    #[cfg(test)]
    last_applied_start_for_test: Option<u64>,
    #[cfg(test)]
    fatal_cleanup_probe_for_test: Option<super::protocol::DeskFatalCleanupProbeForTest>,
    cur_round: u32,
    committed_tick: u64,
    committed_hash: u64,
    pub market: DeskMarket,
    fee_sink: i64,
    pub skipped_orders: u64,
    pub expired_orders: u64,
    pub cancelled_orders: u64,
    pub resting_count: u64,
    /// 本 tick 是否已执行开盘清算（防御：一次）。
    opening_cleared: bool,
    /// B2 分钟归一：竞价清算执行窗标记（Some=当前 settle_fill 处于开盘
    /// /收盘清算——成交归固定分钟 565/900；None=连续竞价按 tick 推导墙钟
    /// 分钟）。置/清由两条清算路径的调用者承担；rollback 统一复位。
    clearing_minute: Option<(u16, super::protocol::MinuteBarPhase)>,
    /// 日末清算后随 roll 暂存的完整当日分钟K桶；Drain 应答恰一次取走。
    rolled_day_bars: Option<Vec<super::protocol::MinuteBarFact>>,
    /// 日末清算后的真实终 K（含收盘量额笔）；Drain 应答恰一次取走。
    /// closing=0 或日中手动 Drain 不生成此收盘清算投影。
    drain_cleared_closing: Option<super::protocol::DeskDayCandleFinal>,
    /// B2：当日桶已随 Drain 捎带（未跨日手动日结形态——防后续 roll_day
    /// 把已捎带的桶再暂存造成下次日结双计；roll_day 重置）。
    bars_shipped_today: bool,
    /// 本 tick 双腿成交事实缓冲（出口随 DeskReport；Abort 清空）。
    trade_facts: Vec<super::protocol::DeskTradeFact>,
    retail_facts: Vec<super::retail_lifecycle::RawFact>,
    /// 本轮因果事实，随报告 move；Abort 时丢弃。
    #[cfg(feature = "simulation-diagnostics")]
    causal_facts: Vec<super::diagnostics::DeskCausalFact>,
    #[cfg(feature = "simulation-diagnostics")]
    causal_drain_date: Option<crate::CivilDate>,
    /// 本 tick 生命周期事实缓冲（受理/撤单/到期）。
    lifecycle_facts: Vec<super::protocol::DeskLifecycleFact>,
    /// 本 tick 竞价事实缓冲。
    auction_facts: Vec<super::protocol::DeskAuctionFact>,
    /// 最近一次 Abort 回滚完成时刻的态哈希（回滚等价判据：应等于 committed_hash；
    /// 之后的 Drain 关停属于合法的后续状态变化，不污染本判据）。
    rollback_hash: Option<u64>,
    /// 刀 2a（协调者刀单②）：投影内容版本——簿/行情分键。推进策略
    /// **宁多勿漏**（多推=多一次重建的性能小损；漏推=陈旧投影——
    /// 双跑等价合同红）。写点=簿变更方法（挂/撤/成交/回滚/清簿）与
    /// 行情变更方法（成交/finish_round 值敏感/日结/回滚）。
    book_ver: u64,
    /// 行情内容版本（view 的 K 线/价格/量域依赖）。
    market_ver: u64,
    /// view 投影缓存（键=(book_ver, market_ver, 相位)——相位影响公开
    /// 揭示面：CallAuction 空簿/ClosingAuction 截点前老单）。
    view_cache: Option<(
        u64,
        u64,
        DeskPhase,
        std::sync::Arc<super::protocol::StockPublic>,
    )>,
    /// resting 投影缓存（键=book_ver——只依赖簿）。
    resting_cache: Option<(u64, std::sync::Arc<Vec<super::protocol::RestingFact>>)>,
}

/// 刀 2a 判别旋钮（cfg(test)）——desk 投影轮间缓存（dirty 化）：
/// ①禁缓存（直构建对照臂）；②失效跳过（突变判别面）。生产恒 false。
#[cfg(test)]
static DESK_PROJECTION_CACHE_DISABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static DESK_PROJECTION_INVALIDATION_SKIP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 刀 2a 测试面：旋钮设置器（desk_projection_cache_tests 消费）。
#[cfg(test)]
pub(crate) fn set_desk_projection_cache_disabled_for_test(on: bool) {
    DESK_PROJECTION_CACHE_DISABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// 刀 2a 测试面：旋钮②设置器。
#[cfg(test)]
pub(crate) fn set_desk_projection_invalidation_skip_for_test(on: bool) {
    DESK_PROJECTION_INVALIDATION_SKIP.store(on, std::sync::atomic::Ordering::Relaxed);
}

impl DeskState {
    /// 刀 2a 判别旋钮（cfg(test)）①：禁缓存（投影直构建对照臂——双跑
    /// 等价合同的独立权威源）。生产恒 false 零开销。
    #[cfg(test)]
    pub(crate) fn projection_cache_disabled() -> bool {
        DESK_PROJECTION_CACHE_DISABLED.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 刀 2a 判别旋钮②：失效跳过（写点不推进版本——突变判别面：缓存
    /// 陈旧必须使双臂对照分叉红）。
    #[cfg(test)]
    pub(crate) fn projection_invalidation_skip() -> bool {
        DESK_PROJECTION_INVALIDATION_SKIP.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 刀 2a：簿内容版本推进（一切簿变更写点调用——宁多勿漏）。
    fn bump_book_ver(&mut self) {
        #[cfg(test)]
        if Self::projection_invalidation_skip() {
            return;
        }
        self.book_ver = self.book_ver.wrapping_add(1);
    }

    /// 刀 2a：行情内容版本推进（成交/值敏感 finish_round/日结/回滚）。
    fn bump_market_ver(&mut self) {
        #[cfg(test)]
        if Self::projection_invalidation_skip() {
            return;
        }
        self.market_ver = self.market_ver.wrapping_add(1);
    }

    /// 刀 2a/2b：view 投影快照（版本+相位键缓存——命中免 O(簿+K 历史)
    /// 重建，未命中构建并缓存）。刀 2b 起返回 Arc（报告/收集/发布分片
    /// 全链指针共享——desk 端缓存条目直通）。等价面由
    /// desk_projection_cache_tests 双跑合同+J6 发布面守卫承载。
    fn public_snapshot_arc(
        &mut self,
        tick: u64,
    ) -> Result<std::sync::Arc<super::protocol::StockPublic>, RuntimeError> {
        let day_tick = tick.saturating_sub(self.day_start_tick);
        let phase = phase_at_tick(
            self.setup.ticks_per_day,
            self.setup.auction_ticks,
            self.setup.closing_auction_ticks,
            day_tick,
        );
        #[cfg(test)]
        let disabled = Self::projection_cache_disabled();
        #[cfg(not(test))]
        let disabled = false;
        if !disabled {
            if let Some((bv, mv, ph, cached)) = &self.view_cache {
                if *bv == self.book_ver && *mv == self.market_ver && *ph == phase {
                    return Ok(std::sync::Arc::clone(cached));
                }
            }
        }
        let mut view = self.build_public(tick)?;
        // finish_round 已按交易所规则计算本轮指示量价，下一拍只读这两个汇总值。
        // 簿变更会推进 book_ver，未变时可复用相同的虚拟量价。
        if phase == DeskPhase::CallAuction && self.config.strategy_mode.is_real() {
            view.opening_indicative = self
                .auction_facts
                .last()
                .filter(|fact| {
                    fact.tick == tick
                        && fact.phase == crate::TradingPhase::CallAuction
                        && !fact.completed
                })
                .and_then(|fact| fact.indicative_price.map(|price| (price, fact.matched_volume)));
        }
        let built = std::sync::Arc::new(view);
        self.view_cache = Some((
            self.book_ver,
            self.market_ver,
            phase,
            std::sync::Arc::clone(&built),
        ));
        Ok(built)
    }

    /// 刀 2a/2b：resting 投影快照（簿版本键缓存；Arc 共享同上）。
    fn resting_snapshot_arc(&mut self) -> std::sync::Arc<Vec<super::protocol::RestingFact>> {
        #[cfg(test)]
        let disabled = Self::projection_cache_disabled();
        #[cfg(not(test))]
        let disabled = false;
        if !disabled {
            if let Some((bv, cached)) = &self.resting_cache {
                if *bv == self.book_ver {
                    return std::sync::Arc::clone(cached);
                }
            }
        }
        let built = std::sync::Arc::new(build_resting_facts(self));
        self.resting_cache = Some((self.book_ver, std::sync::Arc::clone(&built)));
        built
    }

    /// 构造交易部状态。
    pub fn new(setup: DeskSetup, n_groups: usize, config: Arc<GameConfig>) -> Self {
        let initial_tick = setup.initial_tick;
        let market = DeskMarket {
            last_price: setup.initial_price,
            last_close: setup.initial_price,
            day_high: setup.initial_price,
            day_low: setup.initial_price,
            volume_today: 0,
            turnover_today: 0,
            trade_count: 0,
            candle: None,
            minute_closes: Vec::new(),
            minute_bars: Vec::new(),
            recent_prices: VecDeque::new(),
            candles: setup
                .initial_daily_bars
                .iter()
                .map(|&(o, h, l, c, v)| DeskCandle {
                    open: o,
                    high: h,
                    low: l,
                    close: c,
                    volume: v,
                })
                .collect(),
            traded_days_total: setup.initial_traded_days
                + setup
                    .initial_daily_bars
                    .iter()
                    .filter(|&&(_, _, _, _, v)| v > 0)
                    .count() as u64,
        };
        let day_start_tick = if let Some(explicit) = setup.initial_day_start_tick {
            explicit
        } else if setup.initial_market.is_some() {
            initial_tick.saturating_sub(initial_tick % setup.ticks_per_day.max(1))
        } else {
            initial_tick
        };
        let opening_entry = setup
            .auction_ticks
            .saturating_sub(setup.auction_ticks / 3);
        let opening_cleared = setup.auction_ticks > 0
            && initial_tick.saturating_sub(day_start_tick) >= opening_entry;
        DeskState {
            calendar_owner: None,
            initial_calendar_day: None,
            calendar_tick: None,
            setup,
            pending_ex_rights: None,
            config,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            next_serial: 1,
            public_cutoff_serial: 0,
            last_phase: None,
            undo: Vec::new(),
            sealed_drain_tick: None,
            out: vec![Vec::new(); n_groups],
            fills_out: vec![Vec::new(); n_groups],
            receipts_out: vec![Vec::new(); n_groups],
            repurchase_out: vec![Vec::new(); n_groups],
            repurchase_requests: BTreeMap::new(),
            flushed: vec![false; n_groups],
            pending_ops: vec![Vec::new(); n_groups],
            cur_tick: initial_tick,
            day_start_tick,
            #[cfg(test)]
            last_applied_start_for_test: None,
            #[cfg(test)]
            fatal_cleanup_probe_for_test: None,
            cur_round: 0,
            committed_tick: initial_tick,
            committed_hash: 0,
            market,
            fee_sink: 0,
            skipped_orders: 0,
            expired_orders: 0,
            cancelled_orders: 0,
            resting_count: 0,
            opening_cleared,
            clearing_minute: None,
            rolled_day_bars: None,
            drain_cleared_closing: None,
            bars_shipped_today: false,
            trade_facts: Vec::new(),
            retail_facts: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            causal_facts: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            causal_drain_date: None,
            lifecycle_facts: Vec::new(),
            auction_facts: Vec::new(),
            rollback_hash: None,
            book_ver: 0,
            market_ver: 0,
            view_cache: None,
            resting_cache: None,
        }
    }

    /// 当前态哈希（FNV-1a；仅域内容，跨 tick 可比）。
    pub fn state_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        h = fnv(h, self.setup.stock as u64);
        h = fnv(h, self.next_serial);
        h = fnv(h, self.resting_count);
        h = fnv(h, self.market.turnover_today as u64);
        h = fnv(h, self.fee_sink as u64);
        let m = &self.market;
        for v in [
            m.last_price as u64,
            m.last_close as u64,
            m.day_high as u64,
            m.day_low as u64,
            m.volume_today,
            m.trade_count,
            m.minute_closes.len() as u64,
            m.minute_bars.len() as u64,
            m.recent_prices.len() as u64,
        ] {
            h = fnv(h, v);
        }
        for bar in &m.minute_bars {
            h = fnv(h, u64::from(bar.minute_of_day));
            h = fnv(h, bar.open.cents() as u64);
            h = fnv(h, bar.high.cents() as u64);
            h = fnv(h, bar.low.cents() as u64);
            h = fnv(h, bar.close.cents() as u64);
            h = fnv(h, bar.volume_shares);
            h = fnv(h, bar.turnover_cents as u64);
            h = fnv(h, (bar.turnover_cents >> 64) as u64);
            h = fnv(h, bar.trade_count);
        }
        if let Some(c) = m.candle {
            for v in [
                c.open as u64,
                c.high as u64,
                c.low as u64,
                c.close as u64,
                c.volume,
            ] {
                h = fnv(h, v);
            }
        }
        for (minute, close) in &m.minute_closes {
            h = fnv(h, *minute);
            h = fnv(h, *close as u64);
        }
        for &p in &m.recent_prices {
            h = fnv(h, p as u64);
        }
        for (price, level) in self.bids.iter().chain(self.asks.iter()) {
            for o in level {
                h = fnv(h, *price as u64);
                h = fnv(h, o.order_ref.1);
                h = fnv(h, o.owner.0 as u64);
                h = fnv(h, o.owner.1 as u64);
                h = fnv(
                    h,
                    match o.side {
                        Side::Buy => 1u64,
                        Side::Sell => 2u64,
                    },
                );
                h = fnv(h, o.qty);
                h = fnv(h, o.purse as u64);
                h = fnv(h, o.filled_value as u64);
                h = fnv(h, o.filled_qty);
            }
        }
        self.hash_repurchase_sources(h)
    }

    // ── 撤销日志 ──

    fn snapshot_market(&mut self) {
        let m = &self.market;
        self.undo.push(DeskUndo::Market(MarketSnapshot {
            public_cutoff_serial: self.public_cutoff_serial,
            last_phase: self.last_phase,
            last_price: m.last_price,
            last_close: m.last_close,
            day_high: m.day_high,
            day_low: m.day_low,
            volume_today: m.volume_today,
            trade_count: m.trade_count,
            candle: m.candle,
            minute_len: m.minute_closes.len(),
            recent_len: m.recent_prices.len(),
            candles_len: m.candles.len(),
            turnover_today: m.turnover_today,
            bars_len: m.minute_bars.len(),
        }));
    }

    /// 日结会覆写尾 K、消费 rolled 暂存，普通 tick 的 truncate 撤销不足以恢复。
    fn snapshot_drain_market(&mut self) {
        let m = &self.market;
        self.undo
            .push(DeskUndo::DrainMarket(Box::new(DrainMarketSnapshot {
                market: DeskMarket {
                    last_price: m.last_price,
                    last_close: m.last_close,
                    day_high: m.day_high,
                    day_low: m.day_low,
                    volume_today: m.volume_today,
                    turnover_today: m.turnover_today,
                    trade_count: m.trade_count,
                    candle: m.candle,
                    minute_closes: m.minute_closes.clone(),
                    minute_bars: m.minute_bars.clone(),
                    recent_prices: m.recent_prices.clone(),
                    candles: m.candles.last().copied().into_iter().collect(),
                    traded_days_total: m.traded_days_total,
                },
                candles_len: m.candles.len(),
                rolled_day_bars: self.rolled_day_bars.clone(),
                drain_cleared_closing: self.drain_cleared_closing,
                bars_shipped_today: self.bars_shipped_today,
                opening_cleared: self.opening_cleared,
            })));
    }

    /// 逆序回放撤销日志 + 清出口缓冲（Abort/panic 回滚）。
    fn rollback(&mut self) {
        // 刀 2a：Abort/panic 回滚——簿+行情整体恢复（保守双推）。
        self.bump_book_ver();
        self.bump_market_ver();
        self.opening_cleared = false;
        self.day_start_tick = self.cur_tick;
        let undo = std::mem::take(&mut self.undo);
        for entry in undo.into_iter().rev() {
            match entry {
                DeskUndo::RecentPriceAppend { evicted_front } => {
                    self.market
                        .recent_prices
                        .pop_back()
                        .expect("首样本 undo 必须对应本 tick 样本");
                    if let Some(price) = evicted_front {
                        self.market.recent_prices.push_front(price);
                    }
                }
                DeskUndo::RecentPriceTail { previous } => {
                    *self
                        .market
                        .recent_prices
                        .back_mut()
                        .expect("尾价 undo 必须对应本 tick 样本") = previous;
                }
                DeskUndo::RepurchaseRequest { order, before } => {
                    if let Some(request) = before {
                        self.repurchase_requests.insert(order, request);
                    } else {
                        self.repurchase_requests.remove(&order);
                    }
                }
                DeskUndo::Calendar(previous) => self.calendar_tick = previous,
                DeskUndo::Inserted(o) => {
                    self.remove_by_ref(&o.order_ref);
                }
                DeskUndo::Removed(o) => {
                    let level = if o.side == Side::Buy {
                        &mut self.bids
                    } else {
                        &mut self.asks
                    }
                    .entry(o.price)
                    .or_default();
                    level.push_front(o);
                }
                DeskUndo::Mutated(o) => {
                    self.restore_fields(&o);
                }
                DeskUndo::Serial => self.next_serial -= 1,
                DeskUndo::RestingCount(d) => {
                    self.resting_count = (self.resting_count as i64 - d) as u64;
                }
                DeskUndo::Skipped(d) => self.skipped_orders -= d,
                DeskUndo::Expired(d) => self.expired_orders -= d,
                DeskUndo::Cancelled(d) => self.cancelled_orders -= d,
                DeskUndo::FeeSink(d) => self.fee_sink -= d,
                DeskUndo::DrainMarket(s) => {
                    let mut prior = s.market;
                    let mut history = std::mem::take(&mut self.market.candles);
                    history.truncate(s.candles_len);
                    if let Some(tail) = prior.candles.pop() {
                        *history.last_mut().expect("Drain 不得删除已归档 K") = tail;
                    }
                    prior.candles = history;
                    self.market = prior;
                    self.rolled_day_bars = s.rolled_day_bars;
                    self.drain_cleared_closing = s.drain_cleared_closing;
                    self.bars_shipped_today = s.bars_shipped_today;
                    self.opening_cleared = s.opening_cleared;
                }
                DeskUndo::Market(s) => {
                    self.public_cutoff_serial = s.public_cutoff_serial;
                    self.last_phase = s.last_phase;
                    let m = &mut self.market;
                    m.last_price = s.last_price;
                    m.last_close = s.last_close;
                    m.day_high = s.day_high;
                    m.day_low = s.day_low;
                    m.volume_today = s.volume_today;
                    m.trade_count = s.trade_count;
                    m.candle = s.candle;
                    m.minute_closes.truncate(s.minute_len);
                    m.minute_bars.truncate(s.bars_len);
                    m.recent_prices.truncate(s.recent_len);
                    m.candles.truncate(s.candles_len);
                    m.turnover_today = s.turnover_today;
                }
            }
        }
        for buf in &mut self.out {
            buf.clear();
        }
        for buf in &mut self.fills_out {
            buf.clear();
        }
        for buf in &mut self.receipts_out {
            buf.clear();
        }
        for buf in &mut self.repurchase_out {
            buf.clear();
        }
        for f in &mut self.flushed {
            *f = false;
        }
        self.pending_ops.iter_mut().for_each(Vec::clear);
        self.trade_facts.clear();
        self.retail_facts.clear();
        #[cfg(feature = "simulation-diagnostics")]
        self.causal_facts.clear();
        #[cfg(feature = "simulation-diagnostics")]
        {
            self.causal_drain_date = None;
        }
        self.lifecycle_facts.clear();
        self.auction_facts.clear();
        self.cur_tick = self.committed_tick;
        // B2：清算窗标记复位（Err 泄漏防御——Abort/panic 回滚统一恢复点）。
        self.clearing_minute = None;
        self.cur_round = 0;
    }

    fn remove_by_ref(&mut self, order_ref: &OrderRef) {
        // 刀 2a：撤单/成交/TTL/清簿移除——簿内容变。
        self.bump_book_ver();
        for book in [&mut self.bids, &mut self.asks] {
            let mut hit_price: Option<i64> = None;
            for (price, level) in book.iter_mut() {
                let mut drain_at: Option<usize> = None;
                for (i, o) in level.iter().enumerate() {
                    if o.order_ref == *order_ref {
                        drain_at = Some(i);
                        break;
                    }
                }
                if let Some(i) = drain_at {
                    level.remove(i);
                    hit_price = Some(*price);
                    break;
                }
            }
            if let Some(price) = hit_price {
                // Sol 二审修复集 1：回放删除同步清空价档（与 remove_order/
                // apply_maker_fill 同口径）。空档残留会让拍卖清算的
                // keys().next()/next_back() 踩空档提前零成交——
                // best_bid/best_ask 的跳空防御只护连续撮合路径。
                if book.get(&price).is_some_and(|l| l.is_empty()) {
                    book.remove(&price);
                }
                break;
            }
        }
    }

    fn restore_fields(&mut self, snapshot: &DeskOrder) {
        // 刀 2a：undo 回放恢复订单域（purse/量等 resting 面）。
        self.bump_book_ver();
        for book in [&mut self.bids, &mut self.asks] {
            for level in book.values_mut() {
                for o in level.iter_mut() {
                    if o.order_ref == snapshot.order_ref {
                        *o = snapshot.clone();
                    }
                }
            }
        }
    }

    // ── 价格边界（照搬 market.rs，Money 同口径取整）──

    fn money(cents: i64) -> Money {
        Money::from_cents(cents)
    }

    fn price_bound(
        &self,
        reference: Money,
        ratio_bps: u32,
        upward: bool,
    ) -> Result<Money, RuntimeError> {
        let tick = Money::from_cents(1);
        let denominator = i128::from(10_000u32) * i128::from(tick.cents());
        let numerator = i128::from(reference.cents()) * i128::from(ratio_bps);
        let rounded_ticks = (numerator + denominator / 2) / denominator;
        let rounded_cents = i64::try_from(rounded_ticks * i128::from(tick.cents()))
            .map_err(|_| over("涨跌停价溢出"))?;
        let mut bound = Money::from_cents(rounded_cents.max(tick.cents()));
        if upward && bound <= reference {
            bound = reference.add(tick).map_err(|_| over("涨跌停价溢出"))?;
        } else if !upward && bound >= reference {
            bound = reference
                .sub(tick)
                .map_err(|_| over("涨跌停价溢出"))?
                .max(tick);
        }
        Ok(bound)
    }

    /// 涨停价（昨收 × (1+limit)，正数四舍五入至最小价位，至少一档）。
    pub fn up_stop(&self) -> Result<i64, RuntimeError> {
        Ok(self
            .price_bound(
                Self::money(self.market.last_close),
                10_000 + self.setup.limit_bps,
                true,
            )?
            .cents())
    }

    /// 跌停价。
    pub fn down_stop(&self) -> Result<i64, RuntimeError> {
        Ok(self
            .price_bound(
                Self::money(self.market.last_close),
                10_000 - self.setup.limit_bps,
                false,
            )?
            .cents())
    }

    fn best_bid(&self) -> Option<i64> {
        // 防御：跳过空档（键残留而队列空的中间态——remove 路径清理
        // 不完全时的兜底显式化，不静默成交错价）。
        self.bids
            .iter()
            .rev()
            .find(|(_, level)| !level.is_empty())
            .map(|(price, _)| *price)
    }

    fn best_ask(&self) -> Option<i64> {
        self.asks
            .iter()
            .find(|(_, level)| !level.is_empty())
            .map(|(price, _)| *price)
    }

    /// 新的空拍标记与观察点使用当前参考价，不改写最后一笔真实成交。
    fn observation_price(&self) -> i64 {
        if self.market.trade_count == 0 {
            self.market.last_close
        } else {
            self.market.last_price
        }
    }

    /// 连续竞价限价申报基准价（上交所规则 3.3.14：对手一档→本方一档→最新价）。
    fn continuous_reference(&self, side: Side) -> i64 {
        match side {
            Side::Buy => self.best_ask().or_else(|| self.best_bid()),
            Side::Sell => self.best_bid().or_else(|| self.best_ask()),
        }
        .unwrap_or_else(|| self.observation_price())
    }

    /// 价格笼子边界（买上限/卖下限；±2% 与十个最小价位取宽）。
    fn cage_bound(&self, side: Side) -> Result<i64, RuntimeError> {
        let reference = Self::money(self.continuous_reference(side));
        let ten_ticks = 10i64;
        match side {
            Side::Buy => {
                let pct = self.price_bound(reference, 10_200, true)?.cents();
                let minimum = reference
                    .cents()
                    .checked_add(ten_ticks)
                    .ok_or_else(|| over("价格笼子上界溢出"))?;
                Ok(pct.max(minimum))
            }
            Side::Sell => {
                let pct = self.price_bound(reference, 9_800, false)?.cents();
                let maximum = reference
                    .cents()
                    .checked_sub(ten_ticks)
                    .ok_or_else(|| over("价格笼子下界溢出"))?;
                Ok(pct.min(maximum).max(1))
            }
        }
    }

    /// 受理价上限/下限：日涨跌停 ∧ 价格笼子（笼子仅连续竞价 + 配置开启时叠加）。
    /// `rel_tick` 必须为相对当日开盘 `day_start_tick` 的日内 tick（受理路径用 `tick - 1 - day_start_tick`，
    /// 观察路径用 `tick - day_start_tick`），避免跨日切换 tick 粒度或连续末拍出现相位错位。
    fn price_bound_for(
        &self,
        side: Side,
        rel_tick: u64,
        cage: bool,
    ) -> Result<(i64, i64), RuntimeError> {
        self.price_bound_for_close(side, rel_tick, cage, self.market.last_close)
    }

    /// 共用同一选价规则，只显式指定昨收；用于尚未 roll 的下一 Start 观察基。
    fn price_bound_for_close(
        &self,
        side: Side,
        rel_tick: u64,
        cage: bool,
        last_close: i64,
    ) -> Result<(i64, i64), RuntimeError> {
        let up = self
            .price_bound(Self::money(last_close), 10_000 + self.setup.limit_bps, true)?
            .cents();
        let down = self
            .price_bound(
                Self::money(last_close),
                10_000 - self.setup.limit_bps,
                false,
            )?
            .cents();
        if !cage || !self.setup.cage_applies(rel_tick) {
            return Ok((down, up));
        }
        let cage = self.cage_bound(side)?;
        Ok(match side {
            Side::Buy => (down, up.min(cage)),
            Side::Sell => (down.max(cage), up),
        })
    }

    /// 解析价格符号（照搬 market.rs resolve_limit_price + 市价=涨跌停保护）。
    /// 返回 (受理价, 余量是否挂簿)——市价余量不进簿。
    /// Sol 复审修复 1：**市价保护边界=日涨跌停（不含价格笼子）**——
    /// 笼子只作用于限价申报（对齐旧连续管线：笼子校验在 limit 路径）。
    /// 此前把"涨跌停∩笼子"结果用于 Market，卖档 1000/1050、涨停 1100、
    /// 笼子 1020 时市价买吃完首档即停（迁移漂移）。
    fn resolve_price(
        &self,
        rp: RoutedPrice,
        side: Side,
        rel_tick: u64,
    ) -> Result<(i64, bool), RuntimeError> {
        let cage = self.config.price_cage_enabled;
        let (down, up) = self.price_bound_for(side, rel_tick, cage)?;
        let (price, rest_remainder) = match rp {
            RoutedPrice::Fixed(p) => (p, true),
            RoutedPrice::Highest => match side {
                Side::Buy => (up, true),
                Side::Sell => (up, true),
            },
            RoutedPrice::Lowest => (down, true),
            RoutedPrice::Market => {
                // 市价：保护=纯日涨跌停带（笼子不钳——Sol 复审修复 1）。
                let (band_down, band_up) = self.price_bound_for(side, rel_tick, false)?;
                match side {
                    Side::Buy => (band_up, false),
                    Side::Sell => (band_down, false),
                }
            }
        };
        Ok((price, rest_remainder))
    }

    // ── 受理与撮合 ──

    // A group's channel preserves its batch order. At the round fence, admit
    // groups in index order before matching or allocating any order serials.
    fn accept_group_ops(
        &mut self,
        tick: u64,
        group: usize,
        ops: Vec<DeskIn>,
        final_flush: bool,
    ) -> Result<bool, RuntimeError> {
        if self.flushed[group] {
            return Err(over("交易部收到组 final_flush 后的操作"));
        }
        if self.flushed.len() == 1 {
            self.apply_ops(tick, ops)?;
            return Ok(final_flush);
        }
        self.pending_ops[group].extend(ops);
        self.flushed[group] = final_flush;
        if !final_flush || !self.flushed.iter().all(|&done| done) {
            return Ok(false);
        }
        for index in 0..self.pending_ops.len() {
            let ops = std::mem::take(&mut self.pending_ops[index]);
            self.apply_ops(tick, ops)?;
        }
        self.flushed.fill(false);
        Ok(true)
    }

    fn apply_ops(&mut self, tick: u64, ops: Vec<DeskIn>) -> Result<(), RuntimeError> {
        if self.calendar_tick.as_ref().is_some_and(|context| {
            context
                .before_projection()
                .stock(crate::StockId(u32::from(self.setup.stock)))
                .is_ok_and(|clock| clock.date_session_ordinal().is_none())
        }) && !ops.is_empty()
        {
            return Err(over(
                "closed 交易部收到非空错路由 Ops，未分配 serial 或修改资源",
            ));
        }
        for op in ops {
            match op {
                DeskIn::PlaceIssuerRepurchase {
                    owner,
                    request,
                    price,
                    qty,
                    purse,
                } => {
                    self.validate_repurchase_request(owner, request, purse)?;
                    self.place(
                        tick,
                        owner,
                        Side::Buy,
                        RoutedPrice::Fixed(price),
                        qty,
                        purse,
                        Some(request),
                        false,
                        None,
                        #[cfg(feature = "simulation-diagnostics")]
                        super::diagnostics::OperationSource::IssuerRepurchase {
                            plan: request.plan_id,
                        },
                    )?;
                }
                DeskIn::Place {
                    player_order,
                    motive,
                    owner,
                    side,
                    price,
                    qty,
                    purse,
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                } => {
                    self.place(
                        tick,
                        owner,
                        side,
                        price,
                        qty,
                        purse,
                        None,
                        player_order,
                        motive,
                        #[cfg(feature = "simulation-diagnostics")]
                        source,
                    )?;
                }
                DeskIn::CancelBidsBelow { owner, price } => self.cancel_all_for(
                    tick,
                    owner,
                    Some(price),
                    #[cfg(feature = "simulation-diagnostics")]
                    super::diagnostics::OperationSource::ObservedNpc {
                        kind: crate::AccountKind::Hot,
                        observed_tick: tick,
                    },
                )?,
                DeskIn::CancelAll {
                    owner,
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                } => self.cancel_all_for(
                    tick,
                    owner,
                    None,
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                )?,
                DeskIn::Cancel {
                    owner,
                    order,
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                } => self.cancel_one(
                    tick,
                    owner,
                    order,
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                )?,
            }
        }
        Ok(())
    }

    /// 受理下单：相位门禁 → 数量上限 → 整手 → 价格合法 → 带/笼 → 撮合/积累 → 挂簿。
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        tick: u64,
        owner: Owner,
        side: Side,
        rp: RoutedPrice,
        qty: u64,
        purse: i64,
        repurchase: Option<super::RepurchaseRequestKey>,
        player_order: bool,
        motive: Option<super::opening_motive::OpeningMotive>,
        #[cfg(feature = "simulation-diagnostics")] source: super::diagnostics::OperationSource,
    ) -> Result<(), RuntimeError> {
        // D5 复核（off-by-one 对齐）：本拍处理的委托属上一收束点到本拍
        // 的相位窗——旧管线 step(N) 的受理判定用 phase(N-1)（PreOpen 拒
        // 收等门禁在边界拍生效）；desk 的 begin_tick 相位推导用 N，此处
        // 与旧管线同基准取 N-1（开盘清算切换检测同用 prev_phase 式）。
        let rel_prev = tick.saturating_sub(1).saturating_sub(self.day_start_tick);
        let phase = self.setup.phase_at(rel_prev);
        let is_market = matches!(rp, RoutedPrice::Market);
        // 相位门禁：盘前拒收；竞价阶段只收限价。
        if phase == DeskPhase::PreOpen || (phase == DeskPhase::CallAuction && self.opening_cleared)
        {
            self.reject(
                owner,
                side,
                qty,
                purse,
                ReceiptKind::PhaseRejected,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        if (phase == DeskPhase::CallAuction || phase == DeskPhase::ClosingAuction) && is_market {
            self.reject(
                owner,
                side,
                qty,
                purse,
                ReceiptKind::AuctionLimitOrderRequired,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        // 数量：非零 + 单笔上限（类别差异：主板/创业板 × 限价/市价）。
        let cap = if is_market {
            self.setup.max_order_qty_market
        } else {
            self.setup.max_order_qty_limit
        };
        if qty == 0 {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "交易部 {} 收到 qty=0 下单（组端校验缺失）",
                    self.setup.stock
                ),
            });
        }
        if !player_order && qty > u64::from(cap) {
            self.reject(
                owner,
                side,
                qty,
                purse,
                ReceiptKind::ExceedsOrderCap,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        // 买入整手（卖出零股一次性由组端校验——持仓知识在本组）。
        if side == Side::Buy && qty.rem_euclid(u64::from(self.config.lot_size)) != 0 {
            self.reject(
                owner,
                side,
                qty,
                purse,
                ReceiptKind::NotRoundLot,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        // 价格：正数 + tick 整数倍（最小价位 0.01 元）。
        let (price, rest_remainder) = self.resolve_price(rp, side, rel_prev)?;
        if price <= 0 {
            self.reject(
                owner,
                side,
                qty,
                purse,
                ReceiptKind::PriceOutOfBand,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        // 涨跌停带（闭区间）与价格笼子。市价按纯带校验（Sol 复审
        // 修复 1：保护边界不含笼子——笼子内限价与带外拒收口径不变）。
        let cage = self.config.price_cage_enabled;
        let (down, up) = if is_market {
            self.price_bound_for(side, rel_prev, false)?
        } else {
            self.price_bound_for(side, rel_prev, cage)?
        };
        if price < down || price > up {
            // Sol 终审四审价格族：笼子内限价的带内越界=笼子拒收（区别
            // 于涨跌停带外）——两 kind 分开映射引擎事件域的两个
            // RejectionReason（PriceCageExceeded/LimitExceeded）。
            let band = self.price_bound_for(side, rel_prev, false)?;
            let kind = if price >= band.0 && price <= band.1 {
                ReceiptKind::PriceCageExceeded
            } else {
                ReceiptKind::PriceOutOfBand
            };
            self.reject(
                owner,
                side,
                qty,
                purse,
                kind,
                repurchase,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            )?;
            return Ok(());
        }
        if purse < 0 || (side == Side::Sell && purse != 0) {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "交易部 {} purse 非法：side={side:?}, purse={purse}",
                    self.setup.stock
                ),
            });
        }
        // 先验证深度及本单的增量上界；后续成交只会减量，post Quote 不新增溢出点。
        #[cfg(feature = "simulation-diagnostics")]
        let causal_before = {
            let before = self.causal_quote()?;
            let depth = match side {
                Side::Buy => before.bid_depth,
                Side::Sell => before.ask_depth,
            };
            depth
                .checked_add(qty)
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "causal Quote 申报增量溢出：stock={} qty={qty}",
                        self.setup.stock
                    ),
                })?;
            before
        };
        // Sol 三轮修复 2（即时单序号推进）：申报取号即消费（A 股语义：
        // 每笔申报消耗一个序号）——此前仅在挂簿路径（rest_inner）推进，
        // 即成/即撤的即时单不推进，同账户同股连续两笔空盘市价单产生
        // **同一订单 ID** 的两条 Cancelled，后续挂簿单复用该 ID。
        let order_ref = (self.setup.stock, self.next_serial);
        // Sol 六审收官复核阻断 1：place 取号同守 2^32 checked（v6 方案 A
        // 的"低 32 位恒等"前提——reject 路径已有，此处遗漏）。
        self.next_serial = self
            .next_serial
            .checked_add(1)
            .filter(|next| *next <= 0xFFFF_FFFF)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "交易部 {} desk 序号耗尽 2^32 编码域（订单身份无法再合成 wire 域内 id）",
                    self.setup.stock
                ),
            })?;
        self.undo.push(DeskUndo::Serial);
        let order = DeskOrder {
            motive,
            order_ref,
            owner,
            side,
            price,
            qty,
            purse,
            filled_value: 0,
            filled_qty: 0,
            charged_commission: 0,
            charged_stamp_tax: 0,
            charged_transfer_fee: 0,
            expire_tick: self
                .stock_tick_after()?
                .checked_add(self.setup.order_ttl_ticks)
                .ok_or_else(|| over("本股委托 TTL 溢出"))?,
        };
        if let Some(request) = repurchase {
            self.open_repurchase_source(&order, request)?;
        }
        self.retail_facts
            .push(super::retail_lifecycle::RawFact::Submitted {
                order: order_ref,
                owner,
                side,
                qty,
            });
        #[cfg(feature = "simulation-diagnostics")]
        {
            self.note_causal(super::diagnostics::DeskCausalKind::Submitted {
                order: order_ref,
                owner,
                side,
                qty,
                source,
                before: causal_before,
            });
        }
        match phase {
            DeskPhase::CallAuction | DeskPhase::ClosingAuction => {
                // 集合竞价：只积累不撮合（受理价已解析——purse 先收敛）。
                let mut order = order;
                self.trim_buy_purse_to_exact(&mut order)?;
                self.rest(order);
            }
            DeskPhase::PreOpen | DeskPhase::Continuous => {
                let mut order = order;
                self.match_incoming(
                    tick,
                    &mut order,
                    #[cfg(feature = "simulation-diagnostics")]
                    if phase == DeskPhase::Continuous {
                        Some(causal_before)
                    } else {
                        None
                    },
                )?;
                if order.qty == 0 {
                    // 全成：purse slack（最坏情况预留 − 实际扣费）退款 + Closed。
                    self.close_order_entities(&order);
                } else if rest_remainder {
                    self.trim_buy_purse_to_exact(&mut order)?;
                    self.rest(order);
                } else {
                    self.note_terminated(&order, super::protocol::LifecycleKind::Cancelled);
                    #[cfg(feature = "simulation-diagnostics")]
                    {
                        self.note_causal(super::diagnostics::DeskCausalKind::MarketRemainder {
                            order: order.order_ref,
                            owner,
                            qty: order.qty,
                        });
                    }
                    self.close_order_entities(&order);
                    self.cancelled_orders += 1;
                    self.undo.push(DeskUndo::Cancelled(1));
                }
            }
        }
        #[cfg(feature = "simulation-diagnostics")]
        self.note_causal(super::diagnostics::DeskCausalKind::Quote(
            self.causal_quote()?,
        ));
        Ok(())
    }

    /// 精确读取单股全簿深度；仅 feature on，成本为 O(本股挂单数)。
    #[cfg(feature = "simulation-diagnostics")]
    fn causal_quote(&self) -> Result<super::diagnostics::DeskQuote, RuntimeError> {
        let depth = |book: &BTreeMap<i64, VecDeque<DeskOrder>>| {
            book.values()
                .flat_map(|level| level.iter())
                .try_fold(0u64, |total, order| {
                    total.checked_add(order.qty).ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: format!("causal Quote 深度溢出：stock={}", self.setup.stock),
                        }
                    })
                })
        };
        Ok(super::diagnostics::DeskQuote {
            bid_cents: self.bids.keys().next_back().copied(),
            ask_cents: self.asks.keys().next().copied(),
            bid_depth: depth(&self.bids)?,
            ask_depth: depth(&self.asks)?,
        })
    }

    #[cfg(feature = "simulation-diagnostics")]
    fn note_causal(&mut self, kind: super::diagnostics::DeskCausalKind) {
        self.causal_facts.push(super::diagnostics::DeskCausalFact {
            context: if let Some(ended_date) = self.causal_drain_date {
                super::retail_lifecycle::BatchContext::Drain {
                    ended_date,
                    final_tick: self.cur_tick,
                    stock: self.setup.stock,
                }
            } else {
                super::retail_lifecycle::BatchContext::Tick {
                    tick: self.cur_tick,
                    round: self.cur_round,
                    stock: self.setup.stock,
                }
            },
            kind,
        });
    }

    /// 记录终结事实（Cancelled/Expired）。
    fn note_terminated(&mut self, order: &DeskOrder, kind: super::protocol::LifecycleKind) {
        self.retail_facts
            .push(super::retail_lifecycle::RawFact::Terminated {
                order: order.order_ref,
                owner: order.owner,
                qty: order.qty,
                end: super::retail_lifecycle::Termination::Canceled,
            });
        self.lifecycle_facts
            .push(super::protocol::DeskLifecycleFact {
                stock: self.setup.stock,
                owner: order.owner,
                order_serial: (u64::from(order.order_ref.0) << 32) | order.order_ref.1,
                remaining: order.qty,
                side: order.side,
                price: order.price,
                kind,
            });
    }

    /// 挂簿（记撤销日志+Accepted 生命周期事实）。
    fn rest(&mut self, order: DeskOrder) {
        let fact = self.rest_inner(order);
        self.lifecycle_facts.push(fact);
    }

    /// 挂簿（记撤销日志，不记 Accepted 事实——restore 形态种子直入：
    /// 受理事件已随此前世界交付，重放即重复）。
    fn rest_silent(&mut self, order: DeskOrder) {
        self.rest_inner(order);
    }

    /// 挂簿共用段（返回本单的 Accepted 生命周期事实——调用方决定是否记录）。
    /// 序号已在 place() 取号点消费（Sol 三轮修复 2）——此处不再推进；
    /// restore 种子路径的 next_serial 由 seed.serial+1 的 max 维护。
    fn rest_inner(&mut self, order: DeskOrder) -> super::protocol::DeskLifecycleFact {
        // 刀 2a：挂单入簿。
        self.bump_book_ver();
        let fact = super::protocol::DeskLifecycleFact {
            stock: self.setup.stock,
            owner: order.owner,
            order_serial: (u64::from(order.order_ref.0) << 32) | order.order_ref.1,
            remaining: order.qty,
            side: order.side,
            price: order.price,
            kind: super::protocol::LifecycleKind::Accepted,
        };
        let book = if order.side == Side::Buy {
            &mut self.bids
        } else {
            &mut self.asks
        };
        book.entry(order.price)
            .or_default()
            .push_back(order.clone());
        self.undo.push(DeskUndo::Inserted(order));
        self.resting_count += 1;
        self.undo.push(DeskUndo::RestingCount(1));
        fact
    }

    /// 连续竞价撮合：逐档吃对面最优（价格时间优先），成交价取 maker 价。
    /// 允许同账户自成交，双边照常计费并遵守 T+1 买入冻结。
    fn match_incoming(
        &mut self,
        _tick: u64,
        order: &mut DeskOrder,
        #[cfg(feature = "simulation-diagnostics")] causal_before: Option<
            super::diagnostics::DeskQuote,
        >,
    ) -> Result<(), RuntimeError> {
        loop {
            if order.qty == 0 {
                break;
            }
            let opposite_best = match order.side {
                Side::Buy => self.best_ask(),
                Side::Sell => self.best_bid(),
            };
            let Some(best) = opposite_best else { break };
            let crossed = match order.side {
                Side::Buy => order.price >= best,
                Side::Sell => order.price <= best,
            };
            if !crossed {
                break;
            }
            // 取档首 maker（同价先到先成交）。
            let maker = {
                let book = if order.side == Side::Buy {
                    &self.asks
                } else {
                    &self.bids
                };
                book.get(&best)
                    .and_then(|level| level.front().cloned())
                    .expect("crossed => 档非空")
            };
            let fill_qty = order.qty.min(maker.qty);
            // 连续竞价：成交价=maker 价（对手档申报价，价格改善归 taker）。
            let maker_price = maker.price;
            self.settle_fill(
                order,
                maker,
                fill_qty,
                maker_price,
                #[cfg(feature = "simulation-diagnostics")]
                causal_before,
            )?;
        }
        Ok(())
    }

    /// 单笔成交结算：实体互换 + 费用 + FillFact 双边 + 行情更新（全部记撤销日志）。
    /// `fill_price` 显式传入：连续竞价=maker 价（价格改善归 taker）；集合
    /// 竞价=**清算价**（A 股单一价格原则——所有成交按同一清算价结算，
    /// 沪深交易规则集合竞价撮合制度；对齐旧管线 orderbook.rs
    /// execute_auction_clearing 的 selection.price 口径）。
    fn settle_fill(
        &mut self,
        taker: &mut DeskOrder,
        maker: DeskOrder,
        qty: u64,
        fill_price: i64,
        #[cfg(feature = "simulation-diagnostics")] causal_before: Option<
            super::diagnostics::DeskQuote,
        >,
    ) -> Result<(), RuntimeError> {
        // 刀 2a：成交行情写（last/high/low/量/额/K 演进）。
        self.bump_market_ver();
        let price = fill_price;
        let value = Money::from_cents(price)
            .mul_shares(qty)
            .map_err(|_| over("成交额溢出"))?
            .cents();
        // 快照（撤销日志）：taker 与 maker 变更前状态。
        self.undo.push(DeskUndo::Mutated(taker.clone()));
        self.undo.push(DeskUndo::Mutated(maker.clone()));
        // 分别按腿结算（taker/maker 身份不影响费用，只按 side）。
        let (buy_owner, buy_local, buy_filled_before, buy_purse_before, buy_ref) =
            if taker.side == Side::Buy {
                (
                    taker.owner,
                    taker.owner.1,
                    taker.filled_value,
                    taker.purse,
                    taker.order_ref,
                )
            } else {
                (
                    maker.owner,
                    maker.owner.1,
                    maker.filled_value,
                    maker.purse,
                    maker.order_ref,
                )
            };
        let (sell_owner, sell_local, sell_filled_before, sell_charged_before, sell_ref) =
            if taker.side == Side::Sell {
                (
                    taker.owner,
                    taker.owner.1,
                    taker.filled_value,
                    FeeQuote {
                        commission: Money::from_cents(taker.charged_commission),
                        stamp_tax: Money::from_cents(taker.charged_stamp_tax),
                        transfer_fee: Money::from_cents(taker.charged_transfer_fee),
                    },
                    taker.order_ref,
                )
            } else {
                (
                    maker.owner,
                    maker.owner.1,
                    maker.filled_value,
                    FeeQuote {
                        commission: Money::from_cents(maker.charged_commission),
                        stamp_tax: Money::from_cents(maker.charged_stamp_tax),
                        transfer_fee: Money::from_cents(maker.charged_transfer_fee),
                    },
                    maker.order_ref,
                )
            };
        // 买腿：charge = 成交额 + 边际佣金 + 边际过户费；purse 扣减；得股票实体。
        let charge = buyer_charge(
            &self.config,
            Money::from_cents(buy_filled_before),
            Money::from_cents(value),
        )
        .map_err(|_| over("买腿费用计算失败"))?
        .cents();
        let buy_commission_delta = marginal(
            &self.config,
            Money::from_cents(buy_filled_before),
            Money::from_cents(buy_filled_before + value),
            |c, a| c.commission(a),
        )
        .map_err(|_| over("佣金边际失败"))?
        .cents();
        let buy_transfer_delta = marginal(
            &self.config,
            Money::from_cents(buy_filled_before),
            Money::from_cents(buy_filled_before + value),
            |c, a| c.transfer_fee(a),
        )
        .map_err(|_| over("过户费边际失败"))?
        .cents();
        // purse 防御：不足=组端预留口径 bug（purse 应含费用上限），显式失败不静默负数。
        // D5 adopt 例外：purse=0 的单=构造期迁入的旧簿在途单（无 purse
        // 预留——组端现金实扣走外来成交落账面，Sol 六/七审外来路径），
        // purse 记账维持 0（不透支簿面）。
        let adopt_foreign_buy = buy_purse_before == 0;
        let buy_purse_after = if adopt_foreign_buy {
            0
        } else {
            let after = buy_purse_before - charge;
            if after < 0 {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "交易部 {} 买腿 purse 不足：purse={buy_purse_before}, charge={charge}（组端预留口径 bug）",
                        self.setup.stock
                    ),
                });
            }
            after
        };
        // 卖腿：名义费用 → 实收封顶分配（佣金→印花→过户费）；净得实体。
        let sell_filled_after = sell_filled_before + value;
        let nominal_after = FeeQuote::nominal_for_category(
            &self.config,
            if self.setup.stamp_tax_exempt {
                crate::SecurityCategory::BroadMarketEtf
            } else {
                crate::SecurityCategory::MainBoard
            },
            Side::Sell,
            Money::from_cents(sell_filled_after),
        )
        .map_err(|_| over("卖腿名义费用失败"))?;
        let charged = seller_charge(nominal_after, sell_charged_before, Money::from_cents(value))
            .map_err(|_| over("卖腿费用分配失败"))?;
        // 应用到 taker/maker 副本（写回簿/订单）。买腿 charged 累计=
        // **边际**口径（buy_commission_delta/buy_transfer_delta——与
        // purse 扣减同源；多笔部分成交后 telescoping 恰等于累计
        // nominal，兑现 ledger 审计的 "Buy charged==nominal" 契约。
        // Sol 五审复核阻断 2 修正：此前按每笔完整 nominal 叠加，两笔
        // 各 500 后 charged=1000 > nominal(累计)→verified_live 拒绝 →
        // fault2220）。
        if taker.side == Side::Buy {
            taker.filled_value += value;
            taker.filled_qty += qty;
            taker.purse = buy_purse_after;
            taker.charged_commission += buy_commission_delta;
            taker.charged_transfer_fee += buy_transfer_delta;
            taker.qty -= qty;
        } else {
            taker.filled_value = sell_filled_after;
            taker.filled_qty += qty;
            taker.charged_commission += charged.commission.cents();
            taker.charged_stamp_tax += charged.stamp_tax.cents();
            taker.charged_transfer_fee += charged.transfer_fee.cents();
            taker.qty -= qty;
        }
        let maker_after = {
            let mut m = maker.clone();
            if m.side == Side::Buy {
                m.filled_value += value;
                m.filled_qty += qty;
                m.purse = buy_purse_after;
                m.charged_commission += buy_commission_delta;
                m.charged_transfer_fee += buy_transfer_delta;
                m.qty -= qty;
            } else {
                m.filled_value = sell_filled_after;
                m.filled_qty += qty;
                m.charged_commission += charged.commission.cents();
                m.charged_stamp_tax += charged.stamp_tax.cents();
                m.charged_transfer_fee += charged.transfer_fee.cents();
                m.qty -= qty;
            }
            m
        };
        // 同一个费用核定后的买腿事实先进入公司来源，再允许 maker 终结出口。
        let buy_fill = FillFact {
            order: buy_ref,
            owner: buy_owner,
            side: Side::Buy,
            price,
            qty,
            commission: buy_commission_delta,
            stamp_tax: 0,
            transfer_fee: buy_transfer_delta,
        };
        self.note_repurchase_source(
            buy_ref,
            buy_owner,
            super::RepurchaseSourceKind::Fill(buy_fill),
        );
        // maker 写回：档首扣减或移除。
        self.apply_maker_fill(&maker, maker_after)?;
        // 费用桶（守恒）：双边实收**费用**合计（charge 含成交额，须扣除）。
        let fees_total = (charge - value)
            + charged.commission.cents()
            + charged.stamp_tax.cents()
            + charged.transfer_fee.cents();
        self.fee_sink += fees_total;
        self.undo.push(DeskUndo::FeeSink(fees_total));
        // 双腿成交事实（事件域输入：maker+taker 身份与成交序）。
        let taker_side = taker.side;
        let (maker_id, taker_id) = if taker_side == Side::Buy {
            (maker.owner, taker.owner)
        } else {
            (taker.owner, maker.owner)
        };
        // 双腿实收费用（Sol 五审同拍投影源）：买腿=charge−value（佣金+
        // 过户边际）；卖腿=封顶分配合计。**费用跟归一化身份走**（Sol
        // 六审修复 1：maker 字段恒为卖方、taker 恒为买方——此前按原始
        // taker_side 交换，主动卖时双方费用互换、本拍现金错）。
        let buy_fees = charge - value;
        let sell_fees =
            charged.commission.cents() + charged.stamp_tax.cents() + charged.transfer_fee.cents();
        // 双腿订单身份（归一化同序——Sol 六审修复 2：同拍执行腿投影
        // 按真实订单推进，外部单不得误挂计划子单。Sol 七审修复 1：两
        // 方向统一 (sell_ref, buy_ref)——owner 已固定 (seller, buyer)，
        // 序号按原始方向交换会使主动卖时身份核跳过合法计划成交）。
        let (maker_order, taker_order) = (sell_ref, buy_ref);
        let trade_ordinal =
            u64::try_from(self.trade_facts.len()).map_err(|_| over("trade ordinal 溢出"))?;
        self.retail_facts
            .push(super::retail_lifecycle::RawFact::TradeRef {
                ordinal: trade_ordinal,
            });
        #[cfg(feature = "simulation-diagnostics")]
        let causal_ordinal = trade_ordinal;
        self.trade_facts.push(super::protocol::DeskTradeFact {
            stock: self.setup.stock,
            price,
            qty,
            maker: maker_id,
            taker: taker_id,
            taker_side,
            maker_fees_cents: sell_fees,
            taker_fees_cents: buy_fees,
            // B2 件 3：扣费处直录双腿实收三分项（卖=封顶分配 charged、
            // 买=边际佣金+边际过户且印花恒 0）——与合计同源构造。
            maker_fee_split: crate::fees::FeeComponents {
                commission: charged.commission,
                stamp_tax: charged.stamp_tax,
                transfer_fee: charged.transfer_fee,
            },
            taker_fee_split: crate::fees::FeeComponents {
                commission: Money::from_cents(buy_commission_delta),
                stamp_tax: Money::ZERO,
                transfer_fee: Money::from_cents(buy_transfer_delta),
            },
            maker_order_serial: (u64::from(maker_order.0) << 32) | maker_order.1,
            taker_order_serial: (u64::from(taker_order.0) << 32) | taker_order.1,
        });
        #[cfg(feature = "simulation-diagnostics")]
        if let Some(before) = causal_before {
            use super::diagnostics::{DeskCausalKind, DeskExecutionLeg};
            self.note_causal(DeskCausalKind::Execution {
                ordinal: causal_ordinal,
                seller: DeskExecutionLeg {
                    order: sell_ref,
                    owner: sell_owner,
                    value_before: sell_filled_before,
                },
                buyer: DeskExecutionLeg {
                    order: buy_ref,
                    owner: buy_owner,
                    value_before: buy_filled_before,
                },
                qty,
                price_cents: price,
                side: if self.clearing_minute.is_some() {
                    None
                } else {
                    Some(taker_side)
                },
                before,
            });
        } else {
            self.note_causal(super::diagnostics::DeskCausalKind::Unsupported {
                detail: "本切片尚未接通的Filled/Execution类型",
                source: super::diagnostics::UnsupportedSource::Other,
            });
        }
        // 实体互换：买方得股票、卖方得净额。
        let bg = buy_owner.0 as usize;
        self.out[bg].push(Entity::BoughtShares {
            local: buy_local,
            qty,
        });
        let sg = sell_owner.0 as usize;
        self.out[sg].push(Entity::CashProceeds {
            local: sell_local,
            amount: charged.deliver_cash.cents(),
        });
        // FillFact 双边（信息回流：计划续行/经验/回执聚合）。
        self.fills_out[bg].push(buy_fill);
        self.fills_out[sg].push(FillFact {
            order: sell_ref,
            owner: sell_owner,
            side: Side::Sell,
            price,
            qty,
            commission: charged.commission.cents(),
            stamp_tax: charged.stamp_tax.cents(),
            transfer_fee: charged.transfer_fee.cents(),
        });
        // 行情更新：末笔成交价、日内高低、量、笔数、活动日 K。
        // B2 分钟K桶并入同一循环（不加第二遍遍历）——键=竞价清算窗
        // 固定分钟或连续 tick 推导墙钟分钟。
        let minute_key = self.trade_minute_key()?;
        let m = &mut self.market;
        m.last_price = price;
        m.day_high = m.day_high.max(price);
        m.day_low = m.day_low.min(price);
        m.volume_today += qty as u64;
        m.turnover_today += value;
        m.trade_count += 1;
        {
            // B2 分钟桶聚合走单一事实源纯函数（protocol::minute_bar_apply
            // ——串行安装同函数；value=price×qty 恒正由 settle_fill 上游
            // 校验，u128 乘法在函数内承载）。
            super::protocol::minute_bar_apply(
                &mut m.minute_bars,
                minute_key.0,
                minute_key.1,
                crate::money::Money::from_cents(price),
                qty,
            )?;
        }
        let candle = m.candle.get_or_insert(DeskCandle {
            open: price,
            high: price,
            low: price,
            close: price,
            volume: 0,
        });
        // 占位 K（零成交轮/空簿开盘清算预置，volume=0、OHL=锚定最新价）
        // 不得吸收首笔真实成交的开盘语义：大 A 开盘价=首笔成交价，且
        // B2 分钟 bars 为纯成交口径——若沿用锚定 open/low，成交日日 K 会
        // 与分钟聚合在 OHLC 对账面失配（retained_freeze 不变量显式红）。
        // 昨收锚定仅保留给全日无成交的标记形态（volume 恒 0）。
        if candle.volume == 0 {
            candle.open = price;
            candle.high = price;
            candle.low = price;
        }
        candle.high = candle.high.max(price);
        candle.low = candle.low.min(price);
        candle.close = price;
        candle.volume += qty as u64;
        Ok(())
    }

    /// B2 分钟归一：当前成交所属分钟键。竞价清算窗（`clearing_minute`
    /// 置位）取固定分钟 565/900（旧契约：竞价完成事实归一，不从指示价
    /// 反推）；否则连续竞价按 tick 推导墙钟分钟。其他相位（申报窗/盘前/
    /// 收盘竞价窗）产生连续成交=结构性 bug，显式失败。
    fn trade_minute_key(&self) -> Result<(u16, super::protocol::MinuteBarPhase), RuntimeError> {
        if let Some(key) = self.clearing_minute {
            return Ok(key);
        }
        // 撮合窗基准=cur_tick−1（与 place 的受理基准同式——成交的撮合
        // 语义属上一拍的连续段；sol3r：收盘窗首拍受理的单以连续末拍
        // 基准立即撮合，归连续分钟而非 900）。
        let basis = self
            .cur_tick
            .saturating_sub(1)
            .saturating_sub(self.day_start_tick);
        match self.setup.phase_at(basis) {
            // 共用纯函数已返回 (分钟, Continuous) 键对。
            DeskPhase::Continuous => self.setup.continuous_minute_of_day(basis),
            other => Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "非清算窗的 {other:?} 相位产生成交——分钟归一无定义（stock={}）",
                    self.setup.stock
                ),
            }),
        }
    }

    /// maker 写回：清零移除（记 Removed），否则字段恢复（档首原位）。
    fn apply_maker_fill(
        &mut self,
        maker: &DeskOrder,
        after: DeskOrder,
    ) -> Result<(), RuntimeError> {
        // 刀 2a：成交改 maker 单量（簿）。
        self.bump_book_ver();
        let book = if maker.side == Side::Buy {
            &mut self.bids
        } else {
            &mut self.asks
        };
        let level = book
            .get_mut(&maker.price)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!("maker 档缺失：price={}", maker.price),
            })?;
        let front = level
            .front_mut()
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!("maker 档空：price={}", maker.price),
            })?;
        if front.order_ref != maker.order_ref {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("maker 非档首：{:?}", maker.order_ref),
            });
        }
        if after.qty == 0 {
            let removed = level.pop_front().expect("front 已核验");
            self.undo.push(DeskUndo::Removed(removed));
            self.resting_count -= 1;
            self.undo.push(DeskUndo::RestingCount(-1));
            let book = if maker.side == Side::Buy {
                &mut self.bids
            } else {
                &mut self.asks
            };
            if book.get(&maker.price).is_some_and(|l| l.is_empty()) {
                book.remove(&maker.price);
            }
            // maker 全成闭合：买腿 slack 退款（purse 最坏情况 − 实际扣费）+ Closed 恒发。
            let g = after.owner.0 as usize;
            if after.side == Side::Buy && after.purse > 0 {
                self.out[g].push(Entity::CashRefund {
                    local: after.owner.1,
                    amount: after.purse,
                });
                self.note_repurchase_source(
                    after.order_ref,
                    after.owner,
                    super::RepurchaseSourceKind::Return {
                        amount: after.purse,
                        kind: super::RepurchaseReturnKind::TerminalRefund,
                    },
                );
            }
            self.out[g].push(Entity::Closed {
                local: after.owner.1,
                order_serial: (u64::from(after.order_ref.0) << 32) | after.order_ref.1,
            });
            self.close_repurchase_source(after.order_ref, after.owner);
        } else {
            *front = after;
        }
        Ok(())
    }

    /// 挂簿前买腿 purse 收敛（Sol 终审四审符号价族修复）：组端按最坏
    /// 情况预留 purse（符号价/市价=日涨跌停参考，F §1.5）；desk 解析出
    /// 受理价后，挂簿余量的精确需求 = `buy_purse_limit(受理价, 余量,
    /// 累计成交额)`（与旧管线 escrow 预留公式 `buy_order_reservation`
    /// 同式——价优部分成交的价差沉淀一并收敛）。差额即时以 CashRefund
    /// 退回组端（旧管线"超额预留下一拍释放"的 runtime 等价：组内现金
    /// 经 staging 落账回收，同拍后续意图仍按最坏占用拒收，时序与旧
    /// 管线一致）。purse 低于精确需求=组端/交易部失同步，显式失败。
    fn trim_buy_purse_to_exact(&mut self, order: &mut DeskOrder) -> Result<(), RuntimeError> {
        // 刀 2a：买 purse 精确化（RestingFact purse 域）。
        self.bump_book_ver();
        if order.side != Side::Buy {
            return Ok(());
        }
        let required = buy_purse_limit(
            &self.config,
            Money::from_cents(order.price.max(1)),
            order.qty,
            Money::from_cents(order.filled_value.max(0)),
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!(
                "交易部 {} purse 精确需求计算失败：owner={:?}, price={}, qty={}：{e:?}",
                self.setup.stock, order.owner, order.price, order.qty
            ),
        })?
        .cents();
        if order.purse < required {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "交易部 {} 买腿 purse 低于精确需求（组端预留失同步）：owner={:?}, purse={}, required={required}",
                    self.setup.stock, order.owner, order.purse
                ),
            });
        }
        let refund = order.purse - required;
        if refund > 0 {
            order.purse = required;
            self.out[order.owner.0 as usize].push(Entity::CashRefund {
                local: order.owner.1,
                amount: refund,
            });
            self.note_repurchase_source(
                order.order_ref,
                order.owner,
                super::RepurchaseSourceKind::Return {
                    amount: refund,
                    kind: super::RepurchaseReturnKind::PriceImprovement,
                },
            );
        }
        Ok(())
    }

    /// 终结挂单实体出口：买单 purse 余额退款 / 卖单余股回流（零额不推）+
    /// Closed 恒发（零额终结也必须发，否则在途登记泄漏）。
    fn close_order_entities(&mut self, order: &DeskOrder) {
        let g = order.owner.0 as usize;
        match order.side {
            Side::Buy => {
                if order.purse > 0 {
                    self.out[g].push(Entity::CashRefund {
                        local: order.owner.1,
                        amount: order.purse,
                    });
                    self.note_repurchase_source(
                        order.order_ref,
                        order.owner,
                        super::RepurchaseSourceKind::Return {
                            amount: order.purse,
                            kind: super::RepurchaseReturnKind::TerminalRefund,
                        },
                    );
                }
            }
            Side::Sell => {
                if order.qty > 0 {
                    self.out[g].push(Entity::RefundedShares {
                        local: order.owner.1,
                        qty: order.qty,
                    });
                }
            }
        }
        self.out[g].push(Entity::Closed {
            local: order.owner.1,
            order_serial: (u64::from(order.order_ref.0) << 32) | order.order_ref.1,
        });
        self.close_repurchase_source(order.order_ref, order.owner);
    }

    /// 移除挂单（记 Removed）。
    fn remove_order(&mut self, order: &DeskOrder) {
        // 刀 2a：直接簿移除（drain/撤单路径——不走 remove_by_ref）。
        self.bump_book_ver();
        let book = if order.side == Side::Buy {
            &mut self.bids
        } else {
            &mut self.asks
        };
        if let Some(level) = book.get_mut(&order.price) {
            if let Some(pos) = level.iter().position(|o| o.order_ref == order.order_ref) {
                let removed = level.remove(pos).expect("position 已核验");
                self.undo.push(DeskUndo::Removed(removed));
                self.resting_count -= 1;
                self.undo.push(DeskUndo::RestingCount(-1));
                if level.is_empty() {
                    book.remove(&order.price);
                }
            }
        }
    }

    /// 对齐撤单：撤该 owner 全部挂单（实体原路回流）。撤单窗口门禁在组端不知相位，
    /// 由交易部统一裁决。
    fn cancel_all_for(
        &mut self,
        tick: u64,
        owner: Owner,
        bids_below: Option<i64>,
        #[cfg(feature = "simulation-diagnostics")] source: super::diagnostics::OperationSource,
    ) -> Result<(), RuntimeError> {
        // D5 off-by-one 对齐：撤单门禁与受理同窗（phase(tick-1 - day_start_tick)）。
        let allowed = self
            .setup
            .allows_cancel(tick.saturating_sub(1).saturating_sub(self.day_start_tick));
        let targets: Vec<DeskOrder> = self
            .bids
            .values()
            .chain(self.asks.values())
            .flat_map(|l| l.iter())
            .filter(|o| {
                o.owner == owner
                    && bids_below.is_none_or(|price| o.side == Side::Buy && o.price < price)
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        if !allowed {
            for o in targets {
                self.receipts_out[owner.0 as usize].push(DeskReceipt {
                    order: o.order_ref,
                    owner,
                    kind: ReceiptKind::CancelWindowClosed,
                });
            }
            return Ok(());
        }
        // 单线程纯删除：先验总深度，随后每次 post Quote 不会新增溢出。
        #[cfg(feature = "simulation-diagnostics")]
        self.causal_quote()?;
        for o in targets {
            self.note_terminated(&o, super::protocol::LifecycleKind::Cancelled);
            self.remove_order(&o);
            self.close_order_entities(&o);
            self.cancelled_orders += 1;
            self.undo.push(DeskUndo::Cancelled(1));
            #[cfg(feature = "simulation-diagnostics")]
            {
                self.note_causal(super::diagnostics::DeskCausalKind::Cancelled {
                    order: o.order_ref,
                    owner,
                    qty: o.qty,
                    source,
                });
                self.note_causal(super::diagnostics::DeskCausalKind::Quote(
                    self.causal_quote()?,
                ));
            }
        }
        Ok(())
    }

    /// 定向撤单：命中撤余量；未命中=已全成（显式业务回执）。
    fn cancel_one(
        &mut self,
        tick: u64,
        owner: Owner,
        order: OrderRef,
        #[cfg(feature = "simulation-diagnostics")] source: super::diagnostics::OperationSource,
    ) -> Result<(), RuntimeError> {
        if order.0 != self.setup.stock {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("交易部 {} 收到他股撤单：order={order:?}", self.setup.stock),
            });
        }
        // D5 off-by-one 对齐（含判定序）：撤单窗口门禁先于存在性判定
        // （旧管线相位门禁在路由层先拒——PreOpen 的 Cancel 不论单存否
        // 一律 NotCancelable；desk 先查存在会把窗口关闭误报成
        // OrderNotFound/已全成）。
        if !self
            .setup
            .allows_cancel(tick.saturating_sub(1).saturating_sub(self.day_start_tick))
        {
            self.receipts_out[owner.0 as usize].push(DeskReceipt {
                order,
                owner,
                kind: ReceiptKind::CancelWindowClosed,
            });
            return Ok(());
        }
        let found: Option<DeskOrder> = self
            .bids
            .values()
            .chain(self.asks.values())
            .flat_map(|l| l.iter())
            .find(|o| o.order_ref == order)
            .cloned();
        let kind = match &found {
            Some(o) if o.owner != owner => Some(ReceiptKind::OrderNotFound),
            _ => None,
        };
        if let Some(kind) = kind {
            self.receipts_out[owner.0 as usize].push(DeskReceipt { order, owner, kind });
            return Ok(());
        }
        match found {
            Some(o) => {
                #[cfg(feature = "simulation-diagnostics")]
                self.causal_quote()?;
                self.note_terminated(&o, super::protocol::LifecycleKind::Cancelled);
                self.remove_order(&o);
                self.close_order_entities(&o);
                self.cancelled_orders += 1;
                self.undo.push(DeskUndo::Cancelled(1));
                #[cfg(feature = "simulation-diagnostics")]
                {
                    self.note_causal(super::diagnostics::DeskCausalKind::Cancelled {
                        order,
                        owner,
                        qty: o.qty,
                        source,
                    });
                    self.note_causal(super::diagnostics::DeskCausalKind::Quote(
                        self.causal_quote()?,
                    ));
                }
                Ok(())
            }
            None => {
                self.receipts_out[owner.0 as usize].push(DeskReceipt {
                    order,
                    owner,
                    kind: ReceiptKind::AlreadyFilled,
                });
                Ok(())
            }
        }
    }

    /// 受理拒绝：实体原路退回 + 回执（被拒单消耗序号）。
    #[allow(clippy::too_many_arguments)]
    fn reject(
        &mut self,
        owner: Owner,
        side: Side,
        qty: u64,
        purse: i64,
        kind: ReceiptKind,
        repurchase: Option<super::RepurchaseRequestKey>,
        #[cfg(feature = "simulation-diagnostics")] source: super::diagnostics::OperationSource,
    ) -> Result<(), RuntimeError> {
        #[cfg(feature = "simulation-diagnostics")]
        let causal_before = self.causal_quote()?;
        let order = (self.setup.stock, self.next_serial);
        let g = owner.0 as usize;
        match side {
            Side::Buy => {
                self.out[g].push(Entity::CashRefund {
                    local: owner.1,
                    amount: purse,
                });
            }
            Side::Sell => {
                self.out[g].push(Entity::RefundedShares {
                    local: owner.1,
                    qty,
                });
            }
        }
        // 被拒单与回执共用同一 desk 序号（Closed 携带——组端按订单身份
        // 关联释放，Sol 二审修复集 3）。
        self.out[g].push(Entity::Closed {
            local: owner.1,
            order_serial: (u64::from(self.setup.stock) << 32) | self.next_serial,
        });
        // 同上：2^32 checked（v6 方案 A 守卫——拒收回执身份同域）。
        self.next_serial = self
            .next_serial
            .checked_add(1)
            .filter(|next| *next <= 0xFFFF_FFFF)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "交易部 {} desk 序号耗尽 2^32 编码域（拒收回执身份无法再合成）",
                    self.setup.stock
                ),
            })?;
        self.undo.push(DeskUndo::Serial);
        self.retail_facts
            .push(super::retail_lifecycle::RawFact::Submitted {
                order,
                owner,
                side,
                qty,
            });
        self.retail_facts
            .push(super::retail_lifecycle::RawFact::Terminated {
                order,
                owner,
                qty,
                end: super::retail_lifecycle::Termination::Aborted,
            });
        #[cfg(feature = "simulation-diagnostics")]
        {
            self.note_causal(super::diagnostics::DeskCausalKind::Submitted {
                order,
                owner,
                side,
                qty,
                source,
                before: causal_before,
            });
            self.note_causal(super::diagnostics::DeskCausalKind::Rejected {
                order,
                owner,
                qty,
                kind,
            });
        }
        self.receipts_out[g].push(DeskReceipt { order, owner, kind });
        if let Some(request) = repurchase {
            self.repurchase_out[g].push(super::RepurchaseSourceFact {
                request_key: request,
                owner,
                order_ref: order,
                kind: super::RepurchaseSourceKind::Rejected { reason: kind },
            });
            if purse > 0 {
                self.repurchase_out[g].push(super::RepurchaseSourceFact {
                    request_key: request,
                    owner,
                    order_ref: order,
                    kind: super::RepurchaseSourceKind::Return {
                        amount: purse,
                        kind: super::RepurchaseReturnKind::TerminalRefund,
                    },
                });
            }
            self.repurchase_out[g].push(super::RepurchaseSourceFact {
                request_key: request,
                owner,
                order_ref: order,
                kind: super::RepurchaseSourceKind::Closed,
            });
        }
        self.skipped_orders += 1;
        self.undo.push(DeskUndo::Skipped(1));
        Ok(())
    }

    /// 到期撤销：tick 起点先于本 tick 新意图（对齐 ExpiryShadow 相位时点）。
    fn expire_due(&mut self, tick: u64) {
        let due: Vec<DeskOrder> = self
            .bids
            .values()
            .chain(self.asks.values())
            .flat_map(|l| l.iter())
            .filter(|o| tick >= o.expire_tick)
            .cloned()
            .collect();
        for o in due {
            self.note_terminated(&o, super::protocol::LifecycleKind::Expired);
            #[cfg(feature = "simulation-diagnostics")]
            self.note_causal(super::diagnostics::DeskCausalKind::Unsupported {
                detail: "真实Expired终止生命周期尚未接通",
                source: super::diagnostics::UnsupportedSource::Other,
            });
            self.remove_order(&o);
            self.close_order_entities(&o);
            self.expired_orders += 1;
            self.undo.push(DeskUndo::Expired(1));
        }
    }

    /// 汇总当前簿内全部有效买卖申报用于集合竞价统一定价（允许同账户自成交）。
    fn auction_orders(&self) -> Vec<ClearingOrder> {
        let mut orders = Vec::with_capacity(self.resting_count as usize);
        orders.extend(self.bids.values().rev().flatten().map(|buy| ClearingOrder {
            side: Side::Buy,
            limit: Money::from_cents(buy.price),
            qty: buy.qty,
        }));
        orders.extend(self.asks.values().flatten().map(|sell| ClearingOrder {
            side: Side::Sell,
            limit: Money::from_cents(sell.price),
            qty: sell.qty,
        }));
        orders
    }

    /// 开盘集合竞价一次清算（相位离开申报窗的首个 tick 触发）：
    /// 沪深选价（`select_clearing` 复用）→ 按清算价 FIFO 配对 → 余单保留原档转连续。
    fn execute_opening_clearing(&mut self) -> Result<Option<(i64, u64)>, RuntimeError> {
        // 刀 2a：开盘竞价清算——簿大变+清算价成交。
        self.bump_book_ver();
        self.bump_market_ver();
        self.opening_cleared = true;
        let orders = self.auction_orders();
        let selection = select_clearing(
            &orders,
            Money::from_cents(self.market.last_close),
            self.setup.exchange,
            Money::from_cents(1),
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("开盘清算选价失败：{e:?}"),
        })?;
        // D4（t4 事件面对等）：完结 tick 先产末次指示价事实——
        // AuctionTick 先于 AuctionCompleted（旧管线在竞价窗每 tick
        // 产指示价，完结 tick 含末次；空簿=无交叉，量价如实为零/None）。
        self.auction_facts.push(super::protocol::DeskAuctionFact {
            opening_book: None,
            stock: self.setup.stock,
            tick: self.cur_tick,
            phase: crate::TradingPhase::CallAuction,
            indicative_price: selection.as_ref().map(|s| s.price.cents()),
            matched_volume: selection.as_ref().map(|s| s.volume).unwrap_or(0),
            completed: false,
            imbalance: selection.as_ref().map(|s| s.imbalance).unwrap_or(0),
        });
        let mut decisions = std::collections::BTreeMap::new();
        for order in self.bids.values().chain(self.asks.values()).flatten() {
            let (account, category, motive) = match order.motive {
                Some(reason) => {
                    let (account, category, motive) = reason.describe();
                    (Some(account), category, motive)
                }
                None => (None, "未记录".into(), "未记录决策依据".into()),
            };
            decisions.insert(
                super::group::desk_order_id(order.order_ref.0, order.order_ref.1),
                crate::session::OpeningOrder {
                    account,
                    category,
                    motive,
                    side: order.side,
                    limit: Money::from_cents(order.price),
                    qty: order.qty,
                    filled: 0,
                },
            );
        }
        let mut opening_book = crate::session::OpeningBook::capture(
            Money::from_cents(self.market.last_close),
            selection.as_ref().map(|selected| selected.price),
            decisions
                .values()
                .map(|o| (o.side, o.limit, o.qty)),
        );
        let Some(sel) = selection else {
            let opening_book = (!decisions.is_empty()).then(|| {
                opening_book.orders = Some(decisions.into_values().collect());
                opening_book
            });
            // 空簿清算也产 Completed 事实（清算发生、量恰为零）+ 标记
            // 活动 K（close=最新价、量=0——与旧管线"无成交以收盘价标记"
            // 对齐；此前空簿既无事件也无 K 标记）。
            self.auction_facts.push(super::protocol::DeskAuctionFact {
                opening_book,
                stock: self.setup.stock,
                tick: self.cur_tick,
                phase: crate::TradingPhase::CallAuction,
                indicative_price: None,
                matched_volume: 0,
                completed: true,
                imbalance: 0,
            });
            if self.market.candle.is_none() {
                let last = self.observation_price();
                self.market.candle = Some(super::desk::DeskCandle {
                    open: last,
                    high: last,
                    low: last,
                    close: last,
                    volume: 0,
                });
            }
            return Ok(Some((self.observation_price(), 0)));
        };
        let price = sel.price.cents();
        let first_trade = self.trade_facts.len();
        // P1-2（Sol）：公开成交量=实际成交量（内部选择量只是上界——
        // 自单剔除后可配对量可低于选择量）。开盘清算成交归固定分钟 565。
        let actual = self.execute_clearing_at(
            price,
            sel.volume,
            (
                super::protocol::OPEN_AUCTION_BAR_MINUTE,
                super::protocol::MinuteBarPhase::OpenAuction,
            ),
        )?;
        for trade in &self.trade_facts[first_trade..] {
            for serial in [trade.maker_order_serial, trade.taker_order_serial] {
                decisions
                    .get_mut(&serial)
                    .expect("开盘成交来自清算前有效单")
                    .filled += trade.qty;
            }
        }
        opening_book.orders = Some(decisions.into_values().collect());
        self.auction_facts.push(super::protocol::DeskAuctionFact {
            opening_book: Some(opening_book),
            stock: self.setup.stock,
            tick: self.cur_tick,
            phase: crate::TradingPhase::CallAuction,
            indicative_price: Some(price),
            matched_volume: actual,
            completed: true,
            imbalance: sel.imbalance,
        });
        Ok(Some((price, actual)))
    }

    /// 按清算价配对成交（买卖双方都从最优价 FIFO 取，eligible 按清算价过滤）。
    /// B2 分钟归一：`minute_key` 由清算路径传入（开盘 565/收盘 900）——
    /// 本函数进出对称置/清 `clearing_minute`（Err 也不泄漏标记）。
    fn execute_clearing_at(
        &mut self,
        price: i64,
        volume: u64,
        minute_key: (u16, super::protocol::MinuteBarPhase),
    ) -> Result<u64, RuntimeError> {
        self.clearing_minute = Some(minute_key);
        let result = self.execute_clearing_inner(price, volume);
        self.clearing_minute = None;
        result
    }

    fn execute_clearing_inner(&mut self, price: i64, volume: u64) -> Result<u64, RuntimeError> {
        let mut matched = 0u64;
        loop {
            if matched == volume {
                break;
            }
            let buy = self
                .bids
                .values()
                .next_back()
                .and_then(|level| level.front())
                .cloned();
            let sell = self
                .asks
                .values()
                .next()
                .and_then(|level| level.front())
                .cloned();
            let (Some(buy), Some(sell)) = (buy, sell) else {
                break;
            };
            if buy.price < price || sell.price > price {
                break;
            }
            let qty = buy.qty.min(sell.qty);
            if qty == 0 || matched + qty as u64 > volume {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!("清算数量超界：matched={matched}, qty={qty}, volume={volume}"),
                });
            }
            // 以买方为 taker、卖方为 maker 结算；成交价=**清算价**（单一
            // 价格原则——本函数的 price 形参），费用按成交价双边计。
            let mut taker = buy;
            let maker = sell;
            #[cfg(feature = "simulation-diagnostics")]
            let before = self.causal_quote()?;
            self.settle_fill(
                &mut taker,
                maker,
                qty,
                price,
                #[cfg(feature = "simulation-diagnostics")]
                Some(before),
            )?;
            // taker 全成即闭合；部分成交写回簿（apply_maker_fill 只写 maker——
            // taker 也是簿内单，需对称写回）。
            self.write_back_taker(&taker)?;
            matched += qty as u64;
        }
        Ok(matched)
    }

    /// taker（簿内单）成交后写回：全成移除（slack 退回），否则原位更新。
    fn write_back_taker(&mut self, order: &DeskOrder) -> Result<(), RuntimeError> {
        if order.qty == 0 {
            self.remove_order(order);
            self.close_order_entities(order);
        } else {
            self.restore_fields(order);
        }
        Ok(())
    }

    /// 日界重置：昨收=最新价、日内高低/量清零、活动 K 入历史（F §6.2 步骤 5
    /// 的下一交易日视图；DrainMarket 快照覆盖本重置，AbortDayEnd 可回退）。
    fn roll_day(&mut self) {
        // 刀 2a：日结重置——簿清空+行情跨日。
        self.bump_book_ver();
        self.bump_market_ver();
        // Sol 六审段 1.2 取证修复收尾：新交易日重置开盘清算标记——
        // opening_cleared 只约束本交易日申报窗末的指示价停发与清算触发，
        // 跨日不残留（此前第二日开盘窗被首日标记抑制，
        // batch4_second_day_auction_window 显红）。
        self.opening_cleared = false;
        self.day_start_tick = self.cur_tick;
        // 收盘清算已完成，归档完整当日 K；有成交日仅在此计数一次。
        {
            let m = &mut self.market;
            if let Some(candle) = m.candle.take() {
                if candle.volume > 0 {
                    m.traded_days_total = m.traded_days_total.saturating_add(1);
                }
                m.candles.push(candle);
            }
            m.minute_closes.clear();
        }
        // Drain 内归档后、应答前保留完整当日桶；前一应答未消费则显式暴露。
        debug_assert!(
            self.rolled_day_bars.is_none(),
            "跨日暂存桶未被日结消费（连续日结缺失）"
        );
        // 未跨日手动日结已捎带过（bars_shipped_today）——不再暂存（防
        // 下次日结双计）且**清 live**（复核终核登记 a：day-1 仅 565 一桶
        // 的窄形态会与 day-2 同桶静默合并——多数形态键回退显式 Err，窄
        // 形态必须同样终结）；生产日末 Drain 在 roll 之前尚未捎带。
        if !self.bars_shipped_today {
            let m = &mut self.market;
            self.rolled_day_bars = Some(std::mem::take(&mut m.minute_bars));
        } else {
            // 已随先前 Drain 捎带（未跨日手动日结后再 roll）——不再暂存
            //（防双计）。
            self.market.minute_bars.clear();
        }
        self.bars_shipped_today = false;
        self.reset_market_for_new_day();
    }

    /// 除权候选不写行情；同一行政事务 Commit 才更新交易部权威。
    fn prepare_ex_rights(
        &mut self,
        id: super::protocol::AdminTransactionId,
        request: super::protocol::DeskExRightsRequest,
    ) -> Result<super::protocol::DeskExRightsCandidate, RuntimeError> {
        if self.pending_ex_rights.is_some()
            || request.stock != self.setup.stock
            || request.expected_last_close != self.market.last_close
            || request.reference_price <= 0
            || !self.bids.is_empty()
            || !self.asks.is_empty()
        {
            return Err(over(
                "除权 Prepare 的交易部、收盘价、待处理状态或订单簿不一致",
            ));
        }
        // 显式核验下一交易日涨跌停与两向价格笼子，不能在首 Commit 后才发现溢出。
        crate::market::validate_ex_reference_cents(
            request.reference_price,
            1,
            self.setup.limit_bps,
        )
        .map_err(over)?;
        // 私有线程内临时投影，任何结果都先恢复原行情，再保存 immutable 候选。
        let previous = self.market.last_close;
        self.market.last_close = request.reference_price;
        let view = self.build_public(self.cur_tick.saturating_add(1));
        self.market.last_close = previous;
        let candidate = super::protocol::DeskExRightsCandidate {
            request,
            view: view?,
        };
        self.pending_ex_rights = Some((id, candidate.clone()));
        Ok(candidate)
    }

    fn finish_ex_rights(
        &mut self,
        id: super::protocol::AdminTransactionId,
        commit: bool,
    ) -> Result<super::protocol::DeskExRightsCandidate, RuntimeError> {
        let Some((pending_id, candidate)) = self.pending_ex_rights.as_ref() else {
            return Err(over("除权完成缺少 Prepare"));
        };
        if *pending_id != id {
            return Err(over("除权事务身份不一致"));
        }
        let candidate = candidate.clone();
        self.pending_ex_rights = None;
        if commit {
            self.sealed_drain_tick = self
                .undo
                .iter()
                .any(|entry| matches!(entry, DeskUndo::DrainMarket(_)))
                .then_some(self.cur_tick);
            self.undo.clear();
            self.committed_tick = self.cur_tick;
            self.market.last_close = candidate.request.reference_price;
            self.bump_market_ver();
        }
        Ok(candidate)
    }

    /// 收盘清算与终 K 归档完成后，按真实收盘建立下一日行情基准。
    fn reset_market_for_new_day(&mut self) {
        let m = &mut self.market;
        // 无成交日保留已有除权参考价，不把旧单位最后成交价重新当昨收。
        if m.trade_count > 0 {
            m.last_close = m.last_price;
        }
        m.day_high = m.last_price;
        m.day_low = m.last_price;
        m.volume_today = 0;
        m.turnover_today = 0;
        m.trade_count = 0;
    }

    /// 新 tick 起点：隐式转正 → 行情快照 → 开盘清算 → 到期撤销。
    fn stock_tick_after(&self) -> Result<u64, RuntimeError> {
        let context = self
            .calendar_tick
            .as_ref()
            .ok_or_else(|| over("委托生命周期缺少同拍 Calendar context"))?;
        let row = context
            .before_projection()
            .stock(crate::StockId(u32::from(self.setup.stock)))
            .map_err(|error| over(&error.to_string()))?;
        let ordinal = row
            .date_session_ordinal()
            .ok_or_else(|| over("closed 证券没有市场 TTL 时钟"))?;
        let crate::session::exchange_calendar_model::SharedDayProgress::Trading { completed_ticks } =
            context.before_input().progress
        else {
            return Err(over("TTL before 不是 Trading"));
        };
        ordinal
            .checked_mul(self.setup.ticks_per_day)
            .and_then(|base| base.checked_add(completed_ticks))
            .and_then(|tick| tick.checked_add(1))
            .ok_or_else(|| over("本股市场 TTL 时钟溢出"))
    }

    fn begin_tick(
        &mut self,
        tick: u64,
        calendar: Arc<super::MarketTickContext>,
    ) -> Result<(), RuntimeError> {
        // 下一 tick 首批 Ops(N) = tick N−1 隐式转正。
        self.undo.clear();
        self.sealed_drain_tick = None;
        let previous = self.calendar_tick.replace(calendar);
        self.undo.push(DeskUndo::Calendar(previous));
        self.committed_tick = self.cur_tick;
        self.cur_tick = tick;
        self.cur_round = 0;
        // 委托受理窗口为 N−1；最后一拍及其 Continue 都必须使用当日昨收。
        // 自然日日结的 Drain 在收盘清算后统一归档与 roll，Start 不提前换基准。
        self.snapshot_market();
        let day_tick = tick.saturating_sub(self.day_start_tick);
        let phase = phase_at_tick(
            self.setup.ticks_per_day,
            self.setup.auction_ticks,
            self.setup.closing_auction_ticks,
            day_tick,
        );
        // D5 attention 公开可见性门禁：连续→收盘竞价切换时点记公开截点
        //（老单公开、竞价新单隐藏——旧管线 set_matching_mode 的 cutoff
        // 语义等价，desk 权威域承载）。
        // 【刀 2a 复核建议①锚定】本写点不 bump book_ver——正确性依赖
        // "cutoff 变化必然伴随相位切换"的隐式论证：设置只发生在进
        // ClosingAuction 首 tick（last_phase≠Closing→相位键已变→缓存
        // 必重建）；清零只发生在 Continuous|PreOpen（同理相位键变）。
        // CallAuction 窗内 cutoff 不参与揭示（公开簿恒空）。**未来若
        // 引入同相位内的 cutoff 动态演进，此隐式依赖破坏——必须改为
        // 显式 bump**（独立复核证实现状成立，注释锚定防漂移）。
        if phase == DeskPhase::ClosingAuction
            && self
                .last_phase
                .is_some_and(|p| p != DeskPhase::ClosingAuction)
        {
            self.public_cutoff_serial = self.next_serial;
        }
        // Continuous 与 PreOpen 没有竞价隐藏委托；截点不能跨相位残留进存档。
        if matches!(phase, DeskPhase::Continuous | DeskPhase::PreOpen) {
            self.public_cutoff_serial = 0;
        }
        self.last_phase = Some(phase);
        // 到期撤销先于本 tick 新意图。
        self.expire_due(self.stock_tick_after()?);
        // 批 8b 哈希惰性化：热路径 O(1) 指纹；全量留 Final/回滚冷路径。
        self.committed_hash = (0x9E37_79B9_7F4A_7C15u64 ^ tick).wrapping_mul(0x100000001b3);
        Ok(())
    }

    fn indicative_selection(&self) -> Result<Option<ClearingSelection>, RuntimeError> {
        select_clearing(
            &self.auction_orders(),
            Money::from_cents(self.market.last_close),
            self.setup.exchange,
            Money::from_cents(1),
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("集合竞价虚拟选价失败：{e:?}"),
        })
    }

    /// 竞价窗收束：产出指示价预演事实（AuctionTick——每轮虚拟撮合）。
    /// Sol 六审段 1.2 取证修复（相位基准）：窗判定用**N−1 基准**
    /// （phase_at(tick−1)——与 place() 的受理窗同式；此前 N 基准使
    /// 收盘窗首受理拍多产一拍、日结拍误入新日开盘窗多产指示价——
    /// step_skeleton 逐字段取证实证 a0/a3/a6 t17 多一条、t19 拍内
    /// 多一条）。日结拍（tick%tpd==0）不产窗指示价——其竞价事件由
    /// 日终 Drain 清算承载（AuctionTick+AuctionCompleted）。
    fn note_auction_indicative(&mut self, tick: u64) -> Result<(), RuntimeError> {
        let day_tick_after = tick.saturating_sub(self.day_start_tick);
        if day_tick_after > 0 && day_tick_after == self.setup.ticks_per_day {
            return Ok(());
        }
        let phase = phase_at_tick(
            self.setup.ticks_per_day,
            self.setup.auction_ticks,
            self.setup.closing_auction_ticks,
            tick.saturating_sub(1).saturating_sub(self.day_start_tick),
        );
        if phase != DeskPhase::CallAuction && phase != DeskPhase::ClosingAuction {
            return Ok(());
        }
        // 开盘清算已完成的拍不再产申报窗指示价（09:25 清算后申报窗
        // 结束——旧管线同语义；此前清算拍多产一条尾随指示价，
        // step_skeleton 取证实证 a3 t1/a6 t3）。
        if phase == DeskPhase::CallAuction && self.opening_cleared {
            return Ok(());
        }
        let sel = self.indicative_selection()?;
        self.auction_facts.push(super::protocol::DeskAuctionFact {
            opening_book: None,
            stock: self.setup.stock,
            tick,
            phase: match phase {
                DeskPhase::CallAuction => crate::TradingPhase::CallAuction,
                _ => crate::TradingPhase::ClosingAuction,
            },
            indicative_price: sel.map(|s| s.price.cents()),
            matched_volume: sel.map(|s| s.volume).unwrap_or(0),
            completed: false,
            imbalance: sel.map(|s| s.imbalance).unwrap_or(0),
        });
        Ok(())
    }

    /// Drain 观察基供下一次 Start 使用；手动 Drain 可能先于真实 roll_day。
    fn build_drained_public(&self) -> Result<super::protocol::StockPublic, RuntimeError> {
        let next_tick = self
            .cur_tick
            .checked_add(1)
            .ok_or_else(|| over("日结下一 tick 溢出"))?;
        // 日末 Drain 已在清算后 roll；日中手动 Drain 保留当前昨收。
        // 观察面与下一 Start 的实际受理面共用同一权威，不提前预测自然日。
        let next_close = self.market.last_close;
        // 不走缓存：清算、清余单、桶提取均已结束，必须构建完整的新观察基。
        let mut view = self.build_public(next_tick)?;
        let next_rel = next_tick.saturating_sub(self.day_start_tick);
        let (lower, upper) = self.price_bound_for_close(Side::Buy, next_rel, false, next_close)?;
        let (_, max_buy) = self.price_bound_for_close(
            Side::Buy,
            next_rel,
            self.config.price_cage_enabled,
            next_close,
        )?;
        let (min_sell, _) = self.price_bound_for_close(
            Side::Sell,
            next_rel,
            self.config.price_cage_enabled,
            next_close,
        )?;
        view.daily_upper_limit = upper;
        view.daily_lower_limit = lower;
        view.max_buy_price = max_buy;
        view.min_sell_price = min_sell;
        Ok(view)
    }

    /// 本收束点公共态（协调者安装进下一 tick 广播）。
    fn build_public(&self, tick: u64) -> Result<super::protocol::StockPublic, RuntimeError> {
        let day_tick = tick.saturating_sub(self.day_start_tick);
        // 买向取日涨停与买笼子的较低上界，卖向取日跌停与卖笼子的较高下界。
        // 不得复用买向下界充当卖向下限——连续竞价阶段卖笼子下界高于日跌停。
        let (_, up_buy) = self.price_bound_for(Side::Buy, day_tick, self.config.price_cage_enabled)?;
        let (down_sell, _) =
            self.price_bound_for(Side::Sell, day_tick, self.config.price_cage_enabled)?;
        // D5 attention 公开可见性门禁（A 股制度面）：开盘集合竞价申报窗
        // 公开簿=空（不揭示买卖盘）；收盘竞价只揭示截点前老单；盘前/
        // 连续全公开（竞价清算后的揭示=簿全量）。desk 广播是组内观察
        // （signal/imbalance）与路由（best/depth）的输入——公开面与
        // 真实簿分离。
        let phase = phase_at_tick(
            self.setup.ticks_per_day,
            self.setup.auction_ticks,
            self.setup.closing_auction_ticks,
            day_tick,
        );
        let public_orders: Vec<&DeskOrder> = match phase {
            DeskPhase::CallAuction => Vec::new(),
            DeskPhase::ClosingAuction => self
                .bids
                .values()
                .chain(self.asks.values())
                .flat_map(|level| level.iter())
                .filter(|order| order.order_ref.1 < self.public_cutoff_serial)
                .collect(),
            DeskPhase::PreOpen | DeskPhase::Continuous => self
                .bids
                .values()
                .chain(self.asks.values())
                .flat_map(|level| level.iter())
                .collect(),
        };
        let mut pub_bids: BTreeMap<i64, u64> = BTreeMap::new();
        let mut pub_asks: BTreeMap<i64, u64> = BTreeMap::new();
        for order in &public_orders {
            let level = match order.side {
                Side::Buy => &mut pub_bids,
                Side::Sell => &mut pub_asks,
            };
            *level.entry(order.price).or_default() += order.qty;
        }
        let pub_best_bid = pub_bids.keys().next_back().copied();
        let pub_best_ask = pub_asks.keys().next().copied();
        let imbalance_public = {
            let bid: u64 = pub_bids.values().rev().take(5).sum();
            let ask: u64 = pub_asks.values().take(5).sum();
            let total = bid + ask;
            if total == 0 {
                0.0
            } else {
                (bid as f64 - ask as f64) / total as f64
            }
        };
        Ok(super::protocol::StockPublic {
            opening_indicative: None,
            last_price: self.market.last_price,
            last_close: self.market.last_close,
            best_bid: pub_best_bid,
            best_ask: pub_best_ask,
            max_buy_price: up_buy,
            daily_upper_limit: self.up_stop().unwrap_or(self.market.last_close),
            daily_lower_limit: self.down_stop().unwrap_or(self.market.last_close),
            min_sell_price: down_sell,
            recent_prices: self.market.recent_prices.iter().copied().collect(),
            minute_closes: self.market.minute_closes.clone(),
            // B2：活动桶发布（Arc 共享——成交轮 view 重建时换新，零成交稳态轮缓存命中复用）。
            minute_bars: std::sync::Arc::new(self.market.minute_bars.clone()),
            // D3a-2 观察基：已完成日 K 尾部 250（不过滤）+绝对计数。
            // 刀 2a：尾部 250 直取（原全历史 collect 再 drain 头部——
            // O(全历史)/轮×每股；361 日档每轮多遍历 111 条）。
            daily_bars: {
                let candles = &self.market.candles;
                let start = candles.len().saturating_sub(250);
                candles[start..]
                    .iter()
                    .map(|c| (c.open, c.high, c.low, c.close, c.volume))
                    .collect()
            },
            daily_active: self
                .market
                .candle
                .as_ref()
                .map(|c| (c.open, c.high, c.low, c.close, c.volume)),
            // candle 退役刀 1：与 candle_projection 的 active 8 元组第 7/8
            // 位同源（market.turnover_today/trade_count——发布面与对账
            // 面的 stats 一致性由构造点单点保证）。
            daily_active_turnover_cents: self.market.turnover_today,
            daily_active_trade_count: self.market.trade_count,
            daily_total_completed: self.market.candles.len() as u64,
            daily_total_traded: self.market.traded_days_total,
            volume_today: self.market.volume_today,
            order_book_imbalance: imbalance_public,
            public_cutoff_serial: self.public_cutoff_serial,
            depth_bids: pub_bids
                .iter()
                .rev()
                .take(5)
                .map(|(price, qty)| (*price, *qty))
                .collect(),
            depth_asks: pub_asks
                .iter()
                .take(5)
                .map(|(price, qty)| (*price, *qty))
                .collect(),
        })
    }

    /// 本轮收束：行情收尾（tick 收盘价历史、分钟收盘、零成交 K 占位）→
    /// 出口缓冲 flush（先于 DeskReport，因果基石）。
    fn finish_round(&mut self, tick: u64) -> Result<(), RuntimeError> {
        if let Some(context) = &self.calendar_tick {
            let clock = context
                .before_projection()
                .stock(crate::StockId(u32::from(self.setup.stock)))
                .map_err(|error| over(&error.to_string()))?;
            if clock.date_session_ordinal().is_none() {
                return Ok(());
            }
        }
        // 最后一拍的申报仍属开盘集合竞价。各组交齐后统一清算，再发布盘口。
        let rel_prev = tick.saturating_sub(1).saturating_sub(self.day_start_tick);
        let rel_now = tick.saturating_sub(self.day_start_tick);
        if !self.opening_cleared
            && self.setup.phase_at(rel_prev) == DeskPhase::CallAuction
            && self.setup.phase_at(rel_now) != DeskPhase::CallAuction
        {
            self.execute_opening_clearing()?;
        }
        let continuous = match &self.calendar_tick {
            Some(context) => context.phase_before() == crate::TradingPhase::Continuous,
            None => self.setup.phase_at(rel_prev) == DeskPhase::Continuous,
        };
        if continuous && self.setup.history_len == 0 {
            return Err(over("连续竞价 price_history 的 history_len 必须大于 0"));
        }
        // 零成交也建立占位 K（对齐 record_trade_or_mark 的 or_insert 语义）。
        let last = self.observation_price();
        // 刀 2a 值敏感失效：finish_round 每轮跑（幂等写为主）——只在
        // view 依赖域内容实际变化时推进 market_ver（占位 K 建立/close
        // 变化/recent 窗口滑动不同值/分钟回填），保证零成交稳态轮的
        // view 缓存命中。判定收敛到函数末尾统一 bump。
        let candle_close_changed = self.market.candle.as_ref().is_none_or(|c| c.close != last);
        let candle = self.market.candle.get_or_insert(DeskCandle {
            open: last,
            high: last,
            low: last,
            close: last,
            volume: 0,
        });
        candle.close = last;
        // 竞价窗：指示价预演上行（每轮 AuctionTick 事实）。
        self.note_auction_indicative(tick)?;
        let mut content_changed = candle_close_changed;
        // 与 serial 的 ContinuousMarketData 同口径：本拍 before 必须为连续竞价。
        // 每个逻辑 tick 仅一个样本；Continue 把它更新为最后一轮权威价。
        if continuous {
            if self.cur_round == 0 {
                self.market.recent_prices.push_back(last);
                let evicted_front = if self.market.recent_prices.len() > self.setup.history_len {
                    self.market.recent_prices.pop_front()
                } else {
                    None
                };
                self.undo
                    .push(DeskUndo::RecentPriceAppend { evicted_front });
                content_changed |= evicted_front != Some(last)
                    || self.market.recent_prices.iter().any(|price| *price != last);
            } else {
                let tail = self
                    .market
                    .recent_prices
                    .back_mut()
                    .ok_or_else(|| over("Continue 缺少本 tick 连续竞价价格样本"))?;
                if *tail != last {
                    self.undo
                        .push(DeskUndo::RecentPriceTail { previous: *tail });
                    *tail = last;
                    content_changed = true;
                }
            }
        }
        // 真实 Start context 的 after 仍属于本日；末拍不可被次日取模相位挡住。
        let minute_progress = if let Some(context) = &self.calendar_tick {
            let clock = context
                .after_projection()
                .stock(crate::StockId(u32::from(self.setup.stock)))
                .map_err(|error| over(&error.to_string()))?;
            Some((
                clock
                    .current_date_first_minute_key()
                    .ok_or_else(|| over("closed 证券不可建立分钟"))?,
                u64::from(clock.current_date_completed_minute_count()),
            ))
        } else {
            // 直接 DeskState 单元测试没有消息协议；保留其显式相位输入。
            let phase_now = self.setup.phase_at(tick);
            let continuous = self.setup.continuous_ticks_per_day();
            if matches!(phase_now, DeskPhase::Continuous | DeskPhase::ClosingAuction)
                && continuous > 0
            {
                let day = tick / self.setup.ticks_per_day;
                let elapsed = (tick % self.setup.ticks_per_day)
                    .saturating_sub(self.setup.auction_ticks)
                    .min(continuous);
                let completed = completed_market_minute_count(elapsed, continuous)
                    .map_err(|error| over(&format!("分钟映射失败：{error:?}")))?;
                Some((day * 240, u64::from(completed)))
            } else {
                None
            }
        };
        if let Some((day_base, target_local)) = minute_progress {
            while (self.market.minute_closes.len() as u64) < target_local {
                let idx = self.market.minute_closes.len() as u64;
                self.market.minute_closes.push((day_base + idx, last));
                content_changed = true;
            }
        }
        if content_changed {
            self.bump_market_ver();
        }
        Ok(())
    }

    /// 本轮收束 flush：实体/成交事实/回执聚合批发组线程。
    fn flush_batches(
        &mut self,
        group_txs: &[Sender<super::protocol::GroupIn>],
        tick: u64,
        round: u32,
    ) -> Result<(u64, u64, u64), RuntimeError> {
        let mut entities_total = 0u64;
        let mut fills_total = 0u64;
        let mut receipts_total = 0u64;
        let stock = self.setup.stock;
        let out = std::mem::take(&mut self.out);
        for (g, entities) in out.into_iter().enumerate() {
            let fills = std::mem::take(&mut self.fills_out[g]);
            let receipts = std::mem::take(&mut self.receipts_out[g]);
            let repurchase = std::mem::take(&mut self.repurchase_out[g]);
            if entities.is_empty()
                && fills.is_empty()
                && receipts.is_empty()
                && repurchase.is_empty()
            {
                continue;
            }
            entities_total += entities.len() as u64;
            fills_total += fills.len() as u64;
            receipts_total += receipts.len() as u64;
            let batch = DeskBatch {
                repurchase,
                stock,
                tick,
                round,
                entities,
                fills,
                receipts,
            };
            group_txs[g]
                .send(super::protocol::GroupIn::Batch(batch))
                .map_err(|_| RuntimeError::SendFailed {
                    detail: format!("交易部 {stock} → 组 {g} 实体批次发送失败"),
                })?;
        }
        // take 走的 out 需重建空缓冲（后续轮次/Drain 继续累积）。
        self.out = vec![Vec::new(); group_txs.len()];
        Ok((entities_total, fills_total, receipts_total))
    }

    /// 强撤全部挂单（Drain 日终清簿）。收盘竞价先一次清算再清余单。
    fn drain_all(&mut self) -> Result<Option<(i64, u64)>, RuntimeError> {
        // Sol 六审段 1.2 取证修复（相位口径）：日结 Drain 拍的
        // phase_at 已翻入新日 tick0——收盘清算判定按**上一拍相位**
        // （phase_at(cur_tick−1)，与 place() 的受理窗 N−1 基准同式）
        // 且不与开盘清算共用 opening_cleared 标记（开盘已清算的局
        // 收盘 drain 会被误拦——a3 t19 Completed 缺失的第二根因）。
        // 此前按 phase_at(cur_tick)+!opening_cleared 判定使日结拍恒走
        // 强撤分支：末拍 AuctionTick/AuctionCompleted 全缺
        // （a0/a3/a6 t19 取证实证）。
        if self.cur_tick > self.day_start_tick
            && self
                .setup
                .phase_at((self.cur_tick - 1).saturating_sub(self.day_start_tick))
                == DeskPhase::ClosingAuction
        {
            // 清算前保留真正前一交易日昨收，不能先 roll 再用当日价冒充昨收。
            let orders = self.auction_orders();
            let selection = select_clearing(
                &orders,
                Money::from_cents(self.market.last_close),
                self.setup.exchange,
                Money::from_cents(1),
            )
            .map_err(|e| RuntimeError::ProtocolInvariant {
                detail: format!("收盘清算选价失败：{e:?}"),
            })?;
            // Sol 六审段 1.2 取证修复：收盘竞价 Drain 清算补齐竞价事件
            // 事实（末拍 AuctionTick 指示价 + AuctionCompleted——与
            // execute_opening_clearing 同形态；此前 Drain 清算只撮合
            // 不产事实，日结拍事件流缺 AuctionTick/Completed，与旧
            // 管线 finish 的末拍序列不一致——step_skeleton 逐字段
            // 取证实证 a0/a3 t19 缺两条）。
            let (indicative, matched, imbalance) = match &selection {
                Some(sel) => (Some(sel.price.cents()), sel.volume, sel.imbalance),
                None => (None, 0, 0),
            };
            // 末次指示价预演（事实序：AuctionTick 先于 Completed——
            // 与开盘清算的 D4 注释同序）。
            self.auction_facts.push(super::protocol::DeskAuctionFact {
                opening_book: None,
                stock: self.setup.stock,
                tick: self.cur_tick,
                phase: crate::TradingPhase::ClosingAuction,
                indicative_price: indicative,
                matched_volume: matched,
                completed: false,
                imbalance,
            });
            if let Some(sel) = selection {
                let price = sel.price.cents();
                let actual = self.execute_clearing_at(
                    price,
                    sel.volume,
                    (
                        super::protocol::CLOSING_AUCTION_BAR_MINUTE,
                        super::protocol::MinuteBarPhase::ClosingAuction,
                    ),
                )?;
                self.auction_facts.push(super::protocol::DeskAuctionFact {
                    opening_book: None,
                    stock: self.setup.stock,
                    tick: self.cur_tick,
                    phase: crate::TradingPhase::ClosingAuction,
                    indicative_price: Some(price),
                    matched_volume: actual,
                    completed: true,
                    imbalance: sel.imbalance,
                });
                let cleared = Ok(Some((price, actual)));
                // 清算后**继续清余单**（收盘竞价一次清算后清簿——模块
                // 语义；此前清算分支提前 return 使余单跨日残留，
                // sol3r 余 100 不退回/closing_keeps bids 不空两测显红）。
                self.drain_remaining_orders();
                return cleared;
            }
            // 空簿清算也产 Completed（清算发生、量恰为零——开盘清算
            // 空簿分支同语义）。
            self.auction_facts.push(super::protocol::DeskAuctionFact {
                opening_book: None,
                stock: self.setup.stock,
                tick: self.cur_tick,
                phase: crate::TradingPhase::ClosingAuction,
                indicative_price: None,
                matched_volume: 0,
                completed: true,
                imbalance: 0,
            });
            self.drain_remaining_orders();
            return Ok(None);
        }
        self.drain_remaining_orders();
        Ok(None)
    }

    /// 清簿余单（撤单事实+实体回流——收盘清算后的余量与无竞价日的
    /// 全簿同路径）。
    fn drain_remaining_orders(&mut self) {
        let targets: Vec<DeskOrder> = self
            .bids
            .values()
            .chain(self.asks.values())
            .flat_map(|l| l.iter())
            .cloned()
            .collect();
        for o in targets {
            #[cfg(feature = "simulation-diagnostics")]
            self.note_causal(super::diagnostics::DeskCausalKind::DayEnded {
                order: o.order_ref,
                owner: o.owner,
                qty: o.qty,
            });
            self.note_terminated(&o, super::protocol::LifecycleKind::Cancelled);
            self.remove_order(&o);
            self.close_order_entities(&o);
        }
    }

    /// K 线投影（回写 candle_book 用）。
    fn candle_projection(&self) -> (Vec<CandleProjection>, Option<CandleProjection>) {
        let hist = self
            .market
            .candles
            .iter()
            .map(|c| (0i64, c.open, c.high, c.low, c.close, c.volume, 0, 0))
            .collect();
        let active = self.market.candle.as_ref().map(|c| {
            (
                0i64,
                c.open,
                c.high,
                c.low,
                c.close,
                c.volume,
                self.market.turnover_today,
                self.market.trade_count,
            )
        });
        (hist, active)
    }

    /// 期末上交。
    fn final_state(&self) -> DeskFinalState {
        DeskFinalState {
            #[cfg(test)]
            cur_tick_for_test: self.cur_tick,
            #[cfg(test)]
            last_applied_start_for_test: self.last_applied_start_for_test,
            #[cfg(test)]
            next_serial_for_test: self.next_serial,
            stock: self.setup.stock,
            resting: self
                .bids
                .values()
                .chain(self.asks.values())
                .flat_map(|l| l.iter())
                .cloned()
                .collect(),
            skipped_orders: self.skipped_orders,
            expired_orders: self.expired_orders,
            cancelled_orders: self.cancelled_orders,
            fee_sink: self.fee_sink,
            market: self.market.clone(),
            state_hash: self.state_hash(),
            committed_hash: self.committed_hash,
            rollback_hash: self.rollback_hash,
        }
    }
}

#[cfg(test)]
#[path = "desk_repurchase_transport_tests.rs"]
mod repurchase_transport_tests;

#[cfg(test)]
#[path = "desk_price_history_tests.rs"]
mod price_history_tests;

/// 边际费用 helper（与 fees.rs fee_delta 同口径）。
fn marginal(
    config: &GameConfig,
    before: Money,
    after: Money,
    calc: fn(&GameConfig, Money) -> Result<Money, crate::money::MoneyError>,
) -> Result<Money, crate::money::MoneyError> {
    let before_fee = if before == Money::ZERO {
        Money::ZERO
    } else {
        calc(config, before)?
    };
    calc(config, after)?.sub(before_fee)
}

fn over(msg: &str) -> RuntimeError {
    RuntimeError::ProtocolInvariant {
        detail: msg.to_owned(),
    }
}

/// 价格边界计算（照搬 `market.rs price_bound`：基准 × 比率后正数四舍五入至
/// 最小价位 0.01 元，不足一档至少移动一档）。交易部与世界初始视图共用。
pub fn bound_price(reference: Money, ratio_bps: u32, upward: bool) -> Result<Money, String> {
    let tick = Money::from_cents(1);
    let denominator = i128::from(10_000u32) * i128::from(tick.cents());
    let numerator = i128::from(reference.cents()) * i128::from(ratio_bps);
    let rounded_ticks = (numerator + denominator / 2) / denominator;
    let rounded_cents =
        i64::try_from(rounded_ticks * i128::from(tick.cents())).map_err(|e| format!("{e}"))?;
    let mut bound = Money::from_cents(rounded_cents.max(tick.cents()));
    if upward && bound <= reference {
        bound = reference.add(tick).map_err(|e| format!("{e}"))?;
    } else if !upward && bound >= reference {
        bound = reference.sub(tick).map_err(|e| format!("{e}"))?.max(tick);
    }
    Ok(bound)
}

fn fnv(state: u64, value: u64) -> u64 {
    let mut h = state;
    for b in value.to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 交易部主循环（批 3 引擎化）。
/// P2-3（视图内生战役）：在途单观察面组装（bids+asks 全量——费用累计/
/// 余量直取 desk 权威）。DeskReport 携带与 EchoResting 应答共用同源。
fn build_resting_facts(state: &DeskState) -> Vec<super::protocol::RestingFact> {
    let mut orders = Vec::new();
    for (side, book) in [
        (crate::orderbook::Side::Buy, &state.bids),
        (crate::orderbook::Side::Sell, &state.asks),
    ] {
        for (_price, level) in book.iter() {
            for order in level.iter() {
                orders.push(super::protocol::RestingFact {
                    owner: order.owner,
                    side,
                    price: order.price,
                    qty: order.qty,
                    purse: order.purse,
                    filled_value: order.filled_value,
                    filled_qty: order.filled_qty,
                    charged_commission: order.charged_commission,
                    charged_stamp_tax: order.charged_stamp_tax,
                    charged_transfer_fee: order.charged_transfer_fee,
                    order_serial: (u64::from(order.order_ref.0) << 32) | order.order_ref.1,
                });
            }
        }
    }
    orders
}

pub(super) fn seed_prices(prices: &[i64], history_len: usize) -> impl Iterator<Item = i64> + '_ {
    prices[prices.len().saturating_sub(history_len)..]
        .iter()
        .map(|&price| price.max(1))
}

/// 在启动 worker 前装入行情与挂单，首拍观察和后续撮合共用同一份状态。
pub(super) fn prepare_desk(
    mut setup: DeskSetup,
    n_groups: usize,
    config: Arc<GameConfig>,
) -> Result<(DeskState, super::protocol::StockPublic), RuntimeError> {
    let initial_orders = std::mem::take(&mut setup.initial_orders);
    let initial_recent_prices = std::mem::take(&mut setup.initial_recent_prices);
    let initial_market = setup.initial_market.take();
    let initial_public_cutoff = setup.initial_public_cutoff;
    let initial_tick = setup.initial_tick;
    let initial_next_serial = setup.initial_next_serial;
    let mut state = DeskState::new(setup, n_groups, config);
    // D5 restore 等价：种子 tick 价格历史（容量裁剪）。
    state
        .market
        .recent_prices
        .extend(seed_prices(&initial_recent_prices, state.setup.history_len));
    // D5 adopt：旧簿在途单直入初始簿（不撮合；受理事实按种子标记——
    // live 构造期 adopt 照记 Accepted（对齐旧管线 enqueue 后首拍交付
    // 面），restore 形态不重放（save 前事件历史已含，重发即重复）；
    // serial 序=构造期前段，与消息链首单同起 0）。
    for seed in initial_orders {
        // D5 复核修复（Major 1）：serial 域延续（restore=原值；adopt=
        // 构造期自然序）——公开截点语义依赖 serial 单调连续。
        let order_ref = (state.setup.stock, seed.serial);
        state.next_serial = state.next_serial.max(seed.serial.saturating_add(1));
        let order = DeskOrder {
            motive: None,
            order_ref,
            owner: seed.owner,
            side: seed.side,
            price: seed.price,
            qty: seed.qty,
            purse: seed.purse,
            // Sol 五审件 1：累计事实随种子装载（此前归零使续填重算
            // 最低佣金——purse 不足/费用口径漂移）。
            filled_value: seed.filled_value,
            filled_qty: seed.filled_qty,
            charged_commission: seed.charged_commission,
            charged_stamp_tax: seed.charged_stamp_tax,
            charged_transfer_fee: seed.charged_transfer_fee,
            expire_tick: initial_tick.saturating_add(state.setup.order_ttl_ticks),
        };
        if seed.accepted_delivered {
            state.rest_silent(order);
        } else {
            state.rest(order);
        }
    }
    // Sol 四轮修复：恢复链序号游标贯通——initial_next_serial 与种子
    // 单 max+1 取大（空簿也保留已消耗的序号——R26）。
    state.next_serial = state.next_serial.max(initial_next_serial);
    // D5 attention：公开截点种子（restore 链——desk 权威自此起步）。
    state.public_cutoff_serial = initial_public_cutoff;
    // D5 restore 链最后一层：日内行情聚合种子装载（save 点权威——
    // 续拍在 save 聚合之上演进，不再从构造零点覆盖）。
    if let Some(seed) = initial_market {
        let m = &mut state.market;
        m.last_price = seed.last_price;
        m.last_close = seed.last_close;
        m.day_high = seed.day_high;
        m.day_low = seed.day_low;
        m.volume_today = seed.volume_today;
        m.turnover_today = seed.turnover_today;
        m.trade_count = seed.trade_count;
        m.candle = seed
            .candle
            .map(|(open, high, low, close, volume)| DeskCandle {
                open,
                high,
                low,
                close,
                volume,
            });
        m.minute_closes = seed.minute_closes;
        m.minute_bars = seed.minute_bars;
    }
    // 竞价中途恢复时，上一拍已结束，下一拍尚未接收新单。申报尾拍也不能
    // 提前看到 PreOpen 余簿。按恢复簿重建指示量价，不重放历史竞价事件。
    let elapsed = initial_tick.saturating_sub(state.day_start_tick);
    let opening = state.config.strategy_mode.is_real()
        && !state.opening_cleared
        && state.setup.phase_at(elapsed) == DeskPhase::CallAuction;
    let mut view = if opening {
        state.build_public(initial_tick)?
    } else {
        state.build_public(initial_tick.saturating_add(1))?
    };
    if opening && elapsed > 0 {
        view.opening_indicative = state
            .indicative_selection()?
            .map(|selection| (selection.price.cents(), selection.volume));
    }
    if view.recent_prices.is_empty() {
        view.recent_prices.push(view.last_price);
    }
    Ok((state, view))
}

pub(crate) fn desk_main(
    mut state: DeskState,
    rx: Receiver<DeskMsg>,
    group_txs: Vec<Sender<super::protocol::GroupIn>>,
    context: super::worker_context::WorkerContext,
) -> Result<(), RuntimeError> {
    let super::worker_context::WorkerContext {
        up_tx,
        abort,
        shutdown,
        watchdog,
        capture,
    } = context;
    /// D4：消息处理期安装捕获绑定（无捕获零开销；上报在绑定释放后）。
    fn with_capture<R>(
        capture: &Arc<std::sync::Mutex<crate::verification_evidence::PhaseTimingBinding>>,
        work: impl FnOnce() -> R,
    ) -> R {
        let binding = capture.lock().expect("capture 槽锁被 poison").clone();
        crate::verification_evidence::with_phase_timing_binding(binding, work)
    }
    let who = WorkerId::Desk(state.setup.stock);
    let mut result = Ok(());
    loop {
        // Sol 终审三审：退出判定用 shutdown（永久关停）；abort 只管
        // 本 tick 回滚语义（本 worker 失败时置位通知对端）。
        let msg = match worker_recv(&rx, &watchdog, &shutdown, who) {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(e) => {
                abort.store(true, Ordering::SeqCst);
                let _ = up_tx.send(UpMsg::Failed {
                    who,
                    error: e.clone(),
                });
                result = Err(e);
                break;
            }
        };
        if matches!(msg, DeskMsg::EchoCandles) {
            let candles = state.candle_projection();
            if up_tx
                .send(UpMsg::DeskCandles {
                    stock: state.setup.stock,
                    history: candles.0,
                    active: candles.1,
                })
                .is_err()
            {
                abort.store(true, Ordering::SeqCst);
                result = Err(RuntimeError::SendFailed {
                    detail: "交易部 EchoCandles 发送失败".to_owned(),
                });
                break;
            }
            continue;
        }
        if let DeskMsg::Shutdown = &msg {
            break;
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_capture(&capture, || {
                process_msg(&mut state, &group_txs, &up_tx, msg)
            })
        }));
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                abort.store(true, Ordering::SeqCst);
                let _ = up_tx.send(UpMsg::Failed {
                    who,
                    error: e.clone(),
                });
                result = Err(e);
                break;
            }
            Err(payload) => {
                state.rollback();
                state.rollback_hash = Some(state.state_hash());
                abort.store(true, Ordering::SeqCst);
                let _ = up_tx.send(UpMsg::TaskDied { who, payload });
                break;
            }
        }
    }
    let final_state = state.final_state();
    let send = up_tx.send(UpMsg::DeskFinal(Box::new(final_state)));
    if result.is_ok() && send.is_err() {
        result = Err(RuntimeError::SendFailed {
            detail: format!("交易部 {} DeskFinal 发送失败", who),
        });
    }
    result
}

/// 单消息处理（panic 运输保护范围）。
fn process_msg(
    state: &mut DeskState,
    group_txs: &[Sender<super::protocol::GroupIn>],
    up_tx: &CoordinatorSender<UpMsg>,
    msg: DeskMsg,
) -> Result<(), RuntimeError> {
    // typed 市场日终在任何 undo 隔离、清簿、roll 或 flush 之前验证完整日界。
    let msg = match msg {
        DeskMsg::DrainMarket { tick, day } => {
            let source = state
                .calendar_owner
                .as_ref()
                .ok_or_else(|| over("DrainMarket 缺少构造期 source owner"))?;
            let context = state
                .calendar_tick
                .as_ref()
                .ok_or_else(|| over("DrainMarket 缺少本日最后一拍"))?;
            let exchange = match state.setup.exchange {
                crate::StockExchange::Shanghai => crate::calendar::CalendarExchange::Sse,
                crate::StockExchange::Shenzhen => crate::calendar::CalendarExchange::Szse,
            };
            day.validate_for_stock(
                source,
                crate::StockId(u32::from(state.setup.stock)),
                exchange,
                context.day().day_model().current_date(),
            )
            .map_err(|error| over(&error.to_string()))?;
            if tick != state.cur_tick
                || tick != context.after_input().tick
                || context.after_input().progress
                    != crate::session::exchange_calendar_model::SharedDayProgress::TradingCompleted
            {
                return Err(over("DrainMarket 必须匹配本日已完成最后一拍"));
            }
            DeskMsg::Drain
        }
        other => other,
    };
    match msg {
        DeskMsg::ExRightsPrepare { id, request } => {
            let result = state.prepare_ex_rights(id, request);
            up_tx
                .send(UpMsg::DeskAdminReceipt {
                    id,
                    stock: state.setup.stock,
                    phase: super::protocol::AdminPhase::Prepare,
                    result,
                })
                .map_err(|_| over("交易部除权 Prepare 回执发送失败"))?;
        }
        DeskMsg::ExRightsComplete { id, phase } => {
            let result = match phase {
                super::protocol::AdminPhase::Commit => state.finish_ex_rights(id, true),
                super::protocol::AdminPhase::Abort => state.finish_ex_rights(id, false),
                super::protocol::AdminPhase::Prepare => Err(over("除权完成相位无效")),
            };
            up_tx
                .send(UpMsg::DeskAdminReceipt {
                    id,
                    stock: state.setup.stock,
                    phase,
                    result,
                })
                .map_err(|_| over("交易部除权完成回执发送失败"))?;
        }
        #[cfg(test)]
        DeskMsg::InstallFatalCleanupProbeForTest(probe) => {
            assert!(
                state.fatal_cleanup_probe_for_test.replace(probe).is_none(),
                "失败清理观察门不得覆盖未消费配置"
            );
        }
        DeskMsg::EchoResting => {
            // D5 envelope 投影：在途单快照（bids+asks 全量——费用
            // 累计/余量直取 desk 权威）。P2-3 后生产读面走 DeskReport
            // 携带；本应答保留给日结/测试的 live 收集通道。
            let orders = (*state.resting_snapshot_arc()).clone();
            if up_tx
                .send(UpMsg::DeskResting {
                    stock: state.setup.stock,
                    orders,
                    next_serial: state.next_serial,
                })
                .is_err()
            {
                return Err(RuntimeError::SendFailed {
                    detail: "DeskResting 上行失败".to_owned(),
                });
            }
        }
        DeskMsg::BindCalendar { day } => {
            if state.calendar_owner.is_some() || state.calendar_tick.is_some() {
                return Err(over("交易部 Calendar owner 只能在 spawn 静点绑定一次"));
            }
            let exchange = match state.setup.exchange {
                crate::StockExchange::Shanghai => crate::calendar::CalendarExchange::Sse,
                crate::StockExchange::Shenzhen => crate::calendar::CalendarExchange::Szse,
            };
            day.validate_for_stock(
                day.source(),
                crate::StockId(u32::from(state.setup.stock)),
                exchange,
                day.day_model().current_date(),
            )
            .map_err(|error| over(&error.to_string()))?;
            state.calendar_owner = Some(Arc::clone(day.source()));
            state.initial_calendar_day = Some(day);
        }
        DeskMsg::Start { tick, calendar } => {
            if state.pending_ex_rights.is_some() {
                return Err(over("除权行政事务尚未完成，不得启动市场拍"));
            }
            let source = state
                .calendar_owner
                .as_ref()
                .ok_or_else(|| over("Start 缺少构造期 Calendar owner"))?;
            let exchange = match state.setup.exchange {
                crate::StockExchange::Shanghai => crate::calendar::CalendarExchange::Sse,
                crate::StockExchange::Shenzhen => crate::calendar::CalendarExchange::Szse,
            };
            calendar
                .validate_for_stock(
                    source,
                    crate::StockId(u32::from(state.setup.stock)),
                    exchange,
                    calendar.day().day_model().current_date(),
                    crate::session::exchange_calendar_model::SessionTickLayout {
                        ticks_per_day: state.setup.ticks_per_day,
                        auction_ticks: state.setup.auction_ticks,
                        closing_auction_ticks: state.setup.closing_auction_ticks,
                    },
                    calendar.before_input(),
                )
                .map_err(|error| over(&error.to_string()))?;
            if calendar.before_input().tick != state.cur_tick || calendar.after_input().tick != tick
            {
                return Err(over("交易部 Start 与 Calendar before/after tick 不一致"));
            }
            let open = calendar
                .before_projection()
                .stock(crate::StockId(u32::from(state.setup.stock)))
                .map_err(|error| over(&error.to_string()))?
                .date_session_ordinal()
                .is_some();
            if !open
                && (!state.bids.is_empty()
                    || !state.asks.is_empty()
                    || state.resting_count != 0
                    || state.out.iter().any(|batch| !batch.is_empty()))
            {
                return Err(over("closed 交易部仍有活动簿或在途实体"));
            }
            #[cfg(feature = "simulation-diagnostics")]
            {
                state.causal_drain_date = None;
            }
            let previous = state.calendar_tick.clone();
            if open {
                crate::verification_evidence::enter_phase(
                    crate::session::pipeline::TickPhase::ExpiryShadow,
                );
                state.begin_tick(tick, Arc::clone(&calendar))?;
            } else {
                state.undo.clear();
                state.committed_tick = state.cur_tick;
                state.cur_tick = tick;
                state.cur_round = 0;
            }
            if !open {
                state.undo.push(DeskUndo::Calendar(previous));
            }
            state.calendar_tick = Some(calendar);
            crate::verification_evidence::enter_phase(
                crate::session::pipeline::TickPhase::StockProcessing,
            );
            #[cfg(test)]
            {
                state.last_applied_start_for_test = Some(tick);
            }
        }
        DeskMsg::Ops {
            tick,
            round,
            group,
            ops,
            final_flush,
        } => {
            #[cfg(test)]
            if let Some(probe) = state
                .fatal_cleanup_probe_for_test
                .as_ref()
                .filter(|probe| probe.tick == tick)
            {
                probe
                    .events
                    .send(super::protocol::DeskFatalCleanupEventForTest::OpsDequeued {
                        stock: state.setup.stock,
                        tick,
                        round,
                        group,
                        final_flush,
                        ops_len: ops.len(),
                        cur_tick: state.cur_tick,
                    })
                    .map_err(|error| over(&format!("失败清理Ops观察通道断连：{error}")))?;
            }
            if tick != state.cur_tick
                || state
                    .calendar_tick
                    .as_ref()
                    .is_none_or(|context| context.after_input().tick != tick)
            {
                return Err(over("交易部 Ops 缺少同拍合法 Start context"));
            }
            if round != state.cur_round {
                if round == state.cur_round + 1 {
                    state.cur_round = round;
                    for f in &mut state.flushed {
                        *f = false;
                    }
                } else {
                    return Err(RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "交易部 {} Ops 轮次错序：round={round}, 当前={}",
                            state.setup.stock, state.cur_round
                        ),
                    });
                }
            }
            let g = group as usize;
            if g >= state.flushed.len() {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!("交易部 {} 收到越界组索引：{group}", state.setup.stock),
                });
            }
            // D4 相位：撮合处理段（ops 应用+清算收尾）。
            crate::verification_evidence::enter_phase(
                crate::session::pipeline::TickPhase::StockProcessing,
            );
            if state.accept_group_ops(tick, g, ops, final_flush)? {
                // 行情收尾 → 实体批次 flush（先于 DeskReport，因果基石）→ 上报。
                state.finish_round(tick)?;
                let receipts_detail: Vec<DeskReceipt> = state
                    .receipts_out
                    .iter()
                    .flat_map(|b| b.iter().copied())
                    .collect();
                let (entities_out, fills_out, receipts_out) =
                    state.flush_batches(group_txs, tick, round)?;
                let report = DeskReport {
                    stock: state.setup.stock,
                    tick,
                    round,
                    resting_count: state.resting_count,
                    entities_out,
                    receipts_out,
                    committed_hash: state.committed_hash,
                    fills_out,
                    last_price: state.market.last_price,
                    day_high: state.market.day_high,
                    day_low: state.market.day_low,
                    volume_today: state.market.volume_today,
                    trade_count: state.market.trade_count,
                    fee_sink: state.fee_sink,
                    view: state.public_snapshot_arc(tick)?,
                    trades: std::mem::take(&mut state.trade_facts),
                    retail: std::mem::take(&mut state.retail_facts),
                    #[cfg(feature = "simulation-diagnostics")]
                    causal: std::mem::take(&mut state.causal_facts),
                    lifecycle: std::mem::take(&mut state.lifecycle_facts),
                    receipts_out_list: receipts_detail,
                    auction: std::mem::take(&mut state.auction_facts),
                    // P2-3：在途单观察面随报告上行（组装与 DeskResting
                    // 应答同源——EchoResting 应答处同式，见该分支）。
                    resting_orders: state.resting_snapshot_arc(),
                    next_serial: state.next_serial,
                };
                up_tx
                    .send(UpMsg::DeskReport(report))
                    .map_err(|_| RuntimeError::SendFailed {
                        detail: format!("交易部 {} DeskReport 发送失败", state.setup.stock),
                    })?;
            }
        }
        DeskMsg::Abort { tick } => {
            if tick != state.cur_tick {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "交易部 {} Abort tick 错配：{tick} != {}",
                        state.setup.stock, state.cur_tick
                    ),
                });
            }
            state.rollback();
            state.rollback_hash = Some(state.state_hash());
            #[cfg(test)]
            if let Some(probe) = state
                .fatal_cleanup_probe_for_test
                .as_ref()
                .filter(|probe| probe.tick == tick)
            {
                probe
                    .events
                    .send(
                        super::protocol::DeskFatalCleanupEventForTest::AbortApplied {
                            stock: state.setup.stock,
                            tick,
                            cur_tick: state.cur_tick,
                            calendar_tick: state
                                .calendar_tick
                                .as_ref()
                                .map(|calendar| calendar.after_input().tick),
                        },
                    )
                    .map_err(|error| over(&format!("失败清理Abort观察通道断连：{error}")))?;
                probe
                    .after_abort
                    .recv_timeout(std::time::Duration::from_millis(1000))
                    .map_err(|error| {
                        over(&format!("失败清理Abort观察门超过1000ms或断连：{error}"))
                    })?;
            }
        }
        DeskMsg::AbortDayEnd { tick } => {
            if tick != state.cur_tick {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "交易部 {} 日结撤销 tick 错配：{tick} != {}",
                        state.setup.stock, state.cur_tick
                    ),
                });
            }
            // 未进入 Drain 的交易部仍持普通 tick 日志，不可回放。
            if state
                .undo
                .iter()
                .any(|entry| matches!(entry, DeskUndo::DrainMarket(_)))
            {
                state.rollback();
                state.rollback_hash = Some(state.state_hash());
            }
            up_tx
                .send(UpMsg::DayEndAborted {
                    who: WorkerId::Desk(state.setup.stock),
                    tick,
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: format!("交易部 {} 日结撤销确认发送失败", state.setup.stock),
                })?;
        }
        DeskMsg::Drain => {
            // 同一 Start 以来已完成 Drain：Shutdown 的重复请求只取诊断面。
            // AbortDayEnd 消费该日志，重试重新清算；下一 Start 清日志，开启新窗口。
            let already_drained = state.sealed_drain_tick == Some(state.cur_tick)
                || state
                    .undo
                    .iter()
                    .any(|entry| matches!(entry, DeskUndo::DrainMarket(_)));
            let open = match &state.calendar_tick {
                Some(context) => context
                    .before_projection()
                    .stock(crate::StockId(u32::from(state.setup.stock)))
                    .map_err(|error| over(&error.to_string()))?
                    .date_session_ordinal()
                    .is_some(),
                None => {
                    let day = state
                        .initial_calendar_day
                        .as_ref()
                        .ok_or_else(|| over("静点关停缺少显式初始 DayContext"))?;
                    matches!(
                        day.day_model()
                            .stock(crate::StockId(u32::from(state.setup.stock)))
                            .map_err(|error| over(&error.to_string()))?
                            .status(),
                        crate::calendar::DayStatus::Trading
                    )
                }
            };
            if !already_drained && open {
                state.undo.clear();
                state.committed_tick = state.cur_tick;
                state.snapshot_drain_market();
                #[cfg(feature = "simulation-diagnostics")]
                {
                    let day = state
                        .calendar_tick
                        .as_ref()
                        .map(|tick| tick.day())
                        .or(state.initial_calendar_day.as_ref())
                        .ok_or_else(|| over("Drain causal 缺少已校验 DayContext"))?;
                    state.causal_drain_date = Some(day.day_model().current_date());
                }
                state.drain_all()?;
                if state.cur_tick > state.day_start_tick
                    && state.cur_tick - state.day_start_tick == state.setup.ticks_per_day
                {
                    if phase_at_tick(
                        state.setup.ticks_per_day,
                        state.setup.auction_ticks,
                        state.setup.closing_auction_ticks,
                        state.cur_tick - 1 - state.day_start_tick,
                    ) == DeskPhase::ClosingAuction
                    {
                        let candle =
                            state
                                .market
                                .candle
                                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                                    detail: format!(
                                        "交易部 {} 日末清算后缺终 K",
                                        state.setup.stock
                                    ),
                                })?;
                        state.drain_cleared_closing = Some(super::protocol::DeskDayCandleFinal {
                            open: candle.open,
                            high: candle.high,
                            low: candle.low,
                            close: candle.close,
                            volume: candle.volume,
                            turnover_cents: state.market.turnover_today,
                            trade_count: state.market.trade_count,
                        });
                    }
                    // 清算已完成，本日终 K 在归档前保留；roll 后只构造公开读面。
                    if state.market.candle.is_none() {
                        let last = state.observation_price();
                        state.market.candle = Some(DeskCandle {
                            open: last,
                            high: last,
                            low: last,
                            close: last,
                            volume: 0,
                        });
                    }
                    state.roll_day();
                }
                state.flush_batches(group_txs, state.cur_tick, state.cur_round)?;
            }
            up_tx
                .send(UpMsg::DeskDrained {
                    stock: state.setup.stock,
                    fee_sink: state.fee_sink,
                    last_price: state.market.last_price,
                    drained_lifecycle: std::mem::take(&mut state.lifecycle_facts),
                    drained_retail: std::mem::take(&mut state.retail_facts),
                    #[cfg(feature = "simulation-diagnostics")]
                    drained_causal: std::mem::take(&mut state.causal_facts),
                    // 只上行 **drain 自产**的收盘竞价事实——auction_facts
                    // 可能残留拍内窗指示价（日结拍相位窗的 CallAuction
                    // 指示价，其上行随拍内 DeskReport 承载或随 Abort 丢弃；
                    // 混入日结帧会造成事件双载）。
                    drained_auction: state
                        .auction_facts
                        .drain(..)
                        .filter(|f| f.phase == crate::TradingPhase::ClosingAuction)
                        .collect(),
                    // 日末应答取 roll 后完整当日桶；日中手动 Drain 取当前 live 桶。
                    drained_minute_bars: {
                        match state.rolled_day_bars.take() {
                            Some(mut rolled) => {
                                rolled.extend(state.market.minute_bars.iter().copied());
                                state.market.minute_bars.clear();
                                rolled
                            }
                            None => {
                                state.bars_shipped_today = true;
                                state.market.minute_bars.clone()
                            }
                        }
                    },
                    // 日界批：收盘竞价清算成交随应答上行（原随下一拍
                    // DeskReport 迟到——receipt civil_date 取组装时点成
                    // 次日；take 后缓冲清空，杜绝下一拍双报）。
                    drained_trades: std::mem::take(&mut state.trade_facts),
                    // 日界批：当日终 K（含收盘段——install 面/DayBoundary
                    // 事件的权威补真值源）。仅本次 Drain 实际执行了收盘
                    // 清算且归档后携带；closing=0 几何/未跨日
                    // 手动日结=None——install 面维持既有形态（不对
                    // 非收盘段日界补真，防预置历史/双属拍污染）。
                    drained_day_candle: state.drain_cleared_closing.take(),
                    drained_view: std::sync::Arc::new(state.build_drained_public()?),
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: format!("交易部 {} DeskDrained 发送失败", state.setup.stock),
                })?;
        }
        DeskMsg::DrainMarket { .. } => unreachable!("DrainMarket 已完成前置验证"),
        // Shutdown 由主循环拦截，此处防御保留（不可达）。
        DeskMsg::Shutdown => {}
        // EchoCandles 由主循环拦截，此处防御保留（不可达）。
        DeskMsg::EchoCandles => {}
    }
    Ok(())
}
