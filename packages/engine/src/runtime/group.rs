//! NPC 组线程骨架：持有组内账户（现金/持仓/在途登记），决策脚本注入（批 4 换
//! `decide_data`），实体扣除 → 分段 flush → 收实体落账。
//!
//! 失败原子性（F §5.2 组账户行）：
//! - **可逆日志**：本 tick 内每次落账（实体应用）与每次决策期扣除、每次
//!   `foreign_active` 增减都记逆操作；Abort 逆序回放恢复起始值。
//! - **转正点**：收到下一 `Start`（隐式：上一 tick 已成功）——落账 staging 后丢弃
//!   全部本 tick 日志。`Continue` 只触发落账（进可逆日志），**不是**转正点。
//! - **Abort**：逆序回放 + 清 staging + 回到 `committed_tick`（失败后可继续重跑）。

mod opportunity;
mod overnight;
mod rebound;
mod sale_impact;

use super::decision::{decide_account_with_queue_access, NpcProfile, PendingOp};
use super::fees::buy_purse_limit;
use super::opening_motive::OpeningMotive;
use super::plans::PlanChain;
use super::protocol::TickSnapshot;
use super::protocol::{
    AdminRight, DayEndDirective, DeskBatch, DeskIn, GroupIn, GroupReport, RoutedPrice,
    RuntimeError, UpMsg, WorkerId,
};
use super::watchdog::{spin_config, worker_recv_spin};
use super::{Entity, FillFact, GroupIdx, LocalIdx, OrderRef, StockIdx};
use crate::config::GameConfig;
use crate::money::Money;
use crate::orderbook::Side;
use libos::wait::coordinator::CoordinatorSender;
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

#[cfg(all(test, libos_native))]
#[path = "pending_cash_tests.rs"]
mod pending_cash_tests;

#[cfg(all(test, libos_native))]
#[path = "group/observation_borrow_tests.rs"]
mod observation_borrow_tests;

/// ⑤a 收袋刀红证锚（cfg(test)）：due 筛选每拍触达位计数（全进程累计
/// ——测试读增量判别；并行测试用小 fixture 贡献微小，主测量由本测试
/// 的大名册主导）。全扫描路径=名册长/拍；heap 延迟删除路径=O(due 数
/// +陈旧项 pop)。测试 `knife5a_due_filter_touches_due_count_not_roster`
/// 断言 heap 路径触达量 << 名册×拍数（防退化为重扫）。
#[cfg(test)]
pub(crate) static DUE_FILTER_TOUCHED: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// ⑤a 等价合同旋钮（cfg(test)）：true 时 due 筛选走旧全名册线性扫描
///（对照路径——双跑等价测试用：同种子 heap 路径 vs 全扫描路径终态
/// 逐位一致）。生产恒 false（仅编译进测试构建；static 全局态在等价
/// 测试顺序双跑下无交叉——先跑完一个世界再切换）。
#[cfg(test)]
pub(crate) static DUE_FILTER_FULL_SCAN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 组内账户：现金聚合额 + 每股持仓聚合额 + T+1 冻结 + 每股在途挂单登记
/// + 每股成本基（invested/recovered 累计器）。
///   不变量（期末审计断言）：`shares == sellable + frozen_today`（sellable 派生）。
///   成本基口径（D3a-2c 件1，对齐 `Account::apply_buy_settlement` /
///   `apply_sell_settlement`）：invested/recovered 只累计**成交额**
///   （`price × qty`，佣金/过户费/印花税不入账）；清仓（shares 归零）后
///   成本基清零（对齐 session 清仓删除条目——下次买入从零新建）。
///   内联小向量（Seal 攻顶刀 A-1'，协调者批）：GroupAccount 的每股域
///   容器。容量决策数据驱动：现役全部口径股数 P100=5（A/B 探针 5 股、
///   测试 fixture 2 股）——内联容量 8（P100 的 2 的幂上取），此区间内
///   `Clone` = 栈拷贝零堆分配（Seal 分片构建 226μs 的主成本=活跃集 ×
///   7 域 × Vec 堆分配）。spill（len>8）走堆 Vec 语义不变（spill 基准
///   见 inline_account_tests——不劣化验证）。
///   等价面（复核守卫 2）：`Deref<Target=[T]>`——索引/迭代/切片与 Vec
///   兼容（调用点零改动）；`PartialEq` 手写按内容比（Inline/Heap 同内容
///   相等——变体不参与判等，分片对账/测试断言无变体歧义）。
#[derive(Clone, Debug)]
pub enum InlineVec<T: Copy + Default, const N: usize> {
    /// 内联（len≤N——栈存储，Clone=数组拷贝）。
    Inline {
        /// 固定容量存储（尾部长度内有效）。
        data: [T; N],
        /// 有效长度（≤N）。
        len: usize,
    },
    /// 溢出堆（len>N——Vec 语义）。
    Heap(Vec<T>),
}

impl<T: Copy + Default, const N: usize> InlineVec<T, N> {
    /// 定值填充构造（对齐原 `vec![value; len]` 语义；len≤N 内联否则堆）。
    pub fn filled(len: usize, value: T) -> Self {
        if len <= N {
            InlineVec::Inline {
                data: [value; N],
                len,
            }
        } else {
            InlineVec::Heap(vec![value; len])
        }
    }

    /// 内容切片视图（两变体统一）。
    pub fn as_slice(&self) -> &[T] {
        match self {
            InlineVec::Inline { data, len } => &data[..*len],
            InlineVec::Heap(v) => v,
        }
    }

    /// 可变切片视图（长度不变——Inline 短变体写）。
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            InlineVec::Inline { data, len } => &mut data[..*len],
            InlineVec::Heap(v) => v,
        }
    }
}

impl<T: Copy + Default, const N: usize> std::ops::Deref for InlineVec<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T: Copy + Default, const N: usize> std::ops::DerefMut for InlineVec<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

/// 按内容判等（Inline/Heap 同内容相等——变体不参与判等：分片对账与
/// 测试断言的等价面守卫）。
impl<T: Copy + Default + PartialEq, const N: usize> PartialEq for InlineVec<T, N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

/// 迭代兼容（`&Vec<T>` 的 IntoIterator 面——`for x in &account.shares`
/// 调用点零改动；委托切片迭代）。
impl<'a, T: Copy + Default, const N: usize> IntoIterator for &'a InlineVec<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a, T: Copy + Default, const N: usize> IntoIterator for &'a mut InlineVec<T, N> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}

impl<T: Copy + Default + PartialEq, const N: usize> Eq for InlineVec<T, N> {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupAccount {
    /// 现金聚合额（i64 分）。
    pub cash: i64,
    /// 每股持仓聚合额（下标=StockIdx；Seal 攻顶刀 A-1'——InlineVec
    /// 内联容量 8：现役口径 P100=5 股恒内联，clone=栈拷贝零堆分配）。
    pub shares: InlineVec<u64, 8>,
    /// 每股当日买入冻结（T+1：日界解冻，非每 tick——批 5 DayEnd 接线）。
    pub frozen_today: InlineVec<u64, 8>,
    /// 每股在途挂单计数（下标=StockIdx），用于工作单复核和终结对账。
    pub foreign_active: InlineVec<u32, 8>,
    /// 每股累计买入成交额（i64 分，仅成交额——开仓派生 cost_price 消费）。
    pub invested_cents: InlineVec<i64, 8>,
    /// 每股累计卖出成交额（i64 分，仅成交额）。
    pub recovered_cents: InlineVec<i64, 8>,
    /// 每股"曾持有"位（D3a-3 收口：session positions 含清仓后零量条目
    /// ——观察面 held 集成员（sample_discovery_stock 持仓优先采样）；
    /// 组侧 qty=0 无条目概念，以独立位承载。清仓置位、再持有复位）。
    pub ever_held: InlineVec<bool, 8>,
    /// 每股在途卖单余量（Sol 整改 3：child_in_flight 卖票的镜像——
    /// 回写/读面口径"在手+在途"对齐旧管线；挂出加、成交/终结减）。
    pub pending_sell_qty: InlineVec<u64, 8>,
    /// 在途买单 desk 占用累计（分；账户级——**全部**在途买单，不限计划
    /// 链票：挂出 +purse、买腿成交 −实付、CashRefund −退款）。Sol 五审：
    /// 公开现金=组现金+此值（挂出不减、成交实付减、终结不变——旧管线
    /// reservation 观同口径；价优差额自动保留至退款）。
    pub buy_purse_held_cents: i64,
}

impl GroupAccount {
    /// 构造：给定现金与股数（持仓/冻结/在途/成本基清零）。
    pub fn new(cash: i64, n_stocks: usize) -> Self {
        GroupAccount {
            cash,
            shares: InlineVec::filled(n_stocks, 0),
            frozen_today: InlineVec::filled(n_stocks, 0),
            foreign_active: InlineVec::filled(n_stocks, 0),
            invested_cents: InlineVec::filled(n_stocks, 0),
            recovered_cents: InlineVec::filled(n_stocks, 0),
            ever_held: InlineVec::filled(n_stocks, false),
            pending_sell_qty: InlineVec::filled(n_stocks, 0),
            buy_purse_held_cents: 0,
        }
    }

    /// 账户持仓列按 StockId 排列。只对有敞口的股票查本轮异动，卖单在途仍计入敞口。
    fn attention_signal(
        &self,
        signals: &crate::session::AttentionSignals,
        watchlist: Option<&crate::experience::PersonalWatchlist>,
    ) -> f64 {
        signals.personal(
            (0..self.shares.len())
                .map(|idx| (crate::StockId(idx as u32), account_held_qty(self, idx))),
            watchlist,
        )
    }

    /// 可卖（T+1 口径）：持仓 − 当日冻结。
    pub fn sellable(&self, stock: StockIdx) -> u64 {
        self.shares[stock as usize] - self.frozen_today[stock as usize]
    }

    /// 日界解冻：当日买入进入可卖（DayEnd 相位调用；批 5 接线）。
    pub fn unfreeze_t1(&mut self) {
        for f in &mut self.frozen_today {
            *f = 0;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RetailQuoteReview {
    Submit,
    Keep,
    Cancel(StockIdx),
}

/// 每次只复核本人本次判断的股票。一个方向可以有多笔（如追势主单与垫单），
/// 但未收到上一批余单的终结回报前不提交另一批，故在途卖量可辨别方向。
fn review_retail_quote(
    account: &GroupAccount,
    phase: crate::TradingPhase,
    code: Option<crate::StockId>,
    desired_delta: i64,
    wants_immediate_trade: bool,
) -> RetailQuoteReview {
    let Some(code) = code else {
        return RetailQuoteReview::Keep;
    };
    let stock = StockIdx::try_from(code.0).expect("已观察股票必须对应真实交易部");
    if account.foreign_active[stock as usize] == 0 {
        return RetailQuoteReview::Submit;
    }
    if phase != crate::TradingPhase::Continuous || desired_delta == 0 {
        return RetailQuoteReview::Keep;
    }
    let selling = account.pending_sell_qty[stock as usize] > 0;
    // 本人的方向改变，或同向从等待变为愿意接受对手价，才撤掉原有排队。
    // 只发撤单，不能预支未退还的资金或股票。下次本人观察时按当时条件重新报价。
    if selling != (desired_delta < 0) || wants_immediate_trade {
        RetailQuoteReview::Cancel(stock)
    } else {
        RetailQuoteReview::Keep
    }
}

#[allow(clippy::too_many_arguments)]
fn submit_or_review_retail_quote(
    acct: &GroupAccount,
    phase: crate::TradingPhase,
    data: &crate::strategy::StrategyData,
    position: &crate::behavior::PositionDecision,
    market: &crate::strategy::MarketView,
    available: &crate::strategy::SelfView,
    config: &GameConfig,
    opening: Option<crate::strategy::OpeningEstimate>,
    quote_ctx: Option<crate::strategy::RetailQuoteContext>,
) -> (Vec<crate::strategy::Intent>, Option<StockIdx>) {
    // 同股在途只问个人限价是否愿意成交，不能靠重新生成一笔可执行订单判断。
    let wants_immediate_trade = phase == crate::TradingPhase::Continuous
        && position
            .code
            .is_some_and(|code| acct.foreign_active[code.0 as usize] != 0)
        && crate::strategy::retail_wants_immediate_trade(
            data, position, market, available, quote_ctx,
        );
    let review = review_retail_quote(
        acct,
        phase,
        position.code,
        position.desired_delta_shares,
        wants_immediate_trade,
    );
    match review {
        RetailQuoteReview::Submit => (
            crate::strategy::retail_position_decision_to_intents_with_context(
                data, position, market, available, config, opening, quote_ctx,
            ),
            None,
        ),
        RetailQuoteReview::Keep => (Vec::new(), None),
        RetailQuoteReview::Cancel(stock) => (Vec::new(), Some(stock)),
    }
}

struct RetailSubmission {
    ops: Vec<PendingOp>,
    motive: Option<OpeningMotive>,
    cancel: Option<StockIdx>,
}

#[cfg(test)]
mod retail_quote_review_tests {
    use super::*;
    use crate::TradingPhase::{CallAuction, ClosingAuction, Continuous, PreOpen};
    use RetailQuoteReview::{Cancel, Keep, Submit};

    #[test]
    fn retail_quote_review_uses_desired_price_without_spending_locked_resources() {
        use crate::behavior::{DecisionReason, PositionAction, PositionDecision};
        use crate::strategy::{MarketView, RetailQuoteContext, StockView, StrategyData};
        let code = crate::StockId(0);
        let stock = StockView {
            best_bid: Some(Money::from_cents(999)),
            best_ask: Some(Money::from_cents(1_001)),
            last_price: Money::from_cents(1_000),
            min_sell_price: Money::from_cents(900),
            max_buy_price: Money::from_cents(1_100),
            daily_lower_limit: Money::from_cents(900),
            daily_upper_limit: Money::from_cents(1_100),
            recent_prices: vec![],
            recent_market_minute_prices: vec![],
            relative_volume: 1.0,
            order_book_imbalance: 0.0,
            limit_seal_ratio: 0.0,
        };
        let market = MarketView {
            stocks: [(code, stock)].into(),
            tick: 15,
            market_minute: 15,
        };
        let decide = |account: &GroupAccount, desired: i64, executable: i64| {
            let position = PositionDecision {
                code: Some(code),
                action: if desired > 0 {
                    PositionAction::TryBuy
                } else {
                    PositionAction::Exit
                },
                reason: DecisionReason::Momentum,
                target_position_fraction: if desired > 0 { 0.5 } else { 0.0 },
                desired_delta_shares: desired,
                executable_delta_shares: executable,
            };
            submit_or_review_retail_quote(
                account,
                Continuous,
                &StrategyData::retail(1.0, 100, 0.4),
                &position,
                &market,
                &crate::runtime::decision::build_self_view(account),
                &GameConfig::proposed_defaults(),
                None,
                Some(RetailQuoteContext {
                    pre_trade_reference: None,
                    continuous: true,
                    dispersion_seed: 48,
                    bid_depth_shares: 500,
                }),
            )
        };
        let mut account = GroupAccount::new(0, 2);
        account.foreign_active[0] = 1;
        account.pending_sell_qty[0] = 100;
        let (orders, cancel) = decide(&account, -100, 0);
        assert!(orders.is_empty());
        assert_eq!(cancel, Some(0), "原卖单锁住全部筹码时仍能表达主动改价意愿");
        account.pending_sell_qty[0] = 0;
        account.buy_purse_held_cents = 120_000;
        let (orders, cancel) = decide(&account, 100, 0);
        assert!(orders.is_empty());
        assert_eq!(cancel, Some(0), "原买单占用现金时仍可撤单");
        account.foreign_active[0] = 0;
        account.foreign_active[1] = 1;
        let (orders, cancel) = decide(&account, 100, 100);
        assert!(orders.is_empty(), "不能拿另一股票挂买占用的款项提交新单");
        assert_eq!(cancel, None);
    }

    #[test]
    fn pending_direction_change_cancels_only_this_stock_and_waits_for_resource_return() {
        let mut account = GroupAccount::new(19_000, 2);
        account.foreign_active[1] = 2;
        account.buy_purse_held_cents = 105_000;
        let before = account.clone();
        let code = Some(crate::StockId(1));
        assert_eq!(
            review_retail_quote(&account, Continuous, code, -100, false),
            Cancel(1)
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, code, 100, false),
            Keep
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, code, 0, false),
            Keep
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, Some(crate::StockId(0)), -100, false),
            Submit
        );
        assert_eq!(account, before, "撤单意图不退回买单资金，也不修改在途计数");
        account.foreign_active[1] = 0;
        account.cash += account.buy_purse_held_cents;
        account.buy_purse_held_cents = 0;
        assert_eq!(
            review_retail_quote(&account, Continuous, code, -100, false),
            Submit
        );
    }

    #[test]
    fn resting_sell_reversal_and_noncontinuous_windows_do_not_duplicate_quotes() {
        let mut account = GroupAccount::new(500_000, 1);
        account.foreign_active[0] = 1;
        account.pending_sell_qty[0] = 100;
        let code = Some(crate::StockId(0));
        assert_eq!(
            review_retail_quote(&account, Continuous, code, 100, false),
            Cancel(0)
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, code, -100, false),
            Keep
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, code, -100, true),
            Cancel(0)
        );
        assert_eq!(
            review_retail_quote(&account, Continuous, None, 0, false),
            Keep
        );
        for phase in [CallAuction, PreOpen, ClosingAuction] {
            assert_eq!(review_retail_quote(&account, phase, code, 100, false), Keep);
        }
    }
}

/// D3a-2 观察基输入（每股）：desk 权威分钟收盘+日 K 条（尾部 250——
/// desk 侧已按行为窗口截断，组侧不二次截断）。
#[derive(Clone, Default)]
struct ObservationInputs {
    /// 测试覆盖槽只在 Start 捕获 Arc 句柄；生产构建不拥有任何观察数据。
    #[cfg(test)]
    minute_override: Option<Arc<Vec<(u64, i64)>>>,
}

impl ObservationInputs {
    fn minutes<'a>(&'a self, stock: Option<&'a super::protocol::StockPublic>) -> &'a [(u64, i64)] {
        #[cfg(test)]
        if let Some(minutes) = &self.minute_override {
            return minutes.as_slice();
        }
        stock.map_or(&[], |stock| stock.minute_closes.as_slice())
    }

    /// 链观察构建（与 session 读面同源纯函数——字段不得分叉）。
    fn build_observations(
        &self,
        stock: Option<&super::protocol::StockPublic>,
    ) -> (
        crate::observation::PricePathObservation,
        crate::observation::TechnicalObservation,
    ) {
        let minutes = self.minutes(stock);
        let minute_closes: Vec<crate::observation::MarketMinuteClose> = minutes
            .iter()
            .map(|&(minute, c)| crate::observation::MarketMinuteClose {
                absolute_trading_minute: minute,
                close: crate::money::Money::from_cents(c.max(1)),
            })
            .collect();
        // 行为路径口径：已完成日**不过滤**（含零成交日）——绝对索引
        // trading_day = total_completed − kept + offset（同
        // retained_behavior_daily_closes_history）。
        let daily_bars = stock.map_or(&[][..], |stock| stock.daily_bars.as_slice());
        let daily_active = stock.and_then(|stock| stock.daily_active);
        let daily_total_completed = stock.map_or(0, |stock| stock.daily_total_completed);
        let daily_total_traded = stock.map_or(0, |stock| stock.daily_total_traded);
        let kept = daily_bars.len();
        let start = daily_total_completed.saturating_sub(kept as u64);
        let completed_days: Vec<crate::observation::CompletedDayClose> = daily_bars
            .iter()
            .enumerate()
            .map(|(offset, bar)| crate::observation::CompletedDayClose {
                trading_day: u32::try_from(start + offset as u64).expect("行为日索引超 u32"),
                close: crate::money::Money::from_cents(bar.3.max(1)),
            })
            .collect();
        let current_day_open = daily_active
            .filter(|bar| bar.4 > 0)
            .map(|bar| crate::money::Money::from_cents(bar.0.max(1)));
        let price_path = crate::observation::build_price_path_observation(
            &minute_closes,
            &completed_days,
            current_day_open,
        )
        .unwrap_or_else(|e| panic!("组内价格路径观察构建失败：{e:?}"));
        // 技术面口径：traded（volume>0）**含活动 K**，窗 SMA_LONG_WINDOW
        // （60）滚动；valid_sample_count=历史累计 traded 总数（同
        // session traded_count()）。
        let mut bars: Vec<crate::strategy::TechnicalDailyBar> = Vec::new();
        let mut all: Vec<&(i64, i64, i64, i64, u64)> = daily_bars.iter().collect();
        if let Some(active) = &daily_active {
            all.push(active);
        }
        for bar in all.into_iter().filter(|bar| bar.4 > 0) {
            bars.push(crate::strategy::TechnicalDailyBar {
                high: crate::money::Money::from_cents(bar.1.max(1)),
                low: crate::money::Money::from_cents(bar.2.max(1)),
                close: crate::money::Money::from_cents(bar.3.max(1)),
            });
        }
        let technical_window = crate::strategy::SMA_LONG_WINDOW;
        if bars.len() > technical_window {
            bars.drain(..bars.len() - technical_window);
        }
        let technical = crate::observation::build_technical_observation_from_recent_trades(
            &bars,
            daily_total_traded as usize,
        );
        (price_path, technical)
    }
}

/// 计划子单在途票（Sol 整改 2/3：挂出量+方向+挂出限价+受理身份；
/// Sol 二审修复集 2：实时未成交余量+累计成交额——组观察/开仓/session
/// 投影三面统一消费**真实余量**，不再按原挂出量）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct ChildTicket {
    /// 挂出量（完整子单数量——PendingOp.qty，adopt 的数量输入）。
    qty: u64,
    /// 挂出方向（Sol 整改 3：在途资产读面——卖单量加回持仓、买单
    /// purse 加回现金）。
    side: Side,
    /// 挂出限价（i64 分——买单 purse 重算的输入）。
    price: i64,
    /// 受理身份（fill 首见时自 FillFact.order 确定性合成；None=挂出
    /// 未受理——desk 尚未成交/拒收）。
    order_id: Option<crate::OrderId>,
    /// 实时未成交余量（Sol 二审修复集 2：挂出=qty、fill 递减——在途
    /// 持仓/ purse 读面与 session 镜像同口径）。
    remaining: u64,
    /// desk 实际扣减累计（Sol 四审修复 1：买腿 Σ(price×qty+佣金+过户费)
    /// ——live purse=挂出全额 purse−此值，价优差额不漏计；与 desk 逐笔
    /// buyer_charge 扣减同口径）。
    charged_cents: i64,
    /// 公司请求发送前冻结的来源；普通 Investor 票为 None。
    repurchase: Option<RepurchaseChildSource>,
}

/// 只扩展原 ChildTicket 的冷来源，不复制其余量、成交扣款或订单身份。
#[derive(Clone, Debug, PartialEq, Eq)]
struct RepurchaseChildSource {
    request_key: super::RepurchaseRequestKey,
    purse_initial: i64,
    returned_cumulative: i64,
    phase: RepurchaseChildPhase,
    /// 最近消费 Fill 或 PriceImprovement 的真实 Batch 位置，不保存第二份成交账。
    last_progress_position: Option<(u64, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepurchaseChildPhase {
    Submitted,
    Accepted,
    Rejected,
    TerminalReturned,
}

/// 构造期已经校验的计划和既有子单票；安装本身没有失败分支。
pub(crate) struct PreparedPlanSeed {
    book: crate::plans::PlanBook,
    tickets: std::collections::BTreeMap<(crate::AccountId, crate::StockId), ChildTicket>,
}

/// 只恢复现有票；资源与费用仍由真实 desk/entity 事实独占维护。
pub(crate) fn prepare_plan_seeds(
    books: Vec<crate::plans::PlanBook>,
    roster: &[crate::AccountId],
    per_group: usize,
    desk_seeds: &[Vec<super::desk::DeskRestingSeed>],
) -> Result<Vec<PreparedPlanSeed>, RuntimeError> {
    let bad = |detail: String| RuntimeError::ProtocolInvariant { detail };
    let needs_tickets = books.iter().any(|book| {
        book.plan_ids().any(|id| {
            book.entry(id)
                .expect("计划迭代身份存在")
                .execution()
                .is_some()
        })
    });
    let mut index = std::collections::BTreeMap::new();
    if needs_tickets {
        for (stock, seeds) in desk_seeds.iter().enumerate() {
            for seed in seeds {
                let global = (seed.owner.0 as usize)
                    .checked_mul(per_group)
                    .and_then(|offset| offset.checked_add(seed.owner.1 as usize))
                    .ok_or_else(|| bad("子单种子 owner 坐标溢出".to_owned()))?;
                let account = roster
                    .get(global)
                    .copied()
                    .filter(|_| (seed.owner.1 as usize) < per_group)
                    .ok_or_else(|| bad(format!("子单种子 owner 不在名册：{:?}", seed.owner)))?;
                let stock = crate::StockId(stock as u32);
                let order = crate::OrderId(desk_order_id(stock.0 as super::StockIdx, seed.serial));
                if index.insert((account, stock, order), seed).is_some() {
                    return Err(bad(format!(
                        "子单种子身份重复：account={account:?}, stock={stock:?}, order={order:?}"
                    )));
                }
            }
        }
    }
    books
        .into_iter()
        .map(|book| {
            let mut tickets = std::collections::BTreeMap::new();
            for id in book.plan_ids() {
                let plan = match book.entry(id).expect("计划迭代身份存在") {
                    crate::plans::PlanEntry::Investor(plan) => plan,
                    crate::plans::PlanEntry::IssuerRepurchase(plan) => {
                        if plan.execution().is_some() {
                            return Err(bad(format!("公司计划尚未接入真实子单来源：{id:?}")));
                        }
                        continue;
                    }
                };
                let Some(order) = plan.active_child_order_id() else {
                    continue;
                };
                if plan.is_terminal() {
                    return Err(bad(format!("terminal 计划仍引用子单：{id:?}")));
                }
                let seed = index
                    .get(&(plan.account(), *plan.code(), order))
                    .ok_or_else(|| {
                        bad(format!(
                            "计划子单缺真实 desk 种子：plan={id:?}, order={order:?}"
                        ))
                    })?;
                let leg = plan
                    .execution()
                    .ok_or_else(|| bad(format!("计划子单缺 execution：{id:?}")))?;
                let qty = seed
                    .qty
                    .checked_add(seed.filled_qty)
                    .ok_or_else(|| bad(format!("子单原数量溢出：{id:?}")))?;
                if seed.side != plan.direction()
                    || seed.qty == 0
                    || leg.child_qty() != qty
                    || plan.active_child_remaining_qty() != Some(seed.qty)
                {
                    return Err(bad(format!(
                        "计划子单事实与 desk 种子不一致：plan={id:?}, order={order:?}"
                    )));
                }
                let charged_cents = if seed.side == Side::Buy {
                    seed.filled_value
                        .checked_add(seed.charged_commission)
                        .and_then(|value| value.checked_add(seed.charged_transfer_fee))
                        .ok_or_else(|| bad(format!("子单累计真实扣减溢出：{id:?}")))?
                } else {
                    0
                };
                tickets.insert(
                    (plan.account(), *plan.code()),
                    ChildTicket {
                        qty,
                        side: seed.side,
                        price: seed.price,
                        order_id: Some(order),
                        remaining: seed.qty,
                        charged_cents,
                        repurchase: None,
                    },
                );
            }
            Ok(PreparedPlanSeed { book, tickets })
        })
        .collect()
}

/// 本组名册段（P0 缺陷修复的**切片语义钉桩**）：全局名册投影按 `roster_offset`
/// 切出**本组局部切片**。生产路径不经本函数——各调用点直接以
/// `self.roster_offset + local` 取全局位（如 `account_by_owner`、
/// `apply_fill_plan_progress`），故此处只服务测试面（`owns_plan_account` 与
/// `roster_offset_tests` 的切片断言），整体以 `#[cfg(test)]` 门禁。
///
/// 上界按全局名册长**截断**（非 panic），偏移**越界则为空段**（同样非
/// panic）——两者都是**合法**世界配置，不是损坏状态：
/// · 尾组带补齐空槽：`per_group = npcs.div_ceil(n_groups)`（world.rs
///   尾组 resize 到 per_group）⇒ `roster_offset + group_len` 可超出名册长；
/// · **组数多于名册数**（如 npcs=5 / n_groups=4 ⇒ per_group=2，尾组
///   offset=6 > 5）⇒ 该组全是空槽，本就无任何账户参与决策。
///
/// 两种情形下超出位取不到账户，与修复前 `.get()` 返回 `None` 的语义一致
/// （空槽从不参与决策）。对空段断言"越界即显式失败"会把合法配置打成
/// 组线程崩溃（独立复核发现：原 `assert!(offset <= len)` 在 npcs=5/G=4
/// 上 panic，而该配置 world.rs 明确以 None 补齐支持）。
#[cfg(test)]
fn roster_slice(
    account_ids: &[crate::AccountId],
    roster_offset: usize,
    group_len: usize,
) -> &[crate::AccountId] {
    if roster_offset >= account_ids.len() {
        return &[];
    }
    &account_ids[roster_offset..(roster_offset + group_len).min(account_ids.len())]
}

/// 本组 belief 位的**链参数**读取（P0 缺陷修复：`chain_params` 与
/// `account_ids` 同为全局名册序，组内 local 须加 `roster_offset`）。
/// 与 `roster_slice` 同为坐标收口点——两处 `chain_params` 读取（run_chain_
/// decision / chain_quote_children）经此取本组参数；裸 local 会静默取到
/// 组 0 的参数（不 panic，仅喂错决策链——比账户簿缺键更隐蔽）。
fn roster_chain_params(
    chain_params: &[Option<(
        crate::strategy::BeliefChainParams,
        Option<crate::strategy::InstitutionStyle>,
    )>],
    roster_offset: usize,
    local: usize,
) -> Option<(
    crate::strategy::BeliefChainParams,
    Option<crate::strategy::InstitutionStyle>,
)> {
    chain_params
        .get(roster_offset + local)
        .and_then(|slot| *slot)
}

/// Sol 整改 3：含在途的权益（现金含在途买 purse；持仓含在途卖余量
/// ×最新价——对齐旧管线权益观察口径）。
fn equity_cents_with_pending(
    group_account: &GroupAccount,
    market: &crate::strategy::MarketView,
) -> crate::money::Money {
    // 账户级 `pending_sell_qty` 覆盖全部卖单（含外部/无票单），是持仓读面
    // 的权威镜像；`ChildTicket` 只服务计划链，不参与估值。
    for_each_held_position(group_account, market, |_, _, _| {})
}

/// 账户级总持仓 = 在手 + 在途卖单实时余量（覆盖计划票与外部/无票单）。
pub(super) fn account_held_qty(acct: &GroupAccount, stock: usize) -> u64 {
    acct.shares
        .get(stock)
        .copied()
        .unwrap_or(0)
        .checked_add(acct.pending_sell_qty.get(stock).copied().unwrap_or(0))
        .unwrap_or_else(|| panic!("持股与在途卖余量合计溢出：stock={stock}"))
}

/// 组账户 → 只读持仓投影（root read context / observe_personal 的面）。
///
/// qty 用账户级总持仓（含外部/无票在途卖单）；曾持有但真清仓的股保留
/// 零量条目（held 集语义），与修复前条目集合一致。
fn projected_positions(
    acct: &GroupAccount,
) -> std::collections::BTreeMap<crate::StockId, crate::account::Position> {
    let mut positions = std::collections::BTreeMap::new();
    for (stock, &qty_raw) in acct.shares.iter().enumerate() {
        let qty = account_held_qty(acct, stock);
        if qty == 0 && qty_raw == 0 && !acct.ever_held[stock] {
            continue;
        }
        positions.insert(
            crate::StockId(stock as u32),
            crate::account::Position::from_restored_parts(
                qty,
                acct.frozen_today[stock],
                acct.invested_cents[stock],
                acct.recovered_cents[stock],
            ),
        );
    }
    positions
}

/// 单次持股扫描：累计含在途权益，并对每股 qty>0 持仓回调 `visit`。
///
/// 权益读面与风险持仓面共用这一遍扫描：每股一次读取账户级在途镜像，两边永远
/// 同一持仓口径；只读权益的调用点传空回调，不额外分配。
fn for_each_held_position(
    group_account: &GroupAccount,
    market: &crate::strategy::MarketView,
    mut visit: impl FnMut(crate::StockId, u64, crate::money::Money),
) -> crate::money::Money {
    let mut equity = crate::money::Money::from_cents(cash_with_pending_at(group_account));
    for (stock, &qty_raw) in group_account.shares.iter().enumerate() {
        // 组 shares 已扣在途卖单，`pending_sell_qty` 是全部卖单的实时未成交
        // 余量镜像（计划链票 + 外部/无票单）；两者相加=账户总持仓。
        let _ = qty_raw;
        let qty = account_held_qty(group_account, stock);
        if qty == 0 {
            continue;
        }
        let price = market
            .stocks
            .get(&crate::StockId(stock as u32))
            .map(|view| view.last_price)
            .unwrap_or_else(|| panic!("组内权益计算缺股 {stock:?} 市场视图"));
        equity = equity
            .add(price.mul_shares(qty).unwrap_or_else(|error| {
                panic!("组内权益持仓估值失败 {stock:?}: {error:?}");
            }))
            .unwrap_or_else(|error| panic!("组内权益累加失败：{error:?}"));
        if qty > 0 {
            visit(crate::StockId(stock as u32), qty, price);
        }
    }
    equity
}

/// Sol 整改 3：含在途的持仓读面（旧管线口径=在手+在途卖单余量——组
/// shares 已扣在途；本 (账户,股) 唯一在途票为卖时加回其量）。
/// Sol 二审修复集 2：加回**实时未成交余量**（此前按原挂出量——挂 200
/// 成 100 后组加回 200、session 镜像只见 100，两口径分叉）。
#[cfg(test)]
fn held_qty_with_pending_at(
    shares: &[u64],
    child_in_flight: &std::collections::BTreeMap<(crate::AccountId, crate::StockId), ChildTicket>,
    account_ids: &[crate::AccountId],
    local: LocalIdx,
    stock: usize,
) -> u64 {
    let mut qty = shares.get(stock).copied().unwrap_or(0);
    if let Some(&account_id) = account_ids.get(local as usize) {
        if let Some(ticket) = child_in_flight.get(&(account_id, crate::StockId(stock as u32))) {
            if matches!(ticket.side, Side::Sell) {
                qty = qty.checked_add(ticket.remaining).unwrap_or_else(|| {
                    panic!("在途卖余量与在手持仓合计溢出：shares={qty} pending={ticket:?}")
                });
            }
        }
    }
    qty
}

// 现金和占用由同批实体同步更新；按原票重算会重复计入已退回的价优差额。
fn cash_with_pending_at(group_account: &GroupAccount) -> i64 {
    group_account
        .cash
        .checked_add(group_account.buy_purse_held_cents)
        .expect("组现金与在途占用合计溢出")
}

/// FillFact.order 的确定性身份合成（Sol 整改 2：不另造计数器——
/// OrderRef=(股, desk 本地序号) → OrderId 高位编码股索引）。
fn order_id_of(order: &OrderRef) -> crate::OrderId {
    crate::OrderId(desk_order_id(order.0, order.1))
}

/// desk 域 OrderId 合成（Sol 六审 v6 判 B 必修·方案 A：压缩 stock 位宽）
/// `(stock<<32)|(serial 低 32 位)`——域容量 stock<2^21 × serial<2^32，
/// 最大 id=2^53−2 恰内含 js_safe wire 域（此前的 `(stock<<48)|serial`
/// 第 33 股起超域）。serial 低 32 位取的是**恒等值**（desk 取号路径
/// 的 next_serial 均 checked<2^32——超界显式失败，不存在先增长后
/// 截断的路径）；drive/decision_chain 的合成与掩码同式复用本函数。
pub(crate) fn desk_order_id(stock: super::StockIdx, serial: u64) -> u64 {
    (u64::from(stock) << 32) | (serial & 0xFFFF_FFFF)
}

/// desk 域 OrderId 的 serial 分量提取（与 desk_order_id 同式反解）。
pub(crate) fn desk_order_serial(id: u64) -> u64 {
    id & 0xFFFF_FFFF
}

/// 组端可逆日志条目：记录“已施加的增量”，回滚时逆序施加 `-delta`。
/// 覆盖：决策期扣除（purse/股票）、实体落账、`foreign_active` 增减。
#[derive(Clone, Debug)]
enum GroupUndo {
    /// 现金变动（扣除为负、落账为正）。
    Cash { local: LocalIdx, delta: i64 },
    /// 持仓变动（卖出扣除为负、回流为正）。
    Shares {
        local: LocalIdx,
        stock: StockIdx,
        delta: i128,
    },
    /// 在途登记变动（下单 +1、Closed 落账 −1）。
    ForeignActive {
        local: LocalIdx,
        stock: StockIdx,
        delta: i16,
    },
    /// T+1 冻结变动（BoughtShares 落账 +qty）。
    Frozen {
        local: LocalIdx,
        stock: StockIdx,
        delta: i128,
    },
    /// attention 重排（decide 后 next_due 前移；`prev`=重排前值）。
    /// Sol 二审修复集 5：不记则失败 tick Abort 后 NPC 已被排到未来，
    /// 重跑同 tick 时少一次决策。
    NextDue { local: LocalIdx, prev: u64 },
    /// 成本基变动（D3a-2c 件1：FillFact 落账的 invested/recovered 增量，
    /// 含清仓清零的负增量；回滚时逆序减回）。
    CostBasis {
        local: LocalIdx,
        stock: StockIdx,
        d_invested: i64,
        d_recovered: i64,
    },
    /// 个人态写回前快照（D3a-3：observe 演进的组态写回——Abort 恢复；
    /// 与 session 版"个人候选私有、失败不 install"语义对齐）。
    Personal {
        local: LocalIdx,
        prev: Box<super::world::BeliefParticipantSnapshot>,
    },
    /// 计划簿创建前快照（D3a-3：组内开仓 create 的可逆化——Abort 恢复；
    /// tick 内首个创建时保存一次）。
    PlanBook { prev: Box<crate::plans::PlanBook> },
    /// 曾持有位回滚（D3a-3 收口：清仓置位/再持有复位的逆操作）。
    EverHeld {
        local: LocalIdx,
        stock: StockIdx,
        prev: bool,
    },
    /// 计划子单在途票回滚（Sol 整改 2：prev=变更前值——Abort 逆序恢复；
    /// 覆盖挂出置入/身份合成/全成与终结清除）。
    ChildInFlight {
        account: crate::AccountId,
        code: crate::StockId,
        prev: Option<ChildTicket>,
    },
    /// 未确认来源只追加；Abort 恢复旧长度与本计划 cursor，不复制增长尾。
    RepurchaseTail {
        plan_id: crate::plans::PlanId,
        previous: Option<(usize, u64)>,
    },
    /// 在途卖余量镜像回滚（Sol 整改 3：挂出加/成交终结减的逆增量）。
    PendingSell {
        local: LocalIdx,
        stock: StockIdx,
        delta: i128,
    },
    /// 在途买占用累计回滚（Sol 五审：挂出加/买腿实付减/退款减的逆增量）。
    BuyPurseHeld { local: LocalIdx, delta: i64 },
}

/// eager 分域延迟载荷（单批）：即时相（F1/F2/F3 delta 族）到达即应用后，
/// F4/F5/F6 序敏感族按**原批内序**可重放的延迟动作清单。重放时点=下一
/// Continue/Seal 消息点（与原 apply_staging 消费点一致——续行决策可见
/// 推进后的计划簿/票）。
struct DeferredBatch {
    /// 批次股索引（延迟动作的目标股）。
    stock: StockIdx,
    /// 成交事实原序（计划推进 F5/F6 重放+经历转移输入）。
    fills: Vec<FillFact>,
    /// fill 循环后、批尾前的延迟动作（原批内序：receipts 拒收释放与
    /// entities 内的 Closed 释放/RefundedShares 复位按原序交错）。
    actions: Vec<DeferredAction>,
    /// 期末清仓判定触点（曾持有翻转 F4+经历转移 F5+记忆裁剪 F5——
    /// 批尾三连按原序重放）。
    touched: Vec<(LocalIdx, StockIdx)>,
}

/// 延迟域单步动作（原批内序交错保持——同键票据/曾持有位的序敏感面）。
enum DeferredAction {
    /// 票释放（F6）：拒收回执与 Closed 实体的统一终结信号。
    TicketRelease {
        /// 挂单所有者组内下标。
        local: LocalIdx,
        /// 终结单的 desk 序号（身份关联）。
        order_serial: u64,
    },
    /// RefundedShares 的曾持有复位（F4：qty>0 的再持有动作）。
    EverReset {
        /// 入账账户组内下标。
        local: LocalIdx,
    },
}

/// 决策脚本注入的下单规格（组端换算为 `DeskIn`， purse=对价，费用上限随批 3 补）。
#[derive(Clone, Copy, Debug)]
pub struct PlaceSpec {
    /// 组内名册下标。
    pub local: LocalIdx,
    /// 目标股。
    pub stock: StockIdx,
    /// 方向。
    pub side: Side,
    /// 限价（i64 分；骨架只支持 Fixed）。
    pub price: i64,
    /// 数量。
    pub qty: u64,
}

/// 决策脚本注入的对齐撤单规格。
#[derive(Clone, Copy, Debug)]
pub struct CancelSpec {
    /// 组内名册下标。
    pub local: LocalIdx,
    /// 目标股。
    pub stock: StockIdx,
}

/// 一轮决策计划（骨架档：脚本产出；批 4 换 decide_data + 计划续行）。
#[derive(Clone, Debug, Default)]
pub struct TickPlan {
    /// 本轮下单（同 NPC 的 cancel 恒先于 place——FIFO 对齐语义由脚本顺序保证）。
    pub places: Vec<PlaceSpec>,
    /// 本轮对齐撤单。
    pub cancels: Vec<CancelSpec>,
    /// 本组是否还有续行需求（驱动协调者 Continue）。
    pub continuation: bool,
    /// 注入 panic（panic 运输测试）：处理期以 `panic_any` 抛出。
    pub panic_payload: Option<String>,
    /// 注入停顿（看门狗测试）。
    pub stall: Option<Duration>,
}

/// 组决策脚本：`(tick, round) -> TickPlan`。
pub type GroupScript = Box<dyn Fn(u64, u32) -> TickPlan + Send>;

/// 组线程观察日志（协议时序断言用：实体批次先于下一 Start）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observed {
    /// 收到实体批次（携带产出 tick）。
    Batch(u64),
    /// 收到 Start（携带 tick）。
    Start(u64),
    /// 收到 Continue（携带 tick/round）。
    Continue(u64, u32),
    /// 收到 Abort（携带 tick）。
    Abort(u64),
    /// 收到 DayEnd（携带交易日）。
    DayEnd(u32),
    /// 收到受理事实下行（Sol 二审修复集 3：股，所有者，desk 序号——
    /// 续行轮受理完整传递的时序锚）。
    ChildAccepted(StockIdx, (GroupIdx, LocalIdx), u64),
    /// 收到 Shutdown。
    Shutdown,
}

/// 组线程期末上交状态。
#[derive(Clone, Debug)]
pub struct GroupFinalState {
    /// fatal 后由真实 Final 读取完整 PlanBook，不能用旧公开镜像代替。
    #[cfg(test)]
    pub plan_book_for_test: crate::plans::PlanBook,
    /// 组索引。
    pub group: GroupIdx,
    /// 期末账户（含 Drain 回流落账）。
    pub accounts: Vec<GroupAccount>,
    /// 累计跳过单量。
    pub skipped_orders: u64,
    /// 累计到期决策次数。
    pub decide_calls_total: u64,
    /// 累计 Cancel 意图跳过数。
    pub cancel_intents_total: u64,
    /// 当前态哈希（Abort 回滚后应等于 `committed_hash`）。
    pub state_hash: u64,
    /// 提交态哈希（最后一次 Start 转正后）。
    pub committed_hash: u64,
    /// Seal 地板分解诊断（瞬态面，不入存档/hash）：组端 Seal 处理
    /// （drain+延迟相+分片构建+Ack）累计墙——A 口径长尾归因用。
    pub seal_handle_ns: u128,
    /// 分解细化（同上瞬态面）：Seal drain 循环消费的批次数（H1 积压
    /// 假设——vs 等待窗主循环消化的批次数 seal_wait_batches）。
    pub seal_drain_batches: u64,
    /// 等待窗主循环（Batch 消息点）消化的批次数。
    pub seal_wait_batches: u64,
    /// 延迟相（apply_deferred——H2 假设）累计墙。
    pub seal_deferred_ns: u128,
    /// 分片构建（dirty 集消费+GroupAccount 拷贝——H3 假设）累计墙。
    pub seal_shard_ns: u128,
    /// 消息观察日志。
    pub observed: Vec<Observed>,
}

/// 新建组测试使用的完整初始事实。
#[cfg(test)]
pub(super) struct GroupSetup {
    pub(super) group: GroupIdx,
    pub(super) accounts: Vec<GroupAccount>,
    pub(super) chunk: usize,
    pub(super) lot: u32,
    pub(super) config: Arc<GameConfig>,
    pub(super) ticks_per_day: u64,
    pub(super) decision: Option<(Vec<NpcProfile>, u32)>,
    pub(super) plans: Vec<Box<dyn PlanChain>>,
    pub(super) script: GroupScript,
}

/// 组线程私有状态。
pub struct GroupState {
    calendar_owner: Option<super::type_aliases::CalendarOwner>,
    admin_pending: Option<admin_transaction::PendingAdmin>,
    admin_last_id: u64,
    repurchase_projections: std::collections::BTreeMap<
        crate::plans::PlanId,
        super::protocol::RepurchaseExecutionProjection,
    >,
    /// 公司日净确认前保留完整 prefix；原票 Closed 不得丢失来源。
    repurchase_pending_tails: std::collections::BTreeMap<
        crate::plans::PlanId,
        repurchase_consumer::RepurchasePendingTail,
    >,
    #[cfg(test)]
    admin_fault: Option<(super::protocol::AdminPhase, super::protocol::AdminFault)>,
    /// 组索引。
    pub group: GroupIdx,
    /// 组内账户（下标=LocalIdx；Seal 攻顶刀 A-1：Arc+COW——写点经
    /// `Arc::make_mut`（独占时零拷贝原地改；分片共享后首写 COW 一次），
    /// SealAck 分片构建=Arc 指针共享（原全量 GroupAccount 深拷贝×
    /// 活跃集 234μs 的搬运税消除——2000 账户×~450B→2000×8B）。
    pub accounts: Vec<std::sync::Arc<GroupAccount>>,
    /// 可逆日志（本 tick 内累积；Start 转正时清空）。
    undo: Vec<GroupUndo>,
    /// eager 分域延迟载荷（F4/F5/F6 序敏感族——即时相暂存，延迟相
    /// （Continue/Seal 消息点）按原批内序重放；Abort 随 rollback 清空。
    staging_deferred: Vec<DeferredBatch>,
    /// 账户分片脏集（SealAck accounts_sparse 的即时维护——push_undo
    /// 账户域族顺带插入，Seal 临界路径免 O(undo_len) 重扫；Start/回滚/
    /// 日结转正随日志退役清空）。
    account_dirty_set: std::collections::BTreeSet<LocalIdx>,
    /// SealAck 发送点的 undo 日志长度基线（Q2 eager 分域守卫）：日结
    /// Drain 批次的即时记录在 DayEnd 消息**前**到达应用（FIFO）——日结
    /// 隐式转正只退役上一 tick 记录（前段 drain），必须保留 Seal 后
    /// 追加的即时记录（Abort 仍可冲回）。消费/回滚后置 None。
    seal_acked_len: Option<usize>,
    /// Seal 地板分解诊断（瞬态面）：组端 Seal 处理累计墙。
    pub(crate) seal_handle_ns: u128,
    /// Seal 攻顶批 1 旋钮桩（cfg(test)）：分片内容篡改（cash+1 分——
    /// 判别"分片真源于组账户终态"）与漏末条目（判别 dirty 集完整性）。
    /// 批 1 桩：分片构建未消费旋钮（无效果→旋钮测试红=注入面红先行）；
    /// 批 2 迁移后在分片构建点消费。
    #[cfg(test)]
    seal_knob_tamper_shard: bool,
    #[cfg(test)]
    seal_knob_skip_last_shard: bool,
    /// 分解细化（瞬态面）：drain 批计数/等待窗批计数/延迟相墙/分片墙。
    pub(crate) seal_drain_batches: u64,
    pub(crate) seal_wait_batches: u64,
    pub(crate) seal_deferred_ns: u128,
    pub(crate) seal_shard_ns: u128,
    /// SealAck 后到达并即时应用的实体批次数（Start 防御专用）：Seal
    /// 后到达的 Batch=锁步破坏（协调者收齐 DeskReport 才发 Seal——
    /// 合法例外只有日结 Drain 序列，由 DayEnd 消化清零）。与 undo 基线
    /// 分离：AcceptedBatch（受理身份）的 F5/F6 记录跨 SealAck 迟到是
    /// 合法协议形态，不计数不拦截。
    batches_after_seal: usize,
    /// 当前正在执行的 tick（Abort 后回退到 committed_tick）。
    cur_tick: u64,
    /// 当前轮次。
    cur_round: u32,
    /// 已转正 tick。
    committed_tick: u64,
    /// 提交态指纹（O(1) 诊断：fnv(tick 递进)；批 8b 哈希惰性化——热路径
    /// 报告不再做全量账户哈希，回滚完整性判据改字段断言，全量 `state_hash`
    /// 留 Final/日结冷路径）。
    committed_hash: u64,
    /// 累计跳过单量。
    pub skipped_orders: u64,
    /// 累计到期 NPC 决策次数（attention due）。
    pub decide_calls_total: u64,
    /// 累计被登记跳过的 Cancel 意图数。
    pub cancel_intents_total: u64,
    /// 分段 flush 粒度（op 数）。
    chunk: usize,
    /// 一手股数（买入整手/卖出零股一次性校验）。
    lot: u32,
    /// 费用/整手配置（purse 最坏情况口径）。
    config: Arc<GameConfig>,
    /// 决策装配（Some=内联 decide_data 路径；None=测试脚本路径）。
    decision: Option<(Vec<NpcProfile>, u32)>,
    /// 每交易日 tick 数（T+1 日界解冻判定）。
    ticks_per_day: u64,
    /// 开盘集合竞价 tick 数（组端相位门禁——Sol 复审修复 3；与
    /// DeskSetup::phase_at 的 entry 同式消费）。
    auction_ticks: u64,
    /// 收盘集合竞价 tick 数（同上）。
    closing_auction_ticks: u64,
    /// 最近一次广播快照（决策观察基；Continue 轮复用）。
    snapshot: Option<std::sync::Arc<TickSnapshot>>,
    /// 活跃计划链（Continue 轮驱动；跨股步骤产物走实体扣除路径）。
    plans: Vec<Box<dyn PlanChain>>,
    /// 本 tick 已见成交事实（计划续行的结果输入；Start 落账后清空）。
    plan_fills: Vec<FillFact>,
    /// 本拍真实成交按订单汇总；Seal 或日结时一次投影经历。
    retail_orders: std::collections::BTreeMap<(LocalIdx, StockIdx, u8, OrderRef), (u64, i64)>,
    retail_before: std::collections::BTreeMap<(LocalIdx, StockIdx), (u64, Option<Money>)>,
    /// 消息观察日志。
    pub observed: Vec<Observed>,
    /// 外部注入计划缓冲（玩家意图路由；run_round 消费一次即清）。
    external_pending: Vec<super::decision::PendingOp>,
    /// 组端业务拒绝回执（本轮累积；run_round 起点清零、报告排空——
    /// Sol 复审修复 2：资金/可卖/零股 skip 与竞价×市价门禁的玩家
    /// 逐请求可见结果）。
    round_rejections: Vec<super::DeskReceipt>,
    /// D5 终程：外部定向撤单缓冲（玩家 Cancel 意图路由——run_round 直转
    /// DeskIn::Cancel；desk 权威判定撤单窗/存在性）。
    external_cancels: Vec<(LocalIdx, StockIdx, u64)>,
    /// D3a-2b 信念个人态（逐组内下标；None=非机构位）——构造期投影，
    /// Belief-1b 起承接披露驱动的组内自演进。
    belief_states: Vec<Option<super::world::BeliefParticipantSnapshot>>,
    /// P2-1a 个人态 dirty 追踪：本 tick 生产演进面（retail/chain 写回、
    /// 信息投递、测试注入）触碰过的 local——EchoBelief 应答随附掩码，
    /// 驱动器只对 dirty 条目重装 session 镜像（省全名册深拷贝安装，
    /// B 口径 ≈58% CPU 的大头，见 .tmp/perf-p2-p0-breakdown.md）。
    /// 等价不变式：非 dirty ⇒ 组端值==session 镜像值（构造期同源投影
    /// +两侧只经 dirty 通道同步）；Start 随 undo 一并清（新 tick 起）。
    belief_dirty: Vec<bool>,
    /// P2-2a：跨 Start 存活的注入待上行位（InstallPersonal 在 Start 间
    /// 窗口注入——belief_dirty 会被下一 Start 清，注入态须独立承载到
    /// 下一次 EchoBelief 上行消费；对齐 pending_force_due 的"效果归
    /// 下一拍日志域"模式）。
    belief_pending_dirty: Vec<LocalIdx>,
    /// 公开库（Belief-1b·下：Arc 共享——投递消息稀疏刷新）。
    library: std::sync::Arc<crate::information::PublicLibrary>,
    /// 已提交的共同公司事实；SOURCE-A 在首个 Start 前安装初值。
    current_company_facts: Option<Arc<crate::company::CompanyReadFacts>>,
    /// 只由成功信息 commit 推进；None 库刷新不声称观察。
    information_observed_through: Option<crate::calendar::CivilInstant>,
    /// 最后成功 Some 观察输入；None 材料刷新不占用观察资格，不保存历史。
    information_signature: Option<admin_transaction::InformationObservationSignature>,
    /// 完整移交初值只安装一次；双 None 也不能再次覆盖 prepared 世界。
    information_handover_installed: bool,
    inherited_calendar: Option<super::world::InheritedCalendarCommit>,
    /// D3a-2 观察基：快照来源的每股（分钟收盘，日 K 条）——链观察的
    /// 纯输入（与 session 读面同源：desk 权威 minute_closes/daily_bars；
    /// 观察对象每 tick 由纯构建器现算，不累积不缓存——口径不可能漂移）。
    observation_inputs: Vec<ObservationInputs>,
    /// D3a-2c 件2：决策链根组装投影（None=无会话来源——observe 直调
    /// 不可用，读面上行空）。
    root_projection: Option<std::sync::Arc<crate::runtime::world::RootProjection>>,
    /// D3a-3 复核收口+Sol 整改 2：计划子单在途票（挂出量+受理身份）——
    /// 身份=FillFact.order 的确定性合成（不另造计数器）；部分成交推进、
    /// 全成/终结（Closed/到期/日终清簿/拒收）清除。
    child_in_flight: std::collections::BTreeMap<(crate::AccountId, crate::StockId), ChildTicket>,
    /// 非计划链委托（如机构日内做 T 挂单）的在途订单号集合：
    /// 防止前几拍挂在盘口的做 T 委托在新一轮计划子单尚未 adopt order_id 的 1 拍窗口内
    /// 先行成交并被 `apply_fill_to_plan` 误认为计划子单，导致计划余量下穿 panic。
    non_plan_orders: std::collections::HashSet<u64>,
    /// 构造期冻结的实际专户身份，不从 INFO 公开事实猜账户角色。
    pub(crate) admin_treasury_bindings: Vec<super::protocol::AdminTreasuryBinding>,
    /// Sol 整改 1：簿快照已保存标志（本 tick 内首个簿变更前保存一次；
    /// 转正/回滚清 undo 时重置）。
    plan_undo_saved: bool,
    /// Sol 二审修复集 4：Start 间窗口收到的 ForceDue 待办——延迟到下一
    /// Start 应用（指令效果归下一 tick 的日志域：tick Abort 冲回强制前
    /// 值、指令失效需重发——代码承诺语义；此前收到即入账，undo 被
    /// Start 的 undo.clear() 清除）。仅 cfg(test) 注入通道写入。
    pending_force_due: Vec<(LocalIdx, u64, bool)>,
    /// D5 #4 retail 链：本拍零售决策 trace（RetailDecisionTrace 的组内
    /// 缓冲——驱动器段投影 session.last_retail_decisions；Start 清空
    /// 对齐旧管线「本 tick 最新」瞬态语义）。
    retail_traces: Vec<crate::session::RetailDecisionTrace>,
    #[cfg(feature = "simulation-diagnostics")]
    round_decision_traces: Vec<super::diagnostics::GroupDecisionTrace>,
    #[cfg(feature = "simulation-diagnostics")]
    quote_trace_constraints: Vec<String>,
    #[cfg(feature = "simulation-diagnostics")]
    quote_causal_budget: Option<crate::diagnostics::causal::CausalFactKind>,
    /// 翻转批组参数化：本组在全局名 roster 的偏移（RootProjection 的
    /// per-local 向量按全局序——组内 local 访问需加偏移；单组=0）。
    pub(crate) roster_offset: usize,
    /// P2-3e：本 tick 注意力演进位（evaluate 消费 RNG/重排 next_due 或
    /// ForceDue 改排的位——稀疏上行源）。Start 清（上一 tick 的演进已在
    /// Drain 期上行消费；未消费即失效）。
    attention_evolved: Vec<LocalIdx>,
    /// D3b 件 4 fixture 通道：注入复审候选（账户键——run_chain_decision
    /// 消费一次即清；chain_restructure 测试的 drive_once 等价面）。
    #[cfg(test)]
    injected_assessments: Vec<(
        crate::AccountId,
        std::collections::BTreeMap<crate::StockId, crate::plans::CandidateAssessment>,
    )>,
    /// D3b 件 4 fixture 通道：观察基分钟覆盖（股 idx 键——Start 整值
    /// 刷新后套用；set_urgency_minutes 的组内等价面，持续到显式改写）。
    #[cfg(test)]
    observation_overrides: std::collections::BTreeMap<u16, Arc<Vec<(u64, i64)>>>,
    /// step_frame 接轨前置约束① fixture 通道（cfg(test)）：下一次轮
    /// 上报强制 `continuation=true`（一次消费即清——驱动 Continue 轮
    /// 的确定性触发）。
    #[cfg(test)]
    force_continuation: bool,
    /// 仅测试：在真实资源扣出后、最终 flush 前搬移一次缓冲并交付见证。
    #[cfg(test)]
    misroute_ops_once_for_test: Option<(
        StockIdx,
        StockIdx,
        std::sync::mpsc::Sender<super::protocol::MisroutedOpsForTest>,
        std::sync::mpsc::Receiver<()>,
    )>,
    /// 仅测试：另一组在其原 final flush 成功后发一次信号，不改变正常路由。
    #[cfg(test)]
    final_flush_sent_once_for_test: Option<std::sync::mpsc::Sender<()>>,
    /// 仅测试：本组断连 sender 对应的下一次真实最终 flush 见证。
    #[cfg(test)]
    disconnected_flush_for_test: Option<(
        StockIdx,
        std::sync::mpsc::Sender<super::protocol::GroupFlushWitnessForTest>,
        std::sync::mpsc::Receiver<()>,
    )>,
    /// 本组账户的计划权威；构造时按 AccountId 移交全部计划与游标。
    /// native 运行期间 session 只保留完整镜像，不作为特例 writer。
    plan_book: crate::plans::PlanBook,
    /// ⑤a 收袋刀：attention due 筛选堆（延迟删除模式）。不变式：∀local，
    /// (profiles[local].next_due, local) 在堆中——除非该项已被某轮
    /// 筛选 pop 消费（消费即处理，evaluate 必重排并 push 新值）。写点：
    /// 构造（全量 seed）/evaluate 重排/ForceDue 改排/NextDue undo 恢复/
    /// DeferDueForTest。堆大小稳态≈名册规模（每 local 一个未来项+少量
    /// 待 pop 陈旧项——每轮 pop 清全部 ≤tick 项，无 P1-C 式无界增长）。
    due_heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, LocalIdx)>>,
    /// ⑤b 收袋刀：计划簿 dirty 标记——真变置位（写点统一经
    /// [`Self::save_plan_book_undo`] 前奏或 `GroupUndo::PlanBook` 恢复；
    /// 宁多勿漏：多置=多一次全量上行无害，漏置=镜像漏更新红证抓）。
    /// EchoPlans 诊断通道消费（未变回空簿）；EveryTick 完整读面不依赖它。
    /// 初始 true：首拍全量基线（与 session 镜像构造同源对齐）。
    plan_book_dirty: bool,
    /// 决策脚本。
    script: GroupScript,
}

impl GroupState {
    fn stock_is_open(&self, stock: StockIdx) -> Result<bool, RuntimeError> {
        let snapshot = self
            .snapshot
            .as_ref()
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: "交易操作缺少 Start snapshot".to_owned(),
            })?;
        let clock = snapshot
            .calendar
            .before_projection()
            .stock(crate::StockId(u32::from(stock)))
            .map_err(|error| RuntimeError::ProtocolInvariant {
                detail: error.to_string(),
            })?;
        Ok(clock.date_session_ordinal().is_some())
    }

    fn stock_trading_day(&self, code: crate::StockId) -> Result<Option<u64>, RuntimeError> {
        let snapshot = self
            .snapshot
            .as_ref()
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: "本股时钟缺少同拍 snapshot".to_owned(),
            })?;
        snapshot
            .calendar
            .before_projection()
            .stock(code)
            .map(|clock| clock.date_session_ordinal())
            .map_err(|error| RuntimeError::ProtocolInvariant {
                detail: error.to_string(),
            })
    }

    /// World 私有发送见证提供 civil frontier；组仍独立核绑定与已收束的本地 tick/layout。
    fn validate_information_clock(
        &self,
        proof: &super::world::AuthenticatedInformationClock,
    ) -> Result<(), RuntimeError> {
        let clock = proof.clock();
        let through = proof.through();
        let anchors = proof.anchors();
        let frontier = proof.source();
        let (owner, bindings) =
            self.calendar_owner
                .as_ref()
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: "INFO 缺少构造期 Calendar owner".to_owned(),
                })?;
        if frontier.tick != self.cur_tick
            || !self.staging_deferred.is_empty()
            || self.batches_after_seal != 0
            || (self.cur_tick != self.committed_tick && self.seal_acked_len.is_none())
        {
            return Err(RuntimeError::ProtocolInvariant {
                detail: "INFO World 见证与组已收束 tick 不一致".to_owned(),
            });
        }
        let layout = crate::session::exchange_calendar_model::SessionTickLayout {
            ticks_per_day: self.ticks_per_day,
            auction_ticks: self.auction_ticks,
            closing_auction_ticks: self.closing_auction_ticks,
        };
        let input = if let Some(record) = clock.committed_record() {
            record.calendar.after_input()
        } else if let Some(snapshot) = self.snapshot.as_ref().filter(|s| {
            s.calendar.after_input().tick == self.cur_tick
                && s.calendar.day().day_model().current_date() == frontier.civil_date
        }) {
            snapshot.calendar.after_input()
        } else {
            let before = clock.day().day_model().shared_sessions_before_date();
            let completed_today = matches!(
                clock.input().progress,
                crate::session::exchange_calendar_model::SharedDayProgress::TradingCompleted
            );
            let sessions = if completed_today { before + 1 } else { before };
            crate::session::calendar_clock_input_with_day_start(
                clock.day(),
                layout,
                self.cur_tick,
                Some(self.cur_tick),
                sessions,
            )
            .map_err(|error| RuntimeError::ProtocolInvariant {
                detail: error.to_string(),
            })?
        };
        clock.validate(super::information_clock_context::ExpectedInformationClock {
            source: owner,
            bindings,
            date: frontier.civil_date,
            layout,
            input,
            through,
            anchors,
        })?;
        if let Some(record) = clock.committed_record() {
            let inherited = self
                .inherited_calendar
                .as_ref()
                .is_some_and(|inherited| inherited.accepts(record, frontier));
            let native = self.snapshot.as_ref().is_some_and(|snapshot| {
                Arc::ptr_eq(&snapshot.calendar, &record.calendar)
                    && record.source.tick == self.cur_tick
                    && record.source.authority_epoch == frontier.authority_epoch
                    && record.source.civil_date == frontier.civil_date
                    && record.source.generation <= frontier.generation
            });
            if !inherited && !native {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "INFO 已提交 TickArc 缺真实 Start/Seal 或已认证继承资格".to_owned(),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn bind_calendar(
        &mut self,
        source: Arc<crate::session::market_calendar_context::MarketCalendarSource>,
        bindings: Vec<(crate::StockId, crate::calendar::CalendarExchange)>,
    ) {
        self.calendar_owner = Some((source, bindings));
    }

    /// 构造组状态（全新世界：tick 0 起步）。
    #[cfg(test)]
    pub(super) fn new(setup: GroupSetup) -> Self {
        Self::new_with_initial_tick(
            setup.group,
            setup.accounts,
            Vec::new(),
            std::sync::Arc::new(crate::information::PublicLibrary::default()),
            setup.chunk,
            setup.lot,
            setup.config,
            setup.ticks_per_day,
            0,
            0,
            0,
            setup.decision,
            setup.plans,
            None,
            setup.script,
        )
    }

    /// 构造组状态（D0：从 initial_tick 起步——恢复/接管对齐；Start 的
    /// tick 连续性校验按绝对 tick 推导）。
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_initial_tick(
        group: GroupIdx,
        accounts: Vec<GroupAccount>,
        belief_states_seed: Vec<Option<super::world::BeliefParticipantSnapshot>>,
        library_seed: std::sync::Arc<crate::information::PublicLibrary>,
        chunk: usize,
        lot: u32,
        config: Arc<GameConfig>,
        ticks_per_day: u64,
        initial_tick: u64,
        auction_ticks: u64,
        closing_auction_ticks: u64,
        decision: Option<(Vec<NpcProfile>, u32)>,
        plans: Vec<Box<dyn PlanChain>>,
        root_projection: Option<std::sync::Arc<crate::runtime::world::RootProjection>>,
        script: GroupScript,
    ) -> Self {
        let n_stocks = accounts.first().map(|a| a.shares.len()).unwrap_or(0);
        // P2-1a：名册长度先于 seed move 记录（dirty 掩码初始化用）。
        let belief_roster = belief_states_seed.len();
        // ⑤a：due 堆构造期全量 seed（先于 decision move 计算初始项
        //——不变式起点：∀local 初始 (next_due, local) 在堆）。
        let due_heap_seed: std::collections::BinaryHeap<std::cmp::Reverse<(u64, LocalIdx)>> =
            decision
                .as_ref()
                .map(|(profiles, _)| {
                    profiles
                        .iter()
                        .enumerate()
                        .map(|(i, p)| std::cmp::Reverse((p.next_due, i as LocalIdx)))
                        .collect()
                })
                .unwrap_or_default();
        let initial_company_facts = root_projection
            .as_ref()
            .map(|p| Arc::clone(&p.initial_company_facts));
        let mut state = GroupState {
            calendar_owner: None,
            admin_pending: None,
            admin_last_id: 0,
            repurchase_projections: std::collections::BTreeMap::new(),
            repurchase_pending_tails: std::collections::BTreeMap::new(),
            #[cfg(test)]
            admin_fault: None,
            group,
            accounts: accounts.into_iter().map(std::sync::Arc::new).collect(),
            undo: Vec::new(),
            staging_deferred: Vec::new(),
            account_dirty_set: Default::default(),
            seal_acked_len: None,
            batches_after_seal: 0,
            seal_handle_ns: 0,
            #[cfg(test)]
            seal_knob_tamper_shard: false,
            #[cfg(test)]
            seal_knob_skip_last_shard: false,
            seal_drain_batches: 0,
            seal_wait_batches: 0,
            seal_deferred_ns: 0,
            seal_shard_ns: 0,
            cur_tick: initial_tick,
            cur_round: 0,
            committed_tick: initial_tick,
            committed_hash: 0,
            skipped_orders: 0,
            decide_calls_total: 0,
            cancel_intents_total: 0,
            chunk,
            lot,
            config,
            ticks_per_day,
            auction_ticks,
            closing_auction_ticks,
            decision,
            snapshot: None,
            plans,
            plan_fills: Vec::new(),
            retail_orders: Default::default(),
            retail_before: Default::default(),
            observed: Vec::new(),
            external_pending: Vec::new(),
            round_rejections: Vec::new(),
            external_cancels: Vec::new(),
            observation_inputs: vec![ObservationInputs::default(); n_stocks],
            belief_states: belief_states_seed,
            // P2-1a：dirty 掩码随名册长度初始化（构造期全 false——组端
            // 初值=会话投影同源，无需回装）。
            belief_dirty: vec![false; belief_roster],
            belief_pending_dirty: Vec::new(),
            library: library_seed,
            current_company_facts: None,
            information_observed_through: None,
            information_signature: None,
            information_handover_installed: false,
            inherited_calendar: None,
            root_projection,
            child_in_flight: Default::default(),
            non_plan_orders: Default::default(),
            admin_treasury_bindings: Vec::new(),
            plan_undo_saved: false,
            pending_force_due: Vec::new(),
            retail_traces: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            round_decision_traces: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            quote_trace_constraints: Vec::new(),
            #[cfg(feature = "simulation-diagnostics")]
            quote_causal_budget: None,
            roster_offset: 0,
            attention_evolved: Vec::new(),
            #[cfg(test)]
            #[cfg(test)]
            injected_assessments: Vec::new(),
            #[cfg(test)]
            observation_overrides: std::collections::BTreeMap::new(),
            #[cfg(test)]
            force_continuation: false,
            #[cfg(test)]
            misroute_ops_once_for_test: None,
            #[cfg(test)]
            final_flush_sent_once_for_test: None,
            #[cfg(test)]
            disconnected_flush_for_test: None,
            plan_book: crate::plans::PlanBook::default(),
            due_heap: due_heap_seed,
            plan_book_dirty: true,
            script,
        };
        if let Some(facts) = initial_company_facts {
            state
                .install_initial_company_facts(facts)
                .expect("构造静点安装 CompanyReadFacts");
        }
        state
    }

    /// 当前态哈希（FNV-1a，按名册与股序确定序遍历）。仅域内容（账户），不含
    /// 协议位置字段（tick/轮）——跨 tick 可比（Abort 回滚等价判据）。
    #[cfg(test)]
    fn owns_plan_account(&self, owner: crate::AccountId) -> bool {
        self.root_projection.as_ref().is_some_and(|root| {
            roster_slice(&root.account_ids, self.roster_offset, self.accounts.len())
                .contains(&owner)
        })
    }

    #[cfg(test)]
    fn validate_plan_writer(
        &self,
        owner: crate::AccountId,
        book: &crate::plans::PlanBook,
    ) -> Result<(), RuntimeError> {
        if !self.owns_plan_account(owner)
            || book
                .owner_sequences()
                .any(|cursor| !self.owns_plan_account(cursor.owner))
            || book.plan_ids().any(|id| !self.owns_plan_account(id.owner))
        {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "PlanWriterOwnershipViolation：group={}, owner={owner:?}",
                    self.group
                ),
            });
        }
        if book.policy() != self.plan_book.policy() {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("PlanPolicyMismatch：group={}", self.group),
            });
        }
        Ok(())
    }

    /// 预检全部组成功后，单次移交本组计划和既有票。
    pub(crate) fn install_plan_seed(&mut self, seed: PreparedPlanSeed) {
        self.plan_book = seed.book;
        self.child_in_flight = seed.tickets;
        self.non_plan_orders.clear();
        self.plan_book_dirty = true;
    }

    pub(crate) fn install_repurchase_seeds(
        &mut self,
        rows: &std::collections::BTreeMap<
            crate::plans::PlanId,
            super::protocol::RepurchaseExecutionProjection,
        >,
    ) {
        self.repurchase_projections = rows
            .iter()
            .filter(|(id, _)| self.plan_book.entry(**id).is_ok())
            .map(|(id, row)| (*id, row.clone()))
            .collect();
    }

    pub fn state_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        h = fnv(h, self.group as u64);
        for a in &self.accounts {
            h = fnv(h, a.cash as u64);
            for &s in &a.shares {
                h = fnv(h, s as u64);
            }
            for &f in &a.frozen_today {
                h = fnv(h, f as u64);
            }
            for &f in &a.foreign_active {
                h = fnv(h, f as u64);
            }
            // Sol 五审：在途镜像入哈希（Abort 回滚等价判据覆盖镜像漂移）。
            for &p in &a.pending_sell_qty {
                h = fnv(h, p as u64);
            }
            h = fnv(h, a.buy_purse_held_cents as u64);
        }
        // Sol 二审修复集 5：attention 调度态（next_due）入全量哈希——
        // Abort 回滚等价判据覆盖"决策已重排但未回放"的漂移。
        if let Some((profiles, _)) = &self.decision {
            for p in profiles {
                h = fnv(h, p.next_due);
            }
        }
        // Sol 整改 1：计划域新状态入哈希（簿数值面+在途+身份计数——
        // Abort 回滚等价判据覆盖计划/身份漂移）。
        let policy = self.plan_book.policy();
        h = fnv(h, policy.reverse_revision_threshold_bp as u64);
        h = fnv(h, policy.review_signal_delta_bp as u64);
        h = fnv(h, policy.review_price_change_bp as u64);
        for cursor in self.plan_book.owner_sequences() {
            h = fnv(h, cursor.owner.0);
            h = fnv(h, cursor.next_sequence.is_some() as u64);
            if let Some(next) = cursor.next_sequence {
                h = fnv(h, next);
            }
        }
        for plan_id in self.plan_book.plan_ids() {
            let entry = self.plan_book.entry(plan_id).expect("计划迭代身份存在");
            h = fnv(h, plan_id.owner.0);
            h = fnv(h, plan_id.sequence);
            match entry {
                crate::plans::PlanEntry::Investor(plan) => {
                    h = fnv(h, 0);
                    h = fnv(h, u64::from(plan.filled_qty()));
                    h = fnv(
                        h,
                        match plan.status() {
                            crate::plans::PlanStatus::Active => 0,
                            crate::plans::PlanStatus::Paused { .. } => 1,
                            crate::plans::PlanStatus::Completed => 2,
                            crate::plans::PlanStatus::Terminated { .. } => 3,
                        },
                    );
                    h = fnv(h, plan.active_child_order_id().map_or(0, |o| o.0));
                }
                crate::plans::PlanEntry::IssuerRepurchase(plan) => {
                    h = fnv(h, 1);
                    h = fnv(h, u64::from(plan.issuer().0));
                    h = fnv(h, u64::from(plan.stock().0));
                    h = fnv(
                        h,
                        match plan.status() {
                            crate::plans::RepurchaseExecutionStatus::Funded => 0,
                            crate::plans::RepurchaseExecutionStatus::Draining => 1,
                            crate::plans::RepurchaseExecutionStatus::Closed => 2,
                        },
                    );
                    h = fnv(h, plan.execution().is_some() as u64);
                    if let Some(leg) = plan.execution() {
                        h = fnv(h, u64::from(leg.child_qty()));
                        h = fnv(h, leg.limit_price().cents() as u64);
                        h = fnv(h, leg.expires_market_minute());
                        h = fnv(h, leg.active_child_remaining_qty().is_some() as u64);
                        if let Some(qty) = leg.active_child_remaining_qty() {
                            h = fnv(h, u64::from(qty));
                        }
                    }
                }
            }
        }
        h = self.hash_repurchase_projections(h);
        h = self.hash_repurchase_pending_tails(h);
        for ((account, code), ticket) in &self.child_in_flight {
            h = fnv(h, account.0);
            h = fnv(h, u64::from(code.0));
            h = fnv(h, ticket.qty);
            h = fnv(h, ticket.price as u64);
            h = fnv(h, matches!(ticket.side, Side::Buy) as u64);
            h = fnv(h, ticket.order_id.map_or(0, |o| o.0));
            // Sol 二审修复集 2：实时余量/累计成交额入哈希（Abort 回滚等价
            // 判据覆盖票推进漂移）。
            h = fnv(h, ticket.remaining);
            h = fnv(h, ticket.charged_cents as u64);
            if let Some(source) = &ticket.repurchase {
                h = fnv(h, 0x5250_534f_5552_4345);
                for value in [
                    source.request_key.plan_id.owner.0,
                    source.request_key.plan_id.sequence,
                    u64::from(source.request_key.stock.0),
                    source.request_key.requested_trading_day,
                    source.purse_initial as u64,
                    source.returned_cumulative as u64,
                    source.phase as u64,
                ] {
                    h = fnv(h, value);
                }
                h = fnv(h, source.last_progress_position.is_some() as u64);
                if let Some((tick, round)) = source.last_progress_position {
                    h = fnv(h, tick);
                    h = fnv(h, u64::from(round));
                }
            }
        }
        h
    }

    /// 逆序回放可逆日志（Abort/panic 回滚）：恢复到本 tick 起始（上一收敛态）。
    fn rollback(&mut self) {
        for entry in self.undo.drain(..).rev() {
            match entry {
                GroupUndo::Cash { local, delta } => {
                    std::sync::Arc::make_mut(&mut self.accounts[local as usize]).cash -= delta;
                }
                GroupUndo::Shares {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut self.accounts[local as usize])
                        .shares[stock as usize];
                    *slot = (i128::from(*slot) - delta) as u64;
                }
                GroupUndo::ForeignActive {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut self.accounts[local as usize])
                        .foreign_active[stock as usize];
                    *slot = (i64::from(*slot) - i64::from(delta)) as u32;
                }
                GroupUndo::Frozen {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut self.accounts[local as usize])
                        .frozen_today[stock as usize];
                    *slot = (i128::from(*slot) - delta) as u64;
                }
                GroupUndo::NextDue { local, prev } => {
                    // Sol 二审修复集 5：回放恢复重排前 due——重跑同 tick
                    // 时该 NPC 仍到期（决策次数不少一次）。
                    if let Some((profiles, _)) = &mut self.decision {
                        if let Some(p) = profiles.get_mut(local as usize) {
                            p.next_due = prev;
                            // ⑤a：恢复也是变化——push 恢复值（失败尝试的
                            // 重排项变陈旧，pop 核验自然丢弃）。
                            self.due_heap.push(std::cmp::Reverse((prev, local)));
                        }
                    }
                }
                GroupUndo::CostBasis {
                    local,
                    stock,
                    d_invested,
                    d_recovered,
                } => {
                    let acct = std::sync::Arc::make_mut(&mut self.accounts[local as usize]);
                    acct.invested_cents[stock as usize] -= d_invested;
                    acct.recovered_cents[stock as usize] -= d_recovered;
                }
                GroupUndo::Personal { local, prev } => {
                    if let Some(slot) = self.belief_states.get_mut(local as usize) {
                        *slot = Some(*prev);
                    }
                }
                GroupUndo::PlanBook { prev } => {
                    self.plan_book = *prev;
                    // ⑤b：回滚恢复也是变化——置 dirty 使下拍全量上行
                    // 恢复值（驱动器装恢复值==session 回滚后镜像值，
                    // 同值无害；漏置则镜像漏更新红证抓）。
                    self.plan_book_dirty = true;
                }
                GroupUndo::EverHeld { local, stock, prev } => {
                    if let Some(acct) = self.accounts.get_mut(local as usize) {
                        std::sync::Arc::make_mut(acct).ever_held[stock as usize] = prev;
                    }
                }
                GroupUndo::PendingSell {
                    local,
                    stock,
                    delta,
                } => {
                    let acct = std::sync::Arc::make_mut(&mut self.accounts[local as usize]);
                    let slot = &mut acct.pending_sell_qty[stock as usize];
                    *slot = (i128::from(*slot) - delta).max(0) as u64;
                }
                GroupUndo::BuyPurseHeld { local, delta } => {
                    std::sync::Arc::make_mut(&mut self.accounts[local as usize])
                        .buy_purse_held_cents -= delta;
                }
                GroupUndo::ChildInFlight {
                    account,
                    code,
                    prev,
                } => {
                    // Sol 整改 2：恢复变更前票值（None=原本不在途）。
                    match prev {
                        Some(ticket) => {
                            self.child_in_flight.insert((account, code), ticket);
                        }
                        None => {
                            self.child_in_flight.remove(&(account, code));
                        }
                    }
                }
                GroupUndo::RepurchaseTail { plan_id, previous } => match previous {
                    Some((len, cursor)) => {
                        let tail = self
                            .repurchase_pending_tails
                            .get_mut(&plan_id)
                            .expect("追加来源的逆操作必须有原 tail");
                        tail.facts.truncate(len);
                        tail.cursor = cursor;
                    }
                    None => {
                        self.repurchase_pending_tails.remove(&plan_id);
                    }
                },
            }
        }
        self.staging_deferred.clear();
        self.retail_orders.clear();
        self.retail_before.clear();
        self.account_dirty_set.clear();
        self.plan_fills.clear();
        self.plan_undo_saved = false;
        // eager 分域：Seal 收敛点基线作废（Abort 后重跑不再持有基线——
        // Start 防御以新基线重建）。
        self.seal_acked_len = None;
        self.batches_after_seal = 0;
        // Sol 二审修复集 4：未消费的 ForceDue 待办一并作废（指令失效
        // 需重发）；已入日志域的由上方 undo 逆序回放冲回。
        self.pending_force_due.clear();
        #[cfg(feature = "simulation-diagnostics")]
        {
            self.round_decision_traces.clear();
            self.quote_trace_constraints.clear();
            self.quote_causal_budget = None;
        }
        self.cur_tick = self.committed_tick;
        self.cur_round = 0;
    }

    fn acct_mut(&mut self, local: LocalIdx) -> Result<&mut GroupAccount, RuntimeError> {
        let group = self.group;
        let slot = self.accounts.get_mut(local as usize).ok_or_else(|| {
            RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} 收到越界 local={local}"),
            }
        })?;
        // Arc COW：分片共享后首写克隆一次（此后独占零拷贝）。
        Ok(std::sync::Arc::make_mut(slot))
    }

    /// undo 入账统一入口：账户域族（F1/F2/F3 即时域+F4 曾持有）顺带登记
    /// `account_dirty_set`（SealAck 分片集合的即时维护——Seal 临界路径免
    /// O(undo_len) 重扫）；非账户域族（NextDue/Personal/PlanBook/
    /// ChildInFlight）不进分片。集合生命周期与 undo 日志同步（Start/回滚/
    /// 日结转正清空；Seal take 消费——与原 Seal 期全日志扫描的族集合
    /// 逐族一致，等价替换）。
    fn push_undo(&mut self, entry: GroupUndo) {
        match &entry {
            GroupUndo::Cash { local, .. }
            | GroupUndo::Shares { local, .. }
            | GroupUndo::ForeignActive { local, .. }
            | GroupUndo::Frozen { local, .. }
            | GroupUndo::CostBasis { local, .. }
            | GroupUndo::EverHeld { local, .. }
            | GroupUndo::PendingSell { local, .. }
            | GroupUndo::BuyPurseHeld { local, .. } => {
                self.account_dirty_set.insert(*local);
            }
            GroupUndo::NextDue { .. }
            | GroupUndo::Personal { .. }
            | GroupUndo::PlanBook { .. }
            | GroupUndo::ChildInFlight { .. }
            | GroupUndo::RepurchaseTail { .. } => {}
        }
        self.undo.push(entry);
    }

    /// eager 分域即时相（Q2 批 2）：Batch 消息**到达即**应用 F1/F2/F3
    /// delta 族（Cash/Shares/Frozen/ForeignActive/CostBasis/PendingSell/
    /// BuyPurseHeld——回放算子 `-=` 对全应用封闭，与决策段记录任意交错
    /// 无害，合同 delta_undo_shuffled_replay_equivalence 守卫），并把
    /// F4/F5/F6 序敏感族按原批内序暂存 `staging_deferred`（延迟相在
    /// Continue/Seal 消息点重放）。语义等价锚：同一落账逻辑/undo 日志/
    /// 防御核对；原"落账点=消息点"拆为"即时域=到达点、延迟域=消息点"，
    /// 两时点间组线程串行无其他账户写（判定读值等价）。
    fn apply_batch_immediate(
        &mut self,
        batch: DeskBatch,
        expected_tick: u64,
        expected_round: u32,
    ) -> Result<(), RuntimeError> {
        batch
            .verify_tick_round(expected_tick, expected_round)
            .map_err(|m| RuntimeError::ProtocolInvariant {
                detail: format!("组 {} 批次防御核对失败：{m}", self.group),
            })?;
        let stock_idx = batch.stock as usize;
        if stock_idx >= self.accounts.first().map(|a| a.shares.len()).unwrap_or(0) {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {} 批次股索引越界：{stock_idx}", self.group),
            });
        }
        let stock = batch.stock;
        let repurchase = self.prepare_repurchase_batch(&batch)?;
        // 成交事实即时进计划结果缓冲（信息回流：续行由 FillFact 驱动，
        // F §4.3——Continue 轮"先见 fills 再续行"语义不因分域改变）。
        self.plan_fills.extend(batch.fills.iter().copied());
        // 买入股份在 fill 循环之后才由实体落账，先累计以还原逐笔持仓。
        let mut bought = std::collections::BTreeMap::<LocalIdx, u64>::new();
        let mut deferred = DeferredBatch {
            stock,
            fills: batch.fills.clone(),
            actions: Vec::new(),
            touched: Vec::new(),
        };
        // fill 循环即时域：成本基（F2）+在途镜像（F2）。计划推进
        // （F5/F6——apply_fill_plan_progress）延迟重放（fills 已暂存）。
        let mut touched: Vec<(LocalIdx, StockIdx)> = Vec::new();
        for fill in &batch.fills {
            if fill.owner.0 != self.group {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {} 批次收到外组成交事实 owner={:?}",
                        self.group, fill.owner
                    ),
                });
            }
            let local = fill.owner.1;
            let is_retail = self
                .belief_states
                .get(local as usize)
                .and_then(Option::as_ref)
                .is_some_and(|snapshot| snapshot.retail_experience.is_some());
            if is_retail {
                let acct = self.accounts.get(local as usize).ok_or_else(|| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {} 成交账户越界：local={local}", self.group),
                    }
                })?;
                let before = acct.shares[stock_idx]
                    .checked_add(acct.pending_sell_qty[stock_idx])
                    .and_then(|qty| qty.checked_add(bought.get(&local).copied().unwrap_or(0)))
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {} 成交前持仓溢出：local={local}", self.group),
                    })?;
                let cost = crate::account::Position::from_restored_parts(
                    before,
                    0,
                    acct.invested_cents[stock_idx],
                    acct.recovered_cents[stock_idx],
                )
                .cost_price()
                .filter(|price| *price > Money::ZERO);
                self.retail_before
                    .entry((local, stock))
                    .or_insert((before, cost));
                let rank = match fill.side {
                    Side::Buy => 0,
                    Side::Sell => 1,
                };
                let order = self
                    .retail_orders
                    .entry((local, stock, rank, fill.order))
                    .or_insert((0, 0));
                order.0 = order.0.checked_add(fill.qty).ok_or_else(|| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {} 订单成交数量溢出", self.group),
                    }
                })?;
                let gross = i64::try_from(fill.qty)
                    .ok()
                    .and_then(|q| fill.price.checked_mul(q))
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {} 订单成交额溢出", self.group),
                    })?;
                order.1 =
                    order
                        .1
                        .checked_add(gross)
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!("组 {} 订单成交额汇总溢出", self.group),
                        })?;
            }
            if fill.side == Side::Buy {
                let qty = bought.entry(local).or_default();
                *qty =
                    qty.checked_add(fill.qty)
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!("组 {} 买入数量溢出：local={local}", self.group),
                        })?;
            }
            self.apply_fill_cost_basis(stock, fill)?;
            if !touched.contains(&(fill.owner.1, stock)) {
                touched.push((fill.owner.1, stock));
            }
            // Sol 五审：在途镜像统一按 fill 推进（不限计划链票——
            // 外部/retail 单同口径）：卖腿余量减；买腿占用减实付
            //（gross+佣金+过户=desk buyer_charge 同式）。
            let gross = i64::try_from(fill.qty)
                .ok()
                .and_then(|q| fill.price.checked_mul(q))
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!("组 {} 成交额溢出", self.group),
                })?;
            match fill.side {
                Side::Sell => {
                    let acct = std::sync::Arc::make_mut(&mut self.accounts[fill.owner.1 as usize]);
                    let before = acct.pending_sell_qty[stock_idx];
                    let after = before.saturating_sub(fill.qty);
                    acct.pending_sell_qty[stock_idx] = after;
                    if before != after {
                        self.push_undo(GroupUndo::PendingSell {
                            local: fill.owner.1,
                            stock,
                            delta: -i128::from(before - after),
                        });
                    }
                }
                Side::Buy => {
                    let charge = gross + fill.commission + fill.transfer_fee;
                    let acct = std::sync::Arc::make_mut(&mut self.accounts[fill.owner.1 as usize]);
                    acct.buy_purse_held_cents -= charge;
                    self.push_undo(GroupUndo::BuyPurseHeld {
                        local: fill.owner.1,
                        delta: -charge,
                    });
                }
            }
        }
        // Sol 整改 2：拒收回执=失败释放（未受理票清除——desk 拒收的挂单
        // 从未成交，票 order_id=None 走未受理释放路径）。票域（F6）延迟
        // 重放——原批内序（receipts 在 entities 前）由 actions 追加序保持。
        for receipt in &batch.receipts {
            let rejected = matches!(
                receipt.kind,
                crate::runtime::ReceiptKind::PriceOutOfBand
                    | crate::runtime::ReceiptKind::NotRoundLot
                    | crate::runtime::ReceiptKind::ExceedsOrderCap
                    | crate::runtime::ReceiptKind::PhaseRejected
                    | crate::runtime::ReceiptKind::AuctionLimitOrderRequired
            );
            if rejected {
                deferred.actions.push(DeferredAction::TicketRelease {
                    local: receipt.owner.1,
                    order_serial: receipt.order.1,
                });
            }
        }
        // entities：即时域落账（F1/F2/F3）；Closed 票释放（F6）与
        // RefundedShares 曾持有复位（F4）按原 entities 序进 actions。
        for entity in batch.entities {
            self.apply_entity(stock, entity, &mut deferred)?;
        }
        // 清仓成本基清零（F2——实体落账后按期末 shares/在途判定：对齐
        // session 清仓删除条目——下次买入从零新建，避免再持有后
        // cost_price 漂移）。曾持有翻转（F4）随 touched 延迟到批尾重放。
        self.clear_flat_cost_basis(&touched);
        deferred.touched = touched;
        self.install_repurchase_batch(repurchase);
        self.staging_deferred.push(deferred);
        Ok(())
    }

    /// eager 分域延迟相：暂存的 F4/F5/F6 延迟动作按原批内序重放。
    /// 调用点=Continue/Seal/Shutdown/DayEnd 消息点（与原 apply_staging
    /// 消费点一致——续行决策可见推进后的计划簿/票；Seal 相位到达时
    /// 全部批次的延迟项已在等待窗暂存齐，S4 锁步不变量承载）。
    fn apply_deferred(&mut self) -> Result<(), RuntimeError> {
        for deferred in std::mem::take(&mut self.staging_deferred) {
            self.replay_deferred_batch(deferred)?;
        }
        Ok(())
    }

    /// 单批延迟重放（原 apply_staging 批内序的 F4/F5/F6 部分）：
    /// fills 计划推进（F5/F6）→ actions 票释放/曾持有复位（F6/F4）→
    /// 批尾三连：曾持有翻转（F4）→ 逐笔经历转移（F5）→ 记忆裁剪（F5）。
    /// 延迟相不写账户资源域（F1/F2/F3 已在即时相定型）——判定读值
    /// =即时相末值，与原批尾时点等价（延迟域不触碰资源域字段）。
    fn replay_deferred_batch(&mut self, deferred: DeferredBatch) -> Result<(), RuntimeError> {
        let stock = deferred.stock;
        for fill in &deferred.fills {
            self.apply_fill_plan_progress(stock, fill)?;
        }
        for action in deferred.actions {
            match action {
                DeferredAction::TicketRelease {
                    local,
                    order_serial,
                } => {
                    self.release_child_ticket(stock, local, order_serial)?;
                }
                DeferredAction::EverReset { local } => {
                    // RefundedShares 复位（原 apply_entity 批内位置）：qty>0
                    // 的再持有=曾持有位复位；读当前值翻转（即时相不写
                    // ever_held——延迟相内按原序重放等价原批内判定）。
                    let acct = std::sync::Arc::make_mut(&mut self.accounts[local as usize]);
                    if acct.ever_held[stock as usize] {
                        acct.ever_held[stock as usize] = false;
                        self.push_undo(GroupUndo::EverHeld {
                            local,
                            stock,
                            prev: true,
                        });
                    }
                }
            }
        }
        // 批尾曾持有翻转（原 clear_flat_cost_basis 批内位置）：期末
        // shares==0 → true（对齐 session 清仓保留零量条目）；>0 → false。
        let touched = deferred.touched;
        for &(local, stock) in &touched {
            let acct = std::sync::Arc::make_mut(&mut self.accounts[local as usize]);
            let prev_ever = acct.ever_held[stock as usize];
            let now_ever = acct.shares[stock as usize] == 0;
            if prev_ever != now_ever {
                acct.ever_held[stock as usize] = now_ever;
                self.push_undo(GroupUndo::EverHeld {
                    local,
                    stock,
                    prev: prev_ever,
                });
            }
        }
        // Sol D3b 件 1：fill 触达账户的个人记忆裁剪（F5——对齐 session
        // candidate_commit 的逐账户 prune_plan_personal_memory——
        // completed_sell 2069 残余收口；清仓后售出股脱离保护集）。
        for (local, _) in &touched {
            self.prune_personal_memory_after_completion(*local);
        }
        Ok(())
    }

    /// 连续竞价成交使用结算前的权威共享时钟。
    fn retail_tick_moment(&self) -> Result<crate::experience::ExperienceMoment, RuntimeError> {
        let snapshot = self
            .snapshot
            .as_ref()
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!("组 {} 成交缺 Calendar snapshot", self.group),
            })?;
        let clock = snapshot.calendar.before_projection();
        Ok(crate::experience::ExperienceMoment {
            civil_date: snapshot.civil_date,
            market_minute: clock.completed_shared_minute_count(),
            trading_day: snapshot
                .calendar
                .before_projection()
                .completed_shared_session_count(),
        })
    }

    /// 与 retail_projection 一样按账户、股票、方向和订单汇总，以整分均价写入。
    fn flush_retail_fills(
        &mut self,
        moment: crate::experience::ExperienceMoment,
    ) -> Result<(), RuntimeError> {
        let orders = std::mem::take(&mut self.retail_orders);
        let mut before = std::mem::take(&mut self.retail_before);
        for ((local, stock, rank, order), (qty, gross)) in orders {
            let (running, cost) =
                before
                    .get_mut(&(local, stock))
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {} 订单缺成交前持仓：local={local}, stock={stock}",
                            self.group
                        ),
                    })?;
            let side = if rank == 0 { Side::Buy } else { Side::Sell };
            let after = match side {
                Side::Buy => running.checked_add(qty),
                Side::Sell => running.checked_sub(qty),
            }
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} 订单持仓变化无效：local={local}, stock={stock}",
                    self.group
                ),
            })?;
            let price = i64::try_from(qty)
                .ok()
                .and_then(|q| gross.checked_div(q))
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!("组 {} 订单成交数量为零或溢出", self.group),
                })?;
            let group = self.group;
            let snapshot = self
                .belief_states
                .get_mut(local as usize)
                .and_then(Option::as_mut)
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} 成交缺个人态：local={local}"),
                })?;
            let prev = snapshot.clone();
            let experience = snapshot.retail_experience.as_mut().ok_or_else(|| {
                RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} 成交缺散户经历：local={local}"),
                }
            })?;
            let mut next = experience.clone();
            next.record_fill_dated(
                &crate::StockId(u32::from(stock)),
                side,
                Money::from_cents(price),
                *running,
                after,
                *cost,
                Some(order_id_of(&order).0),
                moment,
            )
            .map_err(|error| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {group} 成交经历转移失败：local={local}, stock={stock}：{error:?}"
                ),
            })?;
            *experience = next;
            self.push_undo(GroupUndo::Personal {
                local,
                prev: Box::new(prev),
            });
            self.belief_dirty[local as usize] = true;
            *running = after;
        }
        Ok(())
    }

    /// 单笔成交的成本基落账（买腿 invested += price×qty、卖腿 recovered
    /// += price×qty；费用不入账）。记逆操作（Abort 冲回）。
    fn apply_fill_cost_basis(
        &mut self,
        stock: StockIdx,
        fill: &FillFact,
    ) -> Result<(), RuntimeError> {
        let group = self.group;
        if fill.owner.0 != group {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} 批次收到外组成交事实 owner={:?}", fill.owner),
            });
        }
        let local = fill.owner.1;
        let amount = Money::from_cents(fill.price)
            .mul_shares(fill.qty)
            .map_err(|e| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {group} 成本基金额溢出：local={local}, stock={stock}, price={}, qty={}：{e:?}",
                    fill.price, fill.qty
                ),
            })?
            .cents();
        let (d_invested, d_recovered) = match fill.side {
            Side::Buy => (amount, 0),
            Side::Sell => (0, amount),
        };
        let acct = self.acct_mut(local)?;
        let slot = &mut acct.invested_cents[stock as usize];
        *slot = slot
            .checked_add(d_invested)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {group} invested 溢出：local={local}, stock={stock}, delta={d_invested}"
                ),
            })?;
        let acct = self.acct_mut(local)?;
        let slot = &mut acct.recovered_cents[stock as usize];
        *slot = slot
            .checked_add(d_recovered)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {group} recovered 溢出：local={local}, stock={stock}, delta={d_recovered}"
                ),
            })?;
        self.push_undo(GroupUndo::CostBasis {
            local,
            stock,
            d_invested,
            d_recovered,
        });
        Ok(())
    }

    /// Sol 整改 2：成交事实的计划推进。身份=FillFact.order 确定性合成
    ///（首见 adopt，数量=**挂出量**——完整子单数量）；部分成交推进
    /// remaining；全成清在途票（下一轮可再报价——加仓）。
    fn apply_fill_plan_progress(
        &mut self,
        stock: StockIdx,
        fill: &FillFact,
    ) -> Result<(), RuntimeError> {
        let group = self.group;
        if self.company_child_at(fill.owner.1, stock) {
            return Ok(());
        }
        // P0 缺陷修复：`fill.owner.1` 是**组内** LocalIdx（Owner=(GroupIdx,
        // LocalIdx)，同文件 apply_fill_cost_basis 即以其索引 self.accounts），
        // 而 account_ids 为全局名册序 ⇒ 须加 roster_offset。漏偏移时组 g≥1
        // 命中组 0 的账户（有票则错推进，无票则静默 return Ok(())——尾组
        // 计划推进整段跳过，不 panic）。
        let Some(&account) = self.root_projection.as_ref().and_then(|projection| {
            projection
                .account_ids
                .get(self.roster_offset + fill.owner.1 as usize)
        }) else {
            return Ok(());
        };
        let code = crate::StockId(u32::from(stock));
        let fill_order_id = order_id_of(&fill.order);
        if self.non_plan_orders.contains(&fill_order_id.0) {
            return Ok(());
        }
        // 在途票（本 (账户, 股) 唯一）——无票=非计划链子单（retail/做T/注入）。
        let Some(mut ticket) = self.child_in_flight.get(&(account, code)).cloned() else {
            self.non_plan_orders.insert(fill_order_id.0);
            return Ok(());
        };
        match self.plan_book.active_entry(account, &code) {
            Some(crate::plans::PlanEntry::IssuerRepurchase(plan)) => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!("公司计划尚未接入真实成交来源：{:?}", plan.plan_id()),
                });
            }
            Some(crate::plans::PlanEntry::Investor(plan)) if plan.direction() == fill.side => {}
            _ => return Ok(()),
        }
        // Sol 终审四审 A2：日基准=(tick−1)/tpd（首拍属 day 0——与
        // session.day 同基；此前 tick/tpd 使组内日历超前 1，plan 事件
        // day 超前触发 session 日终迁移的 precedes 校验拒绝）。
        let day = self
            .stock_trading_day(code)?
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: "closed 证券收到子单生命周期".to_owned(),
            })?;
        self.save_plan_book_undo();
        // 首见 adopt（身份=FillFact.order 合成；数量=挂出量——完整）。
        if ticket.order_id.is_none() {
            let order_id = order_id_of(&fill.order);
            let child_qty = ticket.qty;
            let adopted = self
                .plan_book
                .record_child_submitted(account, &code, fill.side, order_id, child_qty, day)
                .unwrap_or_else(|error| {
                    panic!("组内子单身份登记失败 {account:?} {code:?}: {error}")
                });
            if !adopted {
                // 计划已无执行腿或方向已不匹配（例如修订/暂停后残留的在途单成交），
                // 不得强行登记 ticket.order_id，避免后续解包执行腿触发 panic 杀死组线程。
                self.non_plan_orders.insert(order_id.0);
                return Ok(());
            }
            ticket.order_id = Some(order_id);
            self.push_undo(GroupUndo::ChildInFlight {
                account,
                code,
                prev: Some(ChildTicket {
                    qty: ticket.qty,
                    side: ticket.side,
                    price: ticket.price,
                    order_id: None,
                    remaining: ticket.remaining,
                    charged_cents: ticket.charged_cents,
                    repurchase: ticket.repurchase.clone(),
                }),
            });
            self.child_in_flight.insert((account, code), ticket.clone());
        }
        let Some(order_id) = ticket.order_id else {
            return Ok(());
        };
        // Sol 二审修复集 3（六审勘正）：票已有身份时成交**同单才推进**——
        // 此前未验证即以票身份推进外来单的成交量（同账户同股他单的 fill
        // 静默吃掉本票执行腿余量）。身份不符=外来同键单的成交（驱动器
        // 意图路由/测试注入的合法形态——ticket 只承载本单事实）：跳过
        // 不误挂（与 release 的身份关联语义一致；原"显式失败"形态会
        // 杀死合法外来单的拍——sol7th_foreign 红证实测）。
        if order_id_of(&fill.order) != order_id {
            self.non_plan_orders.insert(order_id_of(&fill.order).0);
            return Ok(());
        }
        let remaining = {
            let Some(plan) = self.plan_book.active_investor_plan(account, &code) else {
                return Ok(());
            };
            let Some(remaining) = plan
                .active_child_remaining_qty()
                .or_else(|| plan.execution().map(|leg| leg.child_qty()))
            else {
                // 计划在受理后、成交前被撤销/暂停清空了执行腿，按脱钩单安全跳过。
                self.non_plan_orders.insert(order_id.0);
                return Ok(());
            };
            remaining
        };
        let pushed = self
            .plan_book
            .record_child_fill(account, &code, fill.side, order_id, fill.qty, day)
            .unwrap_or_else(|error| {
                panic!("组 {group} 计划成交推进失败 {account:?} {code:?}: {error}")
            });
        if !pushed {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {group} 成交事实未被计划消费：account={account:?}, code={code:?}, order={order_id:?}, remaining={remaining}"
                ),
            });
        }
        // Sol 二审修复集 2：票的实时余量随 fill 推进（组读面三面统一）；
        // Sol 四审修复 1：买腿同步累计 desk 实际扣减。余量下穿/扣减溢出
        // =票/簿推进失同步，显式失败（铁律二）。
        {
            let prev_ticket = ticket.clone();
            ticket.remaining = ticket.remaining.checked_sub(fill.qty).unwrap_or_else(|| {
                panic!(
                    "组 {group} 在途票余量下穿：account={account:?}, code={code:?}, remaining={}, fill_qty={}",
                    ticket.remaining, fill.qty
                )
            });
            let gross = crate::money::Money::from_cents(fill.price)
                .mul_shares(fill.qty)
                .unwrap_or_else(|error| panic!("组 {group} 在途票成交额溢出：{error:?}"))
                .cents();
            // Sol 四审修复 1：desk 实际扣减累计（买腿 buyer_charge=成交额
            // +边际佣金+过户费；卖腿收方不占 purse——StampTax 由净得扣）。
            if matches!(fill.side, Side::Buy) {
                let charge = gross
                    .checked_add(fill.commission)
                    .and_then(|v| v.checked_add(fill.transfer_fee))
                    .unwrap_or_else(|| {
                        panic!(
                            "组 {group} 在途票 desk 扣减溢出：account={account:?}, code={code:?}"
                        )
                    });
                ticket.charged_cents = ticket
                    .charged_cents
                    .checked_add(charge)
                    .unwrap_or_else(|| {
                        panic!("组 {group} 在途票 desk 扣减累计溢出：account={account:?}, code={code:?}")
                    });
            }
            self.push_undo(GroupUndo::ChildInFlight {
                account,
                code,
                prev: Some(prev_ticket),
            });
            self.child_in_flight.insert((account, code), ticket.clone());
        }
        // 在途卖余量镜像已上移至 apply_staging 统一 fill 段（Sol 五审：
        // 外部/retail 卖单同口径——票域减法会造成外部单双计/漏计）。
        // 部分成交推进（票保留）或全成清除（下一轮可再报价）。
        if fill.qty >= remaining && self.child_in_flight.remove(&(account, code)).is_some() {
            self.push_undo(GroupUndo::ChildInFlight {
                account,
                code,
                prev: Some(ticket),
            });
        }
        Ok(())
    }

    /// D3b 件 1：计划完成后的个人记忆裁剪（session 版语义的组内等价——
    /// 保护集外的 watchlist/price_memory 按 MAX_UNHELD_WATCHLIST_STOCKS
    /// 驱逐；Personal undo 可逆）。
    fn prune_personal_memory_after_completion(&mut self, local: LocalIdx) {
        let Some(&account) = self.root_projection.as_ref().and_then(|projection| {
            projection
                .account_ids
                .get(self.roster_offset + local as usize)
        }) else {
            return;
        };
        let Some(mut snap) = self.belief_states.get(local as usize).cloned().flatten() else {
            return;
        };
        // 保护集：在手∪在途卖（session positions 键面等价——旧管线清仓
        // 删条目后售出股不在保护集；在途卖单期间条目保留=保护）∪活跃
        // 计划股。**不含**曾持有（ever_held 是组侧观察面位——清仓后
        // session 条目已删，误入保护集会使售出股永不被裁剪）。
        let mut protected: std::collections::BTreeSet<crate::StockId> = self.accounts
            [local as usize]
            .shares
            .iter()
            .enumerate()
            .filter(|(idx, &qty)| {
                qty > 0 || self.accounts[local as usize].pending_sell_qty[*idx] > 0
            })
            .map(|(idx, _)| crate::StockId(idx as u32))
            .collect();
        protected.extend(self.plan_book.active_investor_codes(account).copied());
        // 与 session 相同的裁剪原语（共享类型 pub 方法）。
        snap.watchlist.prune(&protected);
        snap.price_memory.prune(&protected);
        // 写回+undo（Personal 快照可逆）。
        let prev = self
            .belief_states
            .get(local as usize)
            .cloned()
            .flatten()
            .expect("上方已核在位");
        self.push_undo(GroupUndo::Personal {
            local,
            prev: Box::new(prev),
        });
        if let Some(slot) = self.belief_states.get_mut(local as usize) {
            *slot = Some(snap);
        }
    }

    /// Sol 整改受理通道：受理事实的票身份登记（Accepted lifecycle 下行
    /// ——OrderRef 合成+挂出量 adopt；fill 首见时票已有身份直接推进）。
    fn adopt_child_on_accepted(
        &mut self,
        stock: StockIdx,
        local: LocalIdx,
        order_serial: u64,
    ) -> Result<(), RuntimeError> {
        if self.company_child_at(local, stock) {
            return Ok(());
        }
        let Some(&account) = self.root_projection.as_ref().and_then(|projection| {
            projection
                .account_ids
                .get(self.roster_offset + local as usize)
        }) else {
            return Ok(());
        };
        let code = crate::StockId(u32::from(stock));
        if self.non_plan_orders.contains(&order_serial) {
            return Ok(());
        }
        let Some(mut ticket) = self.child_in_flight.get(&(account, code)).cloned() else {
            self.non_plan_orders.insert(order_serial);
            return Ok(());
        };
        if ticket.order_id.is_some() {
            if ticket.order_id != Some(crate::OrderId(order_serial)) {
                self.non_plan_orders.insert(order_serial);
            }
            return Ok(());
        }
        let side = ticket.side;
        let qty = ticket.qty;
        // Sol 六审收官复核阻断 2：desk 侧 lifecycle/facts 的 order_serial
        // 已是 wire 编码 id（(stock<<32)|serial）——不再二次合成。
        let order_id = crate::OrderId(order_serial);
        let day = self
            .stock_trading_day(code)?
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: "closed 证券收到子单生命周期".to_owned(),
            })?;
        self.save_plan_book_undo();
        let adopted = self
            .plan_book
            .record_child_submitted(account, &code, side, order_id, qty, day)
            .unwrap_or_else(|error| panic!("组内受理身份登记失败 {account:?} {code:?}: {error}"));
        if !adopted {
            // 计划已无执行腿或方向已变化，不绑定至计划且登记为非计划单。
            self.non_plan_orders.insert(order_serial);
            return Ok(());
        }
        ticket.order_id = Some(order_id);
        self.push_undo(GroupUndo::ChildInFlight {
            account,
            code,
            prev: Some(ChildTicket {
                qty,
                side,
                price: ticket.price,
                order_id: None,
                remaining: ticket.remaining,
                charged_cents: ticket.charged_cents,
                repurchase: ticket.repurchase.clone(),
            }),
        });
        self.child_in_flight.insert((account, code), ticket);
        Ok(())
    }

    /// Sol 整改 2：子单终结（Closed 实体——到期、日终清簿、撤销与
    /// 失败释放的统一信号）。已受理（有身份）→record_child_released；
    /// 未受理→票清除（执行腿留待下次挂出覆盖——install 对 order=None
    /// 可重入）。Sol 二审修复集 3：按订单身份关联释放——终结单号与票
    /// 已受理身份不符时**不释放**（同账户同股他单的终结不得放错票；
    /// 资源实体/在途计数照常落账）。
    fn release_child_ticket(
        &mut self,
        stock: StockIdx,
        local: LocalIdx,
        order_serial: u64,
    ) -> Result<(), RuntimeError> {
        self.non_plan_orders.remove(&order_serial);
        if self.company_child_at(local, stock) {
            return Ok(());
        }
        let Some(&account) = self.root_projection.as_ref().and_then(|projection| {
            projection
                .account_ids
                .get(self.roster_offset + local as usize)
        }) else {
            return Ok(());
        };
        let code = crate::StockId(u32::from(stock));
        if let Some(known) = self
            .child_in_flight
            .get(&(account, code))
            .and_then(|ticket| ticket.order_id)
        {
            if known != crate::OrderId(order_serial) {
                // 终结的是他单（票不归属本单）——保留本票，仅落资源实体。
                return Ok(());
            }
        }
        let Some(ticket) = self.child_in_flight.remove(&(account, code)) else {
            return Ok(());
        };
        self.push_undo(GroupUndo::ChildInFlight {
            account,
            code,
            prev: Some(ticket.clone()),
        });
        // 在途卖余量镜像改由 RefundedShares 实体驱动（apply_staging 统一
        // 段——Sol 五审：票域减法与实体退款双计）。
        if let Some(order_id) = ticket.order_id {
            let day =
                self.stock_trading_day(code)?
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: "closed 证券收到子单生命周期".to_owned(),
                    })?;
            self.save_plan_book_undo();
            // 日终清簿的子单释放=错过日终的补账（revision.rs 守卫注释
            // 的豁免面——horizon 外仍须可达）。
            let released = self
                .plan_book
                .record_child_released(account, &code, order_id, day, true)
                .unwrap_or_else(|error| panic!("组内子单释放失败 {account:?} {code:?}: {error}"));
            if !released {
                // 迟到 Closed 的合法面：多轮推进后计划 active_child 可能
                // 已换新单（旧票身份不再匹配——非漂移；无害跳过）。
                return Ok(());
            }
        }
        Ok(())
    }

    /// 清仓成本基清零（即时相批尾——F2 delta 族）：期末 touched 槽位的
    /// 终态维护。成本基清零：shares==0 且**该股无在途挂单**——
    /// invested/recovered 归零。foreign_active 守卫（复核发现 2 收口）：
    /// 跨轮余量退款（轮 N 卖单全成 shares=0，轮 N+1 RefundedShares 回升）
    /// 不得永久丢失成本基——在途未终结即不清零，退款落账（shares 回升）
    /// 后自然跳过。登记残余边界：同 tick 卖光+同股新买单在途推迟清零，
    /// 买单 Closed 时 shares>0（成交）则旧值残留（session 语义=删条目后
    /// 新建零基）——罕见形态，D3a-3 注入路由统一时一并收口。
    /// 曾持有翻转（F4 序敏感）已移延迟相批尾重放（replay_deferred_batch）。
    fn clear_flat_cost_basis(&mut self, touched: &[(LocalIdx, StockIdx)]) {
        for &(local, stock) in touched {
            let s = stock as usize;
            let acct = std::sync::Arc::make_mut(&mut self.accounts[local as usize]);
            if acct.shares[s] == 0
                && acct.foreign_active[s] == 0
                && (acct.invested_cents[s] != 0 || acct.recovered_cents[s] != 0)
            {
                let (d_invested, d_recovered) = (acct.invested_cents[s], acct.recovered_cents[s]);
                acct.invested_cents[s] = 0;
                acct.recovered_cents[s] = 0;
                self.push_undo(GroupUndo::CostBasis {
                    local,
                    stock,
                    d_invested: -d_invested,
                    d_recovered: -d_recovered,
                });
            }
        }
    }

    /// 落账单条实体（记逆操作）。eager 分域：资源域（F1/F2/F3 delta 族）
    /// 即时落账；序敏感域延迟——Closed 的票释放（F6）与 RefundedShares
    /// 的曾持有复位（F4）按原 entities 序追加进 `deferred.actions`。
    fn apply_entity(
        &mut self,
        stock: StockIdx,
        e: Entity,
        deferred: &mut DeferredBatch,
    ) -> Result<(), RuntimeError> {
        let group = self.group;
        match e {
            Entity::CashProceeds { local, amount } => {
                let acct = self.acct_mut(local)?;
                acct.cash = acct.cash.checked_add(amount).ok_or_else(|| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} 现金落账溢出：local={local}, amount={amount}"),
                    }
                })?;
                self.push_undo(GroupUndo::Cash {
                    local,
                    delta: amount,
                });
            }
            Entity::CashRefund { local, amount } => {
                // 买单 purse 余额退款：现金入账 + 在途买占用同步减
                //（Sol 五审：实体驱动——全额终结后占用归零；卖腿现金走
                // CashProceeds）。
                let acct = self.acct_mut(local)?;
                acct.cash = acct.cash.checked_add(amount).ok_or_else(|| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} 现金落账溢出：local={local}, amount={amount}"),
                    }
                })?;
                acct.buy_purse_held_cents -= amount;
                self.push_undo(GroupUndo::Cash {
                    local,
                    delta: amount,
                });
                self.push_undo(GroupUndo::BuyPurseHeld {
                    local,
                    delta: -amount,
                });
            }
            Entity::BoughtShares { local, qty } => {
                // T+1：当日买入冻结，日界解冻（下一交易日可卖）。
                let acct = self.acct_mut(local)?;
                let slot = &mut acct.shares[stock as usize];
                *slot = slot
                    .checked_add(qty)
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {group} 持仓落账溢出：local={local}, stock={stock}, qty={qty}"
                        ),
                    })?;
                acct.frozen_today[stock as usize] += qty;
                self.push_undo(GroupUndo::Shares {
                    local,
                    stock,
                    delta: i128::from(qty),
                });
                self.push_undo(GroupUndo::Frozen {
                    local,
                    stock,
                    delta: i128::from(qty),
                });
            }
            Entity::RefundedShares { local, qty } => {
                // 卖单余股回流：恢复可卖（不新增冻结）；曾持有位复位
                // （再次实际持有——session 条目 qty>0）。Sol 五审：在途卖
                // 余量镜像同步减（退款量=未成交余量——实体驱动，票/外部
                // 单统一）。
                {
                    let acct = self.acct_mut(local)?;
                    let before = acct.pending_sell_qty[stock as usize];
                    let after = before.saturating_sub(qty);
                    acct.pending_sell_qty[stock as usize] = after;
                    if before != after {
                        self.push_undo(GroupUndo::PendingSell {
                            local,
                            stock: stock as StockIdx,
                            delta: -i128::from(before - after),
                        });
                    }
                }
                let acct = self.acct_mut(local)?;
                let slot = &mut acct.shares[stock as usize];
                *slot = slot
                    .checked_add(qty)
                    .ok_or_else(|| RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {group} 持仓落账溢出：local={local}, stock={stock}, qty={qty}"
                        ),
                    })?;
                if qty > 0 {
                    // F4 序敏感（曾持有复位）——延迟相按原 entities 序重放
                    //（replay_deferred_batch 的 EverReset：读当前值翻转，
                    // 即时相不写 ever_held，读值时点等价原批内判定）。
                    deferred.actions.push(DeferredAction::EverReset { local });
                }
                self.push_undo(GroupUndo::Shares {
                    local,
                    stock,
                    delta: i128::from(qty),
                });
            }
            Entity::Closed {
                local,
                order_serial,
            } => {
                // Sol 整改 2：子单终结信号（撤销/到期/日终清簿——组侧
                // 在途票与执行腿释放；order_serial=订单身份关联，二审修复 3）。
                // 票域（F6）延迟重放——原批内位置由 actions 追加序保持；
                // F3 在途计数减（delta 族）即时。跨族序变化无害（票据与
                // 计数器互不相写）。
                deferred.actions.push(DeferredAction::TicketRelease {
                    local,
                    order_serial,
                });
                let acct = self.acct_mut(local)?;
                let slot = &mut acct.foreign_active[stock as usize];
                if *slot == 0 {
                    // 旧簿接管与读档挂单已在 World 构造时登记。无匹配计数的
                    // 终结回报沿用既有跳过计数，不得借此扣减其他标的的工作单。
                    self.skipped_orders += 1;
                    return Ok(());
                }
                *slot -= 1;
                self.push_undo(GroupUndo::ForeignActive {
                    local,
                    stock,
                    delta: -1,
                });
            }
        }
        Ok(())
    }

    /// 处理 `Start{tick}`：收到 `Start(N)` 即证明 tick N−1 已收敛——落账 staging →
    /// 转正（清可逆日志、`committed_tick = N−1`）→ 本轮决策。
    fn handle_start(
        &mut self,
        tick: u64,
        desk_txs: &[Sender<super::protocol::DeskMsg>],
        up_tx: &CoordinatorSender<UpMsg>,
    ) -> Result<(), RuntimeError> {
        if tick != self.cur_tick + 1 {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} Start 错序：tick={tick}, 上一执行 tick={}",
                    self.group, self.cur_tick
                ),
            });
        }
        // Q2 Seal 后防御核对（协调者守卫 2，eager 分域版）：SealAck 后
        // 延迟载荷必须恒空且无基线外 undo 记录——非空=锁步破坏（批次
        // 绕过 Seal 到达或 Seal drain 缺漏），显式失败上报不静默落账。
        // 两条覆盖面：①staging_deferred 非空=Seal 后批次到达（有延迟
        // 项的形态）；②undo.len() 超 SealAck 基线=Seal 后纯即时批次
        // （无延迟项的形态——即时相已应用，日志越界即证据）。
        if !self.staging_deferred.is_empty() {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} Start 时延迟载荷非空（{} 批）——Seal 落账后 Start 不应再有残余批次（锁步破坏，显式上报）",
                    self.group,
                    self.staging_deferred.len()
                ),
            });
        }
        if self.batches_after_seal > 0 {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} Start 时发现 Seal 后到达的实体批次（{} 批）——锁步破坏（合法例外只有日结 Drain 序列，显式上报）",
                    self.group,
                    self.batches_after_seal
                ),
            });
        }
        // D3a-2：日 K 标量随 snapshot 即读即用；测试分钟覆盖仅在 Start
        // 防御检查通过后捕获 Arc 句柄。mid-tick 替换覆盖槽不改变本轮值，
        // 下一次 Start 才重新捕获。
        #[cfg(test)]
        if let Some(snapshot) = &self.snapshot {
            for (stock_idx, inputs) in self.observation_inputs.iter_mut().enumerate() {
                if snapshot.stocks.get(stock_idx).is_some() {
                    inputs.minute_override =
                        self.observation_overrides.get(&(stock_idx as u16)).cloned();
                }
            }
        }
        // 防御核对保留（恒空批次过 verify——历史接口兼容；上一 tick 的
        // 尾巴已由 Seal 落账）。eager 分域后延迟相已在 Seal 消费——此处
        // 恒空，防御性调用保持（apply_deferred 幂等）。
        self.apply_deferred()?;
        // 转正点：丢弃上一 tick 可逆日志；committed 推进到 N−1（旧 cur_tick）。
        self.undo.clear();
        self.account_dirty_set.clear();
        self.seal_acked_len = None;
        self.batches_after_seal = 0;
        // P2-1a：dirty 掩码随新 tick 清（上一 tick 的 dirty 已在安装期
        // 上行消费；新 tick 的演进面重新标记）。
        self.belief_dirty.iter_mut().for_each(|f| *f = false);
        self.attention_evolved.clear();
        self.plan_undo_saved = false;
        // Sol 二审修复集 4：Start 间窗口收到的 ForceDue 在此应用——效果
        // 归本 tick 日志域（Abort 冲回强制前值、指令失效需重发）。
        // push_undo 封装（&mut self）与 decision 借用互斥——undo 条目
        // 先攒后入（同拍序不变）。
        let mut force_due_undo: Vec<GroupUndo> = Vec::new();
        let mut force_due_evolved: Vec<LocalIdx> = Vec::new();
        for (local, target, ensure_observe) in std::mem::take(&mut self.pending_force_due) {
            if let Some((profiles, _)) = &mut self.decision {
                if let Some(p) = profiles.get_mut(local as usize) {
                    if p.next_due > target {
                        force_due_undo.push(GroupUndo::NextDue {
                            local,
                            prev: p.next_due,
                        });
                        p.next_due = target;
                        // ⑤a：改排即 dirty 项——push 新值（延迟删除）。
                        self.due_heap.push(std::cmp::Reverse((target, local)));
                        // P2-3e：ForceDue 改排=演进位（稀疏上行须携带）。
                        force_due_evolved.push(local);
                    }
                    // D5 #2：强制观察登记（evaluate 门绕行——仍续流）。
                    if ensure_observe {
                        p.attention_base = 1.0;
                    }
                }
            }
        }
        for entry in force_due_undo {
            self.push_undo(entry);
        }
        self.attention_evolved.extend(force_due_evolved);
        self.committed_tick = self.cur_tick;
        self.cur_tick = tick;
        self.cur_round = 0;
        // D5 #4 retail 链：trace 瞬态语义（旧管线每 tick 入口清——
        // 本 tick 生产写入存活到提交，无新产出 tick 返回后读数为空）。
        self.retail_traces.clear();
        // T+1 日界解冻移至 DayEnd 相位（F §6.2，批 5）：Start 不再承担。
        self.committed_hash = (0xcbf2_9ce4_8422_2325u64 ^ tick).wrapping_mul(0x100000001b3);
        self.run_round(tick, 0, desk_txs, up_tx)
    }

    fn rollback_day_end(&mut self, tick: u64) -> Result<(), RuntimeError> {
        if tick != self.cur_tick {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} 日结撤销 tick 错配：{tick} != {}",
                    self.group, self.cur_tick
                ),
            });
        }
        // Seal 前日志已经发布；Drain 即时增量必须保留在独立撤销范围内。
        if let Some(baseline) = self.seal_acked_len {
            self.undo.drain(..baseline);
            self.committed_tick = self.cur_tick;
        } else if self.committed_tick != self.cur_tick {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {} 日结撤销缺少 Seal 或日结隔离基线", self.group),
            });
        }
        self.rollback();
        Ok(())
    }

    /// 先验证完整日历与计划迁移，再触碰 undo、账户或权益。
    fn prepare_day_end_calendar(
        &self,
        directive: &DayEndDirective,
    ) -> Result<
        (
            crate::session::exchange_calendar_model::CalendarClockProjection,
            std::collections::BTreeSet<crate::StockId>,
        ),
        RuntimeError,
    > {
        use super::protocol::DayEndCalendar;
        use crate::session::exchange_calendar_model::{SessionTickLayout, SharedDayProgress};
        let fail = |detail: String| RuntimeError::ProtocolInvariant { detail };
        let (owner, bindings) = self
            .calendar_owner
            .as_ref()
            .ok_or_else(|| fail(format!("组 {} DayEnd 缺少绑定 Calendar owner", self.group)))?;
        let day = directive.calendar.day();
        day.validate_for(owner, bindings, directive.civil_date)
            .map_err(|error| fail(error.to_string()))?;
        let layout = SessionTickLayout {
            ticks_per_day: self.ticks_per_day,
            auction_ticks: self.auction_ticks,
            closing_auction_ticks: self.closing_auction_ticks,
        };
        if directive.tick == 0 || self.ticks_per_day == 0 {
            return Err(fail("DayEnd 缺少真实已提交 tick 或布局无效".to_owned()));
        }
        if u64::from(directive.day) != day.day_model().shared_sessions_before_date() {
            return Err(fail("DayEnd 共享 day 与当前 Calendar 不一致".to_owned()));
        }
        let sessions = u64::from(directive.day)
            .checked_add(1)
            .ok_or_else(|| fail("DayEnd 共享 day 溢出".to_owned()))?;
        let input = crate::session::calendar_clock_input_with_day_start(
            day,
            layout,
            directive.tick,
            Some(directive.tick),
            sessions,
        )
        .map_err(|error| fail(error.to_string()))?;
        let projection =
            crate::session::exchange_calendar_model::calendar_clock_projection_with_day_start(
                day.day_model(),
                layout,
                input,
                Some(directive.tick),
            )
            .map_err(|error| fail(error.to_string()))?;

        if let DayEndCalendar::MarketTick(calendar) = &directive.calendar {
            calendar
                .validate_for(
                    owner,
                    bindings,
                    directive.civil_date,
                    layout,
                    calendar.before_input(),
                )
                .map_err(|error| fail(error.to_string()))?;
            let snapshot = self
                .snapshot
                .as_ref()
                .ok_or_else(|| fail("市场 DayEnd 缺少真实 Start snapshot".to_owned()))?;
            if !Arc::ptr_eq(calendar, &snapshot.calendar)
                || snapshot.tick != directive.tick
                || snapshot.civil_date != directive.civil_date
                || calendar.after_input().tick != directive.tick
                || !matches!(
                    calendar.after_input().progress,
                    SharedDayProgress::TradingCompleted
                )
            {
                return Err(fail(
                    "市场 DayEnd 必须使用本组已完成原始 TickArc".to_owned(),
                ));
            }
        }
        let mut open = std::collections::BTreeSet::new();
        for (stock, _) in bindings {
            if projection
                .stock(*stock)
                .map_err(|error| fail(error.to_string()))?
                .date_session_ordinal()
                .is_some()
            {
                open.insert(*stock);
            }
        }
        self.plan_book
            .validate_end_trading_day_for_stocks(|stock| {
                projection
                    .stock(stock)
                    .map(|clock| clock.date_session_ordinal())
                    .map_err(|error| crate::plans::PlanError::SaveInconsistent {
                        detail: error.to_string(),
                    })
            })
            .map_err(|error| fail(format!("组 {} 日终计划迁移失败：{error}", self.group)))?;
        Ok((projection, open))
    }

    /// 日结相位（F §6.2 步骤 2/3）：Drain 回流落账 → T+1 解冻 → AdminBatch
    /// 权益落账——全部进可逆日志（日结校验失败 ⇒ Abort 整体冲回上一交易日
    /// 收敛态）；成功则由下一 `Start` 隐式转正（可逆日志退役=窗口关闭）。
    fn handle_day_end(&mut self, directive: &DayEndDirective) -> Result<(), RuntimeError> {
        if directive.tick != self.cur_tick {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} DayEnd tick 错配：{} != {}",
                    self.group, directive.tick, self.cur_tick
                ),
            });
        }
        let (projection, open_stocks) = self.prepare_day_end_calendar(directive)?;
        // ⓪ 隐式转正上一 tick（日终 tick 已收敛——DayEnd 只在收束后发生）：
        // 隔离日结可逆日志，Abort 只冲回日结变更（回到上一交易日收敛态）。
        // Sol 二审修复集 4：快照标志随日志一并复位——此前保留 true 时，
        // 日结相位的簿变更（Drain Closed→release_child_ticket）不再保存
        // 新快照，Abort 恢复在途票但不恢复执行腿（票/簿分裂）。
        // eager 分域：日结 Drain 批次在 DayEnd 消息**前**到达（FIFO——
        // desk 回流直发组通道），即时相已应用并 push 了 F1/F2/F3 记录；
        // 隐式转正只退役上一 tick 记录（前段 drain），保留 Seal 后追加的
        // Drain 即时记录（日结 Abort 仍可冲回——回到 Drain 前的上一交易
        // 日收敛态）。无基线（未经 Seal 的异常路径）退化为整清（原状）。
        if let Some(baseline) = self.seal_acked_len {
            let kept = self.undo.len().saturating_sub(baseline);
            self.undo.drain(..baseline);
            debug_assert_eq!(self.undo.len(), kept);
        } else {
            self.undo.clear();
        }
        self.seal_acked_len = None;
        self.batches_after_seal = 0;
        self.account_dirty_set.clear();
        // P2-1a：日结转正同步清 dirty（日结后安装期消费的是日结相位
        // 的标记——留待下一 Start 前的正常安装轮完成）。
        self.belief_dirty.iter_mut().for_each(|f| *f = false);
        self.attention_evolved.clear();
        self.plan_undo_saved = false;
        self.non_plan_orders.clear();
        self.committed_tick = self.cur_tick;
        // ① Drain 回流落账（清空在途——即时相已在到达时应用，此处
        // 补延迟相 F4/F5/F6 重放；与原 apply_staging 全族落账等价）。
        self.apply_deferred()?;
        if !self.retail_orders.is_empty() {
            self.flush_retail_fills(crate::experience::ExperienceMoment {
                civil_date: directive.civil_date,
                market_minute: projection.completed_shared_minute_count(),
                trading_day: u64::from(directive.day),
            })?;
        }
        // ② T+1 日界解冻（当日买入进入可卖）。
        for local in 0..self.accounts.len() as LocalIdx {
            let frozen = self.accounts[local as usize].frozen_today.clone();
            for (stock, &f) in frozen.iter().enumerate() {
                if f > 0 && open_stocks.contains(&crate::StockId(stock as u32)) {
                    std::sync::Arc::make_mut(&mut self.accounts[local as usize]).frozen_today
                        [stock] = 0;
                    self.push_undo(GroupUndo::Frozen {
                        local,
                        stock: stock as StockIdx,
                        delta: -i128::from(f),
                    });
                }
            }
        }
        // ③ AdminBatch 权益落账（可逆）。
        for right in &directive.rights {
            self.apply_right(*right)?;
        }
        // 组内 PlanBook 是权威；session 镜像的日终迁移不能替代此处扫尾。
        // Drain 已释放子单，最后有效日结束时终止计划，其余计划跨日保留。
        self.save_plan_book_undo();
        self.plan_book
            .end_trading_day_for_stocks(|stock| {
                projection
                    .stock(stock)
                    .map(|clock| clock.date_session_ordinal())
                    .map_err(|error| crate::plans::PlanError::SaveInconsistent {
                        detail: error.to_string(),
                    })
            })
            .map_err(|error| RuntimeError::ProtocolInvariant {
                detail: format!("组 {} 日终计划迁移失败：{error}", self.group),
            })?;
        Ok(())
    }

    /// 单条权益落账（记逆操作）。
    fn apply_right(&mut self, right: AdminRight) -> Result<(), RuntimeError> {
        let group = self.group;
        match right {
            AdminRight::CashDividend {
                local,
                stock,
                amount,
            } => {
                let acct = self.acct_mut(local)?;
                acct.cash = acct.cash.checked_add(amount).ok_or_else(|| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("股利入账溢出：local={local}, stock={stock}"),
                    }
                })?;
                self.push_undo(GroupUndo::Cash {
                    local,
                    delta: amount,
                });
            }
            AdminRight::ShareSplit {
                local,
                stock,
                bonus_qty,
            } => {
                let acct = self.acct_mut(local)?;
                let slot = &mut acct.shares[stock as usize];
                *slot =
                    slot.checked_add(bonus_qty)
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!("送转股溢出：local={local}, stock={stock}"),
                        })?;
                self.push_undo(GroupUndo::Shares {
                    local,
                    stock,
                    delta: i128::from(bonus_qty),
                });
            }
            AdminRight::WithholdingTax {
                local,
                stock,
                amount,
            } => {
                let acct = self.acct_mut(local)?;
                if acct.cash < amount {
                    return Err(RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {group} 扣税现金不足：local={local}, stock={stock}, cash={}, tax={amount}",
                            acct.cash
                        ),
                    });
                }
                acct.cash -= amount;
                self.push_undo(GroupUndo::Cash {
                    local,
                    delta: -amount,
                });
            }
        }
        Ok(())
    }

    /// 处理 `Continue{tick, round}`：落账本轮实体（进可逆日志，不转正）→ 续行决策。
    fn handle_continue(
        &mut self,
        tick: u64,
        round: u32,
        desk_txs: &[Sender<super::protocol::DeskMsg>],
        up_tx: &CoordinatorSender<UpMsg>,
    ) -> Result<(), RuntimeError> {
        if tick != self.cur_tick || round != self.cur_round + 1 {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!(
                    "组 {} Continue 错序：tick={tick}, round={round}, 当前=({}, {})",
                    self.group, self.cur_tick, self.cur_round
                ),
            });
        }
        // 上一轮实体批次延迟相落账（即时相已随 Batch 到达应用；此处重放
        // F4/F5/F6——续行决策可见推进后的计划簿/票，与原 apply_staging
        // 消费点语义一致）。
        self.apply_deferred()?;
        self.cur_round = round;
        self.run_round(tick, round, desk_txs, up_tx)
    }

    /// D5 #4 retail 链：零售位决策一轮（旧管线 A 类账户任务的组内化——
    /// 观察（belief entry/watchlist/information/经验反馈）+ behavior 决策
    /// （decide_retail_position_with_experience+个人分析应用）+ trace 收集
    /// + 经验行演进）。决策流=npc_seed_base 同式派生（与旧管线 A 类一致）；
    ///   个人态六件+经验行入可逆日志后写回组权威。
    ///
    /// P2-3a：`chain`/`behavior` 为本轮共享公共观察（调用方 run_round 每
    /// 轮构造一次——纯 snapshot 函数，与旧管线 T1"捕获一次共享只读"同式；
    /// 此前每位各自 build_chain_observation+等权聚合+paths 克隆，是组线程
    /// 拷贝放大主源）。等价论证同 P1-B：同轮各 NPC 的输入逐位相同。
    #[allow(clippy::too_many_arguments)]
    fn run_retail_decision(
        &mut self,
        local: LocalIdx,
        tick: u64,
        snapshot: &super::protocol::TickSnapshot,
        market: &crate::strategy::MarketView,
        chain: &crate::session::DecisionChainObservation,
        behavior: &crate::behavior::BehaviorMarketObservation,
        information_anchors: &std::collections::BTreeMap<
            crate::StockId,
            crate::observation::information_clock::InformationTradingAnchor,
        >,
    ) -> Result<RetailSubmission, RuntimeError> {
        let group = self.group;
        let company_facts = Arc::clone(self.current_company_facts()?);
        let projection = match self.root_projection.clone() {
            Some(p) => p,
            None => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} retail 位 {local} 决策缺投影（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        // P2-3d：槽 take 化——原「输入 clone + 决策尾 undo clone」双深拷贝
        // 归一（journal 先记拍前值再消费；错误/panic 路径 Abort 重放
        // GroupUndo::Personal 无条件恢复 Some(prev)，槽空窗仅函数内——
        // 组线程单线程，run_round 期无并发读面）。journal 相对序不变
        //（本函数此前唯一 undo 条目=Personal，前后无其他条目交错）。
        let mut snap = match self
            .belief_states
            .get_mut(local as usize)
            .and_then(Option::take)
        {
            Some(s) => {
                self.push_undo(GroupUndo::Personal {
                    local,
                    prev: Box::new(s.clone()),
                });
                s
            }
            None => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} retail 位 {local} 决策缺个人态（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        let Some(&account) = projection
            .account_ids
            .get(self.roster_offset + local as usize)
        else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 无名册 AccountId"),
            });
        };
        let Some((profiles, _)) = &self.decision else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 缺决策档案"),
            });
        };
        let profile = &profiles[local as usize];
        #[cfg(feature = "simulation-diagnostics")]
        if profile.strategy.kind != crate::AccountKind::Retail || snapshot.tick != tick {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("Retail 观察来源 kind/tick 错配：account={account:?} kind={:?} snapshot={} tick={tick}", profile.strategy.kind, snapshot.tick),
            });
        }
        let Some(retail_style) = profile.retail_style else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail 位 {local} 缺零售风格投影"),
            });
        };
        // P2-3d：经验行自 snap 取走（journal 已持拍前副本——无需 clone）。
        let mut experience =
            snap.retail_experience
                .take()
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} retail 位 {local} 缺经验行投影"),
                })?;
        // 组账户 → 零售分析 ctx：持仓数量含在手和在途卖，退出经历保存在 experience。
        let acct = &self.accounts[local as usize];
        let mut positions: std::collections::BTreeMap<crate::StockId, crate::Position> =
            std::collections::BTreeMap::new();
        for idx in 0..acct.shares.len() {
            let qty = account_held_qty(acct, idx);
            let invested = acct.invested_cents.get(idx).copied().unwrap_or(0);
            let recovered = acct.recovered_cents.get(idx).copied().unwrap_or(0);
            if qty > 0 {
                positions.insert(
                    crate::StockId(idx as u32),
                    crate::Position::from_restored_parts(
                        qty,
                        acct.frozen_today.get(idx).copied().unwrap_or(0),
                        invested,
                        recovered,
                    ),
                );
            }
        }
        let held: std::collections::BTreeSet<crate::StockId> = positions.keys().copied().collect();
        let minute = snapshot
            .calendar
            .before_projection()
            .completed_shared_minute_count();
        let day = snapshot
            .calendar
            .before_projection()
            .completed_shared_session_count();
        let retail = crate::session::RetailStrategyInstance {
            data: profile.strategy.clone(),
            style: retail_style,
        };
        let ctx = crate::session::RetailAnalysisCtx {
            account,
            held: held.clone(),
            cash: crate::Money::from_cents(cash_with_pending_at(acct)),
            positions,
            minute,
            day,
            information_anchors,
            civil_date: snapshot.civil_date,
            seed: projection.session_seed,
            tick,
            library: &self.library,
            company_facts: &company_facts,
            retail,
        };
        // 观察（core——session 版同核）：belief entry/watchlist/information
        // 演进+候选评估。P2-3a：公共观察=本轮共享（调用方一次构造）。
        let observation = chain;
        // 经验行 capture 演进（旧管线 decision_snapshot_capture 的
        // capture_from_row 等价——equity 观测/持仓 dated 演进/首建；
        // 观察 core 与决策消费演进后的行）。
        {
            let moment = crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                market_minute: minute,
                trading_day: day,
            };
            let mut equity = ctx.cash;
            for (code, position) in &ctx.positions {
                if position.qty() == 0 {
                    continue;
                }
                let Some(stock) = observation.market.stocks.get(code) else {
                    continue;
                };
                let market_value = stock.last_price.mul_shares(position.qty()).map_err(|e| {
                    RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 市值计算失败：{e}"),
                    }
                })?;
                equity = equity
                    .add(market_value)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 权益聚合失败：{e}"),
                    })?;
                let cost_price = position.cost_price().filter(|p| p.cents() > 0);
                if !experience.feedback.stocks.contains_key(code) {
                    experience
                        .initialize_holding_dated(code, cost_price, stock.last_price, moment)
                        .map_err(|e| RuntimeError::ProtocolInvariant {
                            detail: format!("组 {group} retail {account:?} 首建经验失败：{e}"),
                        })?;
                }
                experience
                    .observe_position_dated(code, stock.last_price, moment)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 持仓经验失败：{e}"),
                    })?;
            }
            if equity.cents() > 0 {
                experience
                    .observe_equity(equity)
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} retail {account:?} 权益经验失败：{e}"),
                    })?;
            }
        }
        // P2-3a：等权市场聚合为公共量——本轮共享（原每位各聚合一次）。
        let thirty_minute_market = behavior.thirty_minute_market;
        // P2-3d：六件自 snap 取走（journal 已持拍前副本——构建零 clone）。
        let mut personal = crate::session::PlanPersonalState {
            attention: snap.attention,
            watchlist: snap.watchlist,
            price_memory: snap.price_memory,
            history_reads: snap.history_reads,
            information: snap.information,
            belief: snap.belief,
        };
        let is_opening = snapshot.calendar.phase_before() == crate::TradingPhase::CallAuction;
        let mut drivers = std::collections::BTreeMap::new();
        let (assessments, mut _diagnostics) = crate::GameSession::observe_retail_analysis_core(
            &ctx,
            &self.plan_book,
            &experience,
            &mut personal,
            observation,
            &thirty_minute_market,
            is_opening.then_some(&mut drivers),
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 观察失败：{e:?}"),
        })?;
        // 决策（旧管线 decide_with_experience+apply_personal_analysis 等价）：
        // behavior+risk+dated 经验输入；rng=npc_seed_base 同式派生。
        // own 自 ctx.positions 同源组装（决策内核要求 own.positions ⊆
        // risk.positions——build_self_view 不过滤零量股，多股/零仓形态
        // 集合漂移即 panic）。
        let own = crate::strategy::SelfView {
            cash: ctx.cash,
            positions: ctx
                .positions
                .iter()
                .map(|(code, position)| {
                    (
                        *code,
                        crate::strategy::PositionView {
                            qty: position.qty(),
                            sellable_qty: position.sellable(),
                            cost_price: position.cost_price(),
                        },
                    )
                })
                .collect(),
        };
        // P2-3a：behavior 观察面=本轮共享引用（原每位 paths BTreeMap 克隆
        // 一次——下游 decide_* 直接消费共享引用）。
        // 原工作单仍属于本人的仓位意愿和权益。新申报不能预支退款，或复用已挂卖的股。
        // 无在途占用时共用同一视图，避免每次观察再复制一份持仓。
        let mut available = std::borrow::Cow::Borrowed(&own);
        if acct.buy_purse_held_cents != 0 || acct.pending_sell_qty.iter().any(|qty| *qty != 0) {
            let view = available.to_mut();
            view.cash = Money::from_cents(acct.cash);
            for (code, position) in &mut view.positions {
                position.sellable_qty = acct.sellable(StockIdx::try_from(code.0).expect("组内持仓须有交易部"));
            }
        }
        let mut risk_inputs = std::collections::BTreeMap::new();
        for (code, position) in &ctx.positions {
            let stock = observation.market.stocks.get(code).ok_or_else(|| {
                RuntimeError::ProtocolInvariant {
                    detail: format!("组 {group} retail {account:?} 持仓 {code:?} 无行情"),
                }
            })?;
            risk_inputs.insert(
                *code,
                crate::observation::RiskPositionInput {
                    qty: position.qty(),
                    cost_price: position.cost_price(),
                    last_price: stock.last_price,
                    peak_price_since_entry: experience
                        .stocks
                        .get(code)
                        .and_then(|row| row.peak_price_since_entry),
                },
            );
        }
        let risk = crate::observation::build_account_risk_observation(
            ctx.cash,
            &risk_inputs,
            experience.reference_equity,
            experience.peak_equity,
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 风险观察失败：{e}"),
        })?;
        let mut dated = experience.clone();
        dated.consecutive_failed_buys = dated
            .failure_influence(&crate::experience::ExperienceMoment {
                civil_date: snapshot.civil_date,
                market_minute: minute,
                trading_day: day,
            })
            .map_err(|e| RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} retail {account:?} 经验时刻失败：{e}"),
            })?;
        let npc_seed = crate::session::npc_rng_seed(projection.session_seed, tick, account);
        let mut rng = crate::session::SplitMix64::new(npc_seed);
        let data = profile.strategy.clone();
        // 决策组装（ZiNoiseStrategy::decide_with_experience 等价——
        // PositionDecision → intents/reviewed/trace 三面）。
        let original = crate::behavior::decide_retail_position_inner(
            &data,
            retail_style,
            market,
            &own,
            &available,
            behavior,
            &risk,
            Some(&dated),
            minute,
            &mut rng,
        );
        let position = if data.arrival_rate == 0.0 {
            original
        } else {
            // 个人分析应用（apply_personal_analysis 等价——分析驱动目标
            // 仓位修订）。
            crate::behavior::apply_personal_analysis(
                original.clone(),
                &assessments,
                &own,
                market,
                &risk,
                &dated,
                minute,
                f64::from(data.position_step_bp) / 10_000.0,
                &mut rng,
            )
        };
        let continuous = snapshot.calendar.phase_before() == crate::TradingPhase::Continuous;
        let estimate = position
            .code
            .filter(|code| {
                (is_opening && position.executable_delta_shares != 0)
                    || (continuous
                        && position.reason == crate::behavior::DecisionReason::PersonalAnalysis
                        && position.desired_delta_shares != 0
                        && snapshot.stocks[code.0 as usize].daily_active_trade_count == 0)
            })
            .and_then(|code| {
                // 同一人、同一股、同一交易日保持相同分歧，不因重复观察重抽估价。
                let key = (day << 32) | u64::from(code.0);
                let mut opening_rng =
                    crate::session::SplitMix64::new(crate::session::npc_rng_seed(
                        projection.session_seed ^ u64::from_le_bytes(*b"open-bid"),
                        key,
                        account,
                    ));
                crate::strategy::OpeningEstimate::observe(
                    &snapshot.stocks[code.0 as usize].daily_bars,
                    retail_style,
                    assessments.get(&code),
                    &mut opening_rng,
                )
            });
        let quote_ctx = position.code.and_then(|code| {
            let stock_pub = snapshot.stocks.get(code.0 as usize)?;
            let bid_depth_shares = stock_pub.depth_bids.iter().map(|(_, qty)| *qty).sum();
            Some(crate::strategy::RetailQuoteContext {
                // 首笔前复用当日分歧，允许本人的分析分数更新。成交后恢复分钟参考价。
                pre_trade_reference: estimate
                    .filter(|_| continuous)
                    .map(|view| {
                        let last = market.stocks[&code].last_price;
                        // 有本人挂单时无法排除盘口包含本人的报价，不据此追价。
                        if acct.foreign_active[code.0 as usize] != 0 {
                            view.reference(last)
                        } else {
                            view.before_trade(last, stock_pub.best_bid, stock_pub.best_ask, data.chase_prob)
                        }
                    }),
                continuous,
                dispersion_seed: npc_seed ^ 0x9E37_79B9_7F4A_7C15,
                bid_depth_shares,
            })
        });
        let (intents, cancel) = submit_or_review_retail_quote(
            acct,
            snapshot.calendar.phase_before(),
            &data,
            &position,
            market,
            &available,
            &self.config,
            estimate.filter(|_| is_opening),
            quote_ctx,
        );
        let reviewed_stocks: std::collections::BTreeSet<crate::StockId> =
            position.code.iter().cloned().collect();
        let urgency = crate::plans::urgency::risk::assess_personal_risk_urgency(
            Some(&position),
            Some(&risk),
            &projection.urgency_policy,
        )
        .map_err(|e| RuntimeError::ProtocolInvariant {
            detail: format!("组 {group} retail {account:?} 紧迫度评估失败：{e}"),
        })?;
        // 经验行演进（旧管线归并面：reviewed 股 observe_stock+未持仓修剪）。
        for code in &reviewed_stocks {
            experience.observe_stock(code, minute);
        }
        experience.prune_watchlist(&held);
        let motive = position
            .code
            .filter(|_| is_opening && !intents.is_empty())
            .map(|code| {
                use crate::behavior::DecisionReason::*;
                let bp = |value: f64| (value * 10_000.).round() as i32;
                let held = risk.positions.get(&code);
                let pnl = held.and_then(|row| row.unrealized_return);
                let (observed, threshold) = match position.reason {
                    PositionRisk => (pnl, Some(-data.stop_loss_threshold)),
                    TakeProfit => (pnl, Some(data.take_profit_threshold)),
                    AccountDrawdown => (
                        risk.drawdown_from_peak,
                        Some(-2. * data.stop_loss_threshold),
                    ),
                    LiquidityNeed => (
                        Some(available.cash.cents() as f64 / risk.equity.cents() as f64),
                        Some(f64::from(data.position_step_bp) / 10_000.),
                    ),
                    ProfitGiveback => (held.and_then(|row| row.drawdown_from_position_peak), None),
                    _ => (pnl, None),
                };
                let score = match assessments.get(&code) {
                    Some(crate::plans::CandidateAssessment::Scored { score, .. })
                        if position.reason == PersonalAnalysis =>
                    {
                        Some(score.value())
                    }
                    _ => None,
                };
                OpeningMotive::Retail {
                    account,
                    style: retail_style,
                    action: position.action,
                    reason: position.reason,
                    score,
                    driver: drivers.get(&code).copied(),
                    basis: risk_inputs
                        .get(&code)
                        .and_then(|input| input.cost_price.map(|cost| (cost, input.last_price))),
                    observed_bp: observed.map(bp),
                    threshold_bp: threshold.map(bp),
                }
            });
        #[cfg(feature = "simulation-diagnostics")]
        let choice = super::diagnostics::ObservedChoice::Retail {
            code: position.code,
            style: retail_style,
            action: position.action,
            reason: position.reason,
        };
        // trace 收集（本拍缓冲——驱动器段投影 session）。
        self.retail_traces
            .push(crate::session::RetailDecisionTrace {
                account,
                decision: position,
                execution_urgency: urgency,
            });
        // 意图 → PendingOp。
        let mut ops = Vec::with_capacity(intents.len());
        for intent in intents {
            if let Some(mut op) = super::decision::intent_to_pending(intent, market) {
                op.local = local;
                ops.push(op);
            }
        }
        #[cfg(feature = "simulation-diagnostics")]
        {
            let causal_facts = _diagnostics.take_runtime_facts();
            let mut record = _diagnostics.into_runtime_trace(
                account,
                tick,
                &personal.belief,
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
            // 分析候选与真实行为选股都属于本次检查；不能扩为未检查的全市场。
            record.codes.extend(reviewed_stocks.iter().copied());
            record
                .codes
                .extend(ops.iter().map(|op| crate::StockId(u32::from(op.stock))));
            record.codes.sort_unstable();
            record.codes.dedup();
            self.round_decision_traces
                .push(super::diagnostics::GroupDecisionTrace {
                    owner: (group, local),
                    choice,
                    kind: crate::AccountKind::Retail,
                    record: Arc::new(record),
                    causal_facts,
                    plan_before: Default::default(),
                });
        }
        // 组态写回（个人态六件+经验行）。P2-3d：undo 已在 take 时记录；
        // 写回字段自 personal move（personal 此后无消费——六件 clone 归零）。
        if let Some(slot) = self.belief_states.get_mut(local as usize) {
            *slot = Some(super::world::BeliefParticipantSnapshot {
                watchlist: personal.watchlist,
                price_memory: personal.price_memory,
                information: personal.information,
                belief: personal.belief,
                attention: personal.attention,
                history_reads: personal.history_reads,
                retail_experience: Some(experience),
            });
        }
        // P2-1a：retail 位生产写回=dirty（EchoBelief 掩码+驱动器重装面）。
        if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
            *flag = true;
        }
        Ok(RetailSubmission {
            ops,
            motive,
            cancel,
        })
    }

    /// D3a-3：单 belief 位的决策链一轮（observe 直调 → 组态写回 →
    /// Lifecycle 开仓消费 → 首子单报价）。`write_back=false` 为读面模式
    /// （EchoOpenDerivation——纯观察：组态/簿不演进、无 undo、幂等）；
    /// 生产路径（run_round due 分流）`write_back=true`（个人态与簿创建
    /// 均入可逆日志——Abort 恢复，对齐 session 版"个人候选私有、失败
    /// 不 install"的失败原子性）。
    fn run_chain_decision(
        &mut self,
        local: LocalIdx,
        tick: u64,
        write_back: bool,
        information_anchors: Arc<
            std::collections::BTreeMap<
                crate::StockId,
                crate::observation::information_clock::InformationTradingAnchor,
            >,
        >,
    ) -> Result<super::type_aliases::OpenDerivationPlanResult, RuntimeError> {
        let group = self.group;
        let company_facts = Arc::clone(self.current_company_facts()?);
        let (projection, snapshot) = match (self.root_projection.clone(), self.snapshot.clone()) {
            (Some(p), Some(s)) => (p, s),
            _ => {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "组 {group} belief 位 {local} 决策链缺投影/快照（无会话来源或未跑 tick）"
                    ),
                })
            }
        };
        let Some(&account) = projection
            .account_ids
            .get(self.roster_offset + local as usize)
        else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} belief 位 {local} 无名册 AccountId"),
            });
        };
        let Some(snap) = self.belief_states.get(local as usize).cloned().flatten() else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} 位 {local} 缺信念个人态"),
            });
        };
        let context = build_root_read_context(
            &self.accounts,
            local as usize,
            account,
            &company_facts,
            &self.library,
            &self.plan_book,
            snapshot.tick,
            self.ticks_per_day,
            &snapshot,
            information_anchors,
        );
        let observation = build_chain_observation(
            &self.observation_inputs,
            &snapshot,
            self.ticks_per_day,
            projection.auction_ticks,
            projection.closing_auction_ticks,
            &self.library,
            &company_facts,
        );
        let personal = crate::session::PlanPersonalState {
            attention: snap.attention.clone(),
            watchlist: snap.watchlist.clone(),
            price_memory: snap.price_memory.clone(),
            history_reads: snap.history_reads.clone(),
            information: snap.information.clone(),
            belief: snap.belief.clone(),
        };
        let personal_in = personal.clone();
        #[cfg(feature = "simulation-diagnostics")]
        let trace_before =
            write_back.then(|| crate::session::plan_trace_states(account, &self.plan_book));
        let (_account, out, operations, mut _diagnostics) =
            crate::session::InstitutionDecisionRoot::new(account, personal)
                .observe(&context, &observation);
        let assessments_map = operations
            .lifecycle_assessments()
            .into_iter()
            .find(|(owner, _)| *owner == account)
            .map(|(_, by_code)| by_code)
            .unwrap_or_default();
        #[cfg(test)]
        let mut assessments_map = assessments_map;
        // D3b 件 4 fixture 通道：注入候选替代 observe 产物（复审块+开仓
        // 循环同源——chain_restructure 测试的 drive_once 等价面；一次
        // 消费即清，注入不跨拍）。
        #[cfg(test)]
        {
            let injected: Vec<_> = self
                .injected_assessments
                .iter()
                .position(|(owner, _)| *owner == account)
                .map(|idx| self.injected_assessments.remove(idx))
                .into_iter()
                .collect();
            if let Some((_, injected_map)) = injected.into_iter().next() {
                assessments_map = injected_map;
            }
        }
        let assessments: Vec<_> = assessments_map
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        // P0 缺陷修复：`chain_params` 为全局名册序（与 account_ids 同式），
        // 裸 local 会静默取到组 0 的链参数（不 panic——比账户簿缺键更隐蔽）。
        let (params, style) =
            roster_chain_params(&projection.chain_params, self.roster_offset, local as usize)
                .unwrap_or_else(|| panic!("组 {group} belief 位 {local} 缺链参数投影"));
        // D3b 件 4：复审消费（session Lifecycle operation 等价——observe
        // 之后、开仓循环之前；record_review/quiet 门控在 apply_lifecycle_
        // action 内——每动作前记录簿内基线）。读面（write_back=false）不
        // 消费复审（纯观察——EchoOpenDerivation 同式幂等承诺）。
        let mut review_cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        // 复审/开仓后复评共用输入（交易日/分钟收盘预转换/复审时刻——
        // 组装一次；分钟转换与 build_observations 同式 c.max(1)，时刻与
        // RootReadContext 共用 market_minute_at——字段不得分叉）。
        let trading_day = snapshot
            .calendar
            .before_projection()
            .completed_shared_session_count();
        let minutes_by_code: std::collections::BTreeMap<
            crate::StockId,
            Vec<crate::observation::MarketMinuteClose>,
        > = self
            .observation_inputs
            .iter()
            .enumerate()
            .filter(|(idx, _)| assessments_map.contains_key(&crate::StockId(*idx as u32)))
            .map(|(idx, inputs)| {
                (
                    crate::StockId(idx as u32),
                    inputs
                        .minutes(snapshot.stocks.get(idx))
                        .iter()
                        .map(|&(minute, c)| crate::observation::MarketMinuteClose {
                            absolute_trading_minute: minute,
                            close: crate::money::Money::from_cents(c.max(1)),
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let moment = crate::experience::ExperienceMoment {
            civil_date: snapshot.civil_date,
            market_minute: snapshot
                .calendar
                .before_projection()
                .completed_shared_minute_count(),
            trading_day,
        };
        #[cfg(test)]
        let mut lifecycle_actions_for_test = Vec::new();
        if write_back {
            let group_account = self
                .accounts
                .get(local as usize)
                .unwrap_or_else(|| panic!("组 {group} 复审位 {local} 账户缺失"));
            // 复审持仓与风险观察同源：账户级 `pending_sell_qty` 覆盖全部
            // 在途卖单，否则满仓在途卖时 held=0 会误算目标差额。
            let held_by_code: std::collections::BTreeMap<crate::StockId, u64> = group_account
                .shares
                .iter()
                .enumerate()
                .map(|(idx, &qty)| {
                    let total = qty
                        .checked_add(group_account.pending_sell_qty[idx])
                        .unwrap_or_else(|| panic!("复审持仓与在途卖余量合计溢出：stock={idx}"));
                    (crate::StockId(idx as u32), total)
                })
                .collect();
            let equity = equity_cents_with_pending(group_account, &observation.market);
            // equity<=0 不复审（session PlanLifecycleReview::capture 同式
            // 早退——权益耗尽的账户无修订面）。
            if equity.cents() > 0 {
                let review = crate::session::PlanLifecycleReview {
                    account,
                    market: &observation.market,
                    plans: &self.plan_book,
                    held_by_code,
                    equity,
                    belief: &out.belief,
                    chain_params: params,
                    stock_days: snapshot
                        .calendar
                        .before_projection()
                        .stocks()
                        .iter()
                        .map(|(&code, clock)| (code, clock.date_session_ordinal()))
                        .collect(),
                    lot: self.config.lot_size,
                };
                let host = GroupReviewHost {
                    state: &*self,
                    local,
                    _account: account,
                    market: observation.market.clone(),
                    // 复审时点面：observe 输出（assessments/behavior/acquired
                    // 同源——belief_states 是 observe 前旧态）。
                    belief: &out.belief,
                    information: &out.information,
                    // 开仓后复评共用同一份预转换（host 拥有副本——分离
                    // 字段借用下的生命周期独立）。
                    minutes_by_code: minutes_by_code.clone(),
                    moment,
                };
                let actions = review.collect(&host, &assessments_map);
                for action in actions {
                    #[cfg(test)]
                    let observed = {
                        use crate::session::PlanLifecycleAction as A;
                        match &action {
                            A::Observe {
                                plan_id,
                                trading_day,
                            } => Some(("Observe", *plan_id, *trading_day)),
                            A::Revise { plan_id, revision } => {
                                Some(("Revise", *plan_id, revision.trading_day))
                            }
                            A::Restructure {
                                plan_id, revision, ..
                            } => Some(("Restructure", *plan_id, revision.trading_day)),
                            A::Terminate {
                                plan_id,
                                trading_day,
                                ..
                            } => Some(("Terminate", *plan_id, *trading_day)),
                            A::ExecutionState { plan_id, event } => match event {
                                crate::plans::PlanEvent::Paused { trading_day, .. } => {
                                    Some(("ExecutionState::Paused", *plan_id, *trading_day))
                                }
                                crate::plans::PlanEvent::Resumed { trading_day, .. } => {
                                    Some(("ExecutionState::Resumed", *plan_id, *trading_day))
                                }
                                _ => panic!(
                                    "真实 collector 的 ExecutionState 必须是 Paused 或 Resumed"
                                ),
                            },
                            // 原 consumer 对 Create 早退，由后续开仓循环消费；不能冒已施加动作。
                            A::Create { .. } => None,
                        }
                    };
                    self.apply_lifecycle_action(
                        action,
                        &observation.market,
                        local,
                        account,
                        &out.information,
                        &mut review_cancels,
                    );
                    #[cfg(test)]
                    if let Some((kind, plan_id, event_trading_day)) = observed {
                        let plan = self
                            .plan_book
                            .plan(plan_id)
                            .expect("成功施加的真实动作必须保留计划");
                        let stock = *plan.code();
                        lifecycle_actions_for_test.push(
                            super::protocol::PlanLifecycleWitnessForTest {
                                kind,
                                plan_id,
                                stock,
                                event_trading_day,
                                caller_trading_day: self
                                    .stock_trading_day(stock)
                                    .unwrap()
                                    .expect("真实复审动作只来自本股开市"),
                                last_event_after: plan.last_event_trading_day(),
                                review_day_after: plan.review().last_review_trading_day,
                            },
                        );
                    }
                }
            }
        }
        let mut opens: Vec<crate::plans::PlanOpen> = Vec::new();
        // Sol 二审修复集 1：existing=**本轮开仓前**计划集合——采集点必须
        // 在开仓循环之前（此前在循环之后采集：同轮新开的计划全被归入
        // existing → 预算分类全成 ExistingPlan，NewOpportunity 不可达）。
        let existing_before: Vec<crate::plans::PlanId> =
            self.plan_book.active_investor_plan_ids_for_account(account);
        // Sol 整改 1：读面（write_back=false）不消费开仓——纯观察（此前
        // 仅跳过 undo 快照仍 create，第二次读取因 active 分流产生不同
        // 结果——违反只读/幂等承诺，红证 solmid_echo_* 显红）。
        let consume_open = write_back;
        for (code, assessment) in &assessments {
            let Some(trading_day) = snapshot
                .calendar
                .before_projection()
                .stock(*code)
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
            else {
                continue;
            };
            if !consume_open || self.plan_book.active_entry(account, code).is_some() {
                continue;
            }
            let Some(group_account) = self.accounts.get(local as usize) else {
                continue;
            };
            // Sol 整改 3：开仓消费的持仓/权益读面含在途（挂单期间目标
            // 量与权益观察不因所有权转移缩水——qty 口径差收口）。
            let held_qty = account_held_qty(group_account, code.0 as usize);
            let price = observation
                .market
                .stocks
                .get(code)
                .map(|view| view.last_price)
                .unwrap_or_else(|| panic!("组内开仓消费缺股 {code:?} 市场视图"));
            let score = match assessment {
                crate::plans::CandidateAssessment::Scored { score, .. } => Some(*score),
                crate::plans::CandidateAssessment::InsufficientInformation { .. } => None,
            };
            let weights = out.belief.analysis().weights();
            let fundamental_ready = weights.fundamental_bp() == 0
                || out.belief.entry(code).is_some_and(|entry| {
                    matches!(
                        entry.valuation,
                        crate::strategy::ValuationOutcome::Available { .. }
                    )
                });
            let open = crate::session::open_position_action(
                crate::session::OpenPositionAssessment {
                    account,
                    code,
                    price,
                    held_qty,
                    equity: equity_cents_with_pending(group_account, &observation.market),
                    score,
                    fundamental_ready,
                },
                crate::session::OpenPositionPolicy {
                    belief: &out.belief,
                    reverse_revision_threshold_bp: self
                        .plan_book
                        .policy()
                        .reverse_revision_threshold_bp,
                    chain_params: &params,
                    style,
                    phase_continuous: snapshot.calendar.phase_before()
                        == crate::TradingPhase::Continuous,
                    // Sol 终审四审 A2：开仓复审 trading_day 同 (tick−1)/tpd 基准。
                    trading_day,
                    lot: self.config.lot_size,
                    max_holdable_shares: group_max_holdable_shares(&company_facts, code),
                },
                |direction, confidence_bp, horizon| {
                    initial_group_urgency(
                        direction,
                        confidence_bp,
                        horizon,
                        style,
                        &projection.urgency_policy,
                    )
                },
            );
            if let Some(open) = open {
                self.save_plan_book_undo();
                let plan_id = self.plan_book.create(open.clone()).unwrap_or_else(|error| {
                    panic!("组内计划创建失败 {account:?} {code:?}: {error}")
                });
                // D3b 件 4：新建计划复审基线+报价前 urgency 复评（session
                // Create 动作同式：record_review/record_resource_review 后
                // 按 PauseAssessment 判停——组内此前缺失，quiet 首拍无基线）。
                let price = observation
                    .market
                    .stocks
                    .get(code)
                    .map(|v| v.last_price)
                    .unwrap_or_else(|| panic!("组内新计划复审缺股 {code:?} 行情"));
                let idx = code.0 as usize;
                let resources = {
                    let acct = &self.accounts[local as usize];
                    crate::plans::ReviewResources {
                        cash: crate::money::Money::from_cents(acct.cash),
                        frozen_cash: crate::money::Money::ZERO,
                        held_qty: account_held_qty(acct, idx),
                        t1_locked: acct.frozen_today.get(idx).copied().unwrap_or(0),
                    }
                };
                let acquired = group_review_acquired(&company_facts, &out.information, code);
                self.plan_book
                    .record_review(plan_id, trading_day, price, acquired)
                    .unwrap_or_else(|e| panic!("组内新计划复审事实记录失败 {plan_id:?}: {e:?}"));
                self.plan_book
                    .record_resource_review(plan_id, resources)
                    .unwrap_or_else(|e| panic!("组内新计划复审资源记录失败 {plan_id:?}: {e:?}"));
                // 报价前 urgency 复评（session Create 分支同式：分钟路径
                // return + 组内 urgency 面共享函数——判停即 Paused）。
                let minutes = minutes_by_code.get(code).cloned().unwrap_or_default();
                let path = crate::observation::build_price_path_observation(&minutes, &[], None)
                    .unwrap_or_else(|e| panic!("组内新计划价格路径失败 {plan_id:?}: {e:?}"));
                let plan = self
                    .plan_book
                    .plan(plan_id)
                    .unwrap_or_else(|e| panic!("组内新计划读取失败 {plan_id:?}: {e:?}"))
                    .clone();
                let (assessment, _) = group_urgency_at_view(
                    &self
                        .accounts
                        .iter()
                        .map(std::sync::Arc::as_ref)
                        .collect::<Vec<_>>(),
                    &out.belief,
                    &projection,
                    local,
                    &observation.market,
                    &moment,
                    trading_day,
                    &plan,
                    crate::session::ratio_to_bp(path.thirty_minute.return_ratio),
                    crate::session::ratio_to_bp(path.one_minute.return_ratio),
                );
                if let crate::plans::PauseAssessment::PauseAndRequestCancel(reason) =
                    assessment.pause
                {
                    self.save_plan_book_undo();
                    self.plan_book
                        .apply(
                            plan_id,
                            crate::plans::PlanEvent::Paused {
                                reason,
                                trading_day,
                            },
                        )
                        .unwrap_or_else(|e| panic!("组内新计划判停失败 {plan_id:?}: {e:?}"));
                }
                opens.push(open);
            }
        }
        // 首子单报价（D3a-3 件4b——生产路径；读面不算子单）。existing=
        // 本轮开仓前计划集合（Sol 整改 3b：预算新旧分类——采集点在开仓
        // 循环之前，见上方 Sol 二审修复集 1 注记）。
        let (child_ops, chain_cancels) = if write_back {
            #[cfg(feature = "simulation-diagnostics")]
            {
                self.quote_trace_constraints.clear();
                self.quote_causal_budget = None;
            }
            self.chain_quote_children(
                local,
                account,
                &projection,
                &out,
                &snapshot,
                &observation.market,
                &existing_before,
            )?
        } else {
            (Vec::new(), Vec::new())
        };
        // D3b 件 4：复审撤单（Terminate/Restructure 的在途子单）在前、
        // 报价撤单（件 3 前置分支/QuoteAction::Cancel）在后——复审先于
        // 报价执行的同序（session Lifecycle operation → QuotePlans）。
        let mut cancels_out = review_cancels;
        cancels_out.extend(chain_cancels);
        // 组态写回（生产路径：个人态六件入可逆日志后演进）。
        if write_back {
            #[cfg(feature = "simulation-diagnostics")]
            {
                let kind = self
                    .decision
                    .as_ref()
                    .and_then(|(profiles, _)| profiles.get(local as usize))
                    .map(|profile| profile.strategy.kind);
                if snapshot.tick != tick || kind != Some(crate::AccountKind::Inst) {
                    return Err(RuntimeError::ProtocolInvariant {
                        detail: format!("机构 trace kind/snapshot tick 错配：kind={kind:?} snapshot={} tick={tick}", snapshot.tick),
                    });
                }
                let before = trace_before.expect("真实 write_back 已取本账户计划基线");
                let mut ids = self.plan_book.active_investor_plan_ids_for_account(account);
                for plan_id in before.keys() {
                    if !ids.contains(plan_id) {
                        ids.push(*plan_id);
                    }
                }
                let mut causal_facts = _diagnostics.take_runtime_facts();
                if let Some(budget) = self.quote_causal_budget.take() {
                    causal_facts.push(budget);
                }
                let record = _diagnostics.into_runtime_trace(
                    account,
                    tick,
                    &out.belief,
                    ids,
                    Vec::new(),
                    std::mem::take(&mut self.quote_trace_constraints),
                );
                self.round_decision_traces
                    .push(super::diagnostics::GroupDecisionTrace {
                        owner: (group, local),
                        choice: super::diagnostics::ObservedChoice::Institution,
                        kind: crate::AccountKind::Inst,
                        record: Arc::new(record),
                        causal_facts,
                        plan_before: before,
                    });
            }
            self.push_undo(GroupUndo::Personal {
                local,
                prev: Box::new(snap),
            });
            if let Some(slot) = self.belief_states.get_mut(local as usize) {
                *slot = Some(super::world::BeliefParticipantSnapshot {
                    watchlist: out.watchlist.clone(),
                    price_memory: out.price_memory.clone(),
                    information: out.information.clone(),
                    belief: out.belief.clone(),
                    attention: out.attention.clone(),
                    history_reads: out.history_reads.clone(),
                    // 经验行非 observe 产物——保留组内现值（retail 链
                    // 的决策段演进）。
                    retail_experience: slot.as_ref().and_then(|s| s.retail_experience.clone()),
                });
            }
            // P2-1a：chain 位生产写回=dirty（EchoBelief 掩码+驱动器重装面）。
            if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
                *flag = true;
            }
        }
        let _ = tick;
        Ok((
            super::world::OpenDerivationRecord {
                #[cfg(test)]
                lifecycle_actions_for_test,
                account,
                personal_in,
                personal_out: out,
                assessments,
                opens,
            },
            child_ops,
            cancels_out,
        ))
    }

    /// D3b 件 4：复审动作施加（session `apply_plan_lifecycle_actions` 的
    /// 组内等价）。既有计划动作 apply 前先 record_review/record_resource_
    /// review——quiet 门控的簿内基线（session 同式：决策核比对 last_review_*
    /// 与本次事实；组内缺失则每拍修订/计划身份漂移，第 9 任定位的共同
    /// 根因）。Terminate/Restructure 的在途子单定向撤单并入 cancels
    /// （session 版 push_termination/push_restructure 执行链的路由面——
    /// 否则子单搁置市场成交到日终）。Create 由开仓循环承载（复审不重复
    /// 创建；session Create 分支的 record+报价前 urgency 复评组内缺——
    /// 首拍复审非 quiet 由 unchanged 吸收，登记差异）。
    fn apply_lifecycle_action(
        &mut self,
        action: crate::session::PlanLifecycleAction,
        market: &crate::strategy::MarketView,
        local: LocalIdx,
        account: crate::AccountId,
        information: &crate::information::NpcInformationState,
        cancels: &mut Vec<(LocalIdx, StockIdx, u64)>,
    ) {
        use crate::session::PlanLifecycleAction as A;
        // 既有计划动作先记复审事实（session apply_plan_lifecycle_actions
        // 同式——每个动作独立记录，同一计划的连续动作各自刷新基线）。
        let existing = match &action {
            A::ExecutionState { plan_id, .. }
            | A::Terminate { plan_id, .. }
            | A::Observe { plan_id, .. }
            | A::Revise { plan_id, .. }
            | A::Restructure { plan_id, .. } => Some(*plan_id),
            A::Create { .. } => None,
        };
        let Some(plan_id) = existing else {
            return;
        };
        let trading_day = {
            let code = {
                let plan = self
                    .plan_book
                    .plan(plan_id)
                    .unwrap_or_else(|e| panic!("组内复审动作计划读取失败 {plan_id:?}: {e:?}"));
                *plan.code()
            };
            let Some(trading_day) = self
                .stock_trading_day(code)
                .unwrap_or_else(|error| panic!("复审本股时钟失败：{error}"))
            else {
                return;
            };
            // 复审事实：price=快照行情；acquired=issuer 记录计数
            //（group_review_acquired——session plan_review_facts 同式）。
            let price = market
                .stocks
                .get(&code)
                .map(|v| v.last_price)
                .unwrap_or_else(|| panic!("组内复审缺股 {code:?} 行情"));
            let idx = code.0 as usize;
            let acquired = group_review_acquired(
                self.current_company_facts()
                    .expect("组内复审需要 current CompanyReadFacts"),
                information,
                &code,
            );
            let resources = {
                let acct = &self.accounts[local as usize];
                crate::plans::ReviewResources {
                    cash: crate::money::Money::from_cents(acct.cash),
                    // 组内所有权模型：现金已扣在途（chain_quote_children
                    // frozen=ZERO 同式——保守预算，登记差异）。
                    frozen_cash: crate::money::Money::ZERO,
                    held_qty: account_held_qty(acct, idx),
                    t1_locked: acct.frozen_today.get(idx).copied().unwrap_or(0),
                }
            };
            self.save_plan_book_undo();
            self.plan_book
                .record_review(plan_id, trading_day, price, acquired)
                .unwrap_or_else(|e| panic!("组内复审事实记录失败 {plan_id:?}: {e:?}"));
            self.plan_book
                .record_resource_review(plan_id, resources)
                .unwrap_or_else(|e| panic!("组内复审资源记录失败 {plan_id:?}: {e:?}"));
            trading_day
        };
        match action {
            A::ExecutionState { plan_id, event } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, event)
                    .unwrap_or_else(|e| panic!("组内复审执行态失败 {plan_id:?}: {e:?}"));
            }
            A::Revise { plan_id, revision } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, crate::plans::PlanEvent::Revised { revision })
                    .unwrap_or_else(|e| panic!("组内复审修订失败 {plan_id:?}: {e:?}"));
            }
            A::Observe {
                plan_id,
                trading_day,
            } => {
                self.save_plan_book_undo();
                self.plan_book
                    .apply(
                        plan_id,
                        crate::plans::PlanEvent::ObservedNoChange { trading_day },
                    )
                    .unwrap_or_else(|e| panic!("组内复审观察失败 {plan_id:?}: {e:?}"));
            }
            A::Terminate {
                plan_id,
                code,
                child_order_id,
                reason,
                trading_day,
                ..
            } => {
                // 在途子单先真实撤销（票留待 Closed 实体释放——件 3 的
                // release 路径同源；簿侧腿引用同拍释放——session 执行链
                // 的撤单即清语义，Closed 落账的 release 幂等跳过）。
                if let Some(order_id) = child_order_id {
                    cancels.push((local, code.0 as StockIdx, desk_order_serial(order_id.0)));
                    // 幂等（Ok(false)=Closed 落账先行清理）容忍；Err（非法
                    // 迁移）显式失败——铁律二。
                    let released = self.plan_book.record_child_released(
                        account,
                        &code,
                        order_id,
                        trading_day,
                        true,
                    );
                    if let Err(error) = released {
                        panic!("组内复审终止腿释放失败 {plan_id:?}: {error:?}");
                    }
                }
                self.save_plan_book_undo();
                self.plan_book
                    .apply(
                        plan_id,
                        crate::plans::PlanEvent::Terminated {
                            reason,
                            trading_day,
                        },
                    )
                    .unwrap_or_else(|e| panic!("组内复审终止失败 {plan_id:?}: {e:?}"));
            }
            A::Restructure {
                plan_id,
                code,
                child_order_id,
                revision,
                ..
            } => {
                // 重构同撤（session push_restructure：终止/反向/超额时
                // 先撤在途子单再 apply 修订——生命周期约束，决策核注记；
                // 同向 Forward 修订不清腿，簿侧腿引用随撤单同拍释放——
                // session 执行链语义，Closed 落账的 release 幂等跳过）。
                if let Some(order_id) = child_order_id {
                    cancels.push((local, code.0 as StockIdx, desk_order_serial(order_id.0)));
                    // 幂等（Ok(false)=Closed 落账先行清理）容忍；Err（非法
                    // 迁移）显式失败——铁律二。
                    let released = self.plan_book.record_child_released(
                        account,
                        &code,
                        order_id,
                        trading_day,
                        true,
                    );
                    if let Err(error) = released {
                        panic!("组内复审重构腿释放失败 {plan_id:?}: {error:?}");
                    }
                }
                self.save_plan_book_undo();
                self.plan_book
                    .apply(plan_id, crate::plans::PlanEvent::Revised { revision })
                    .unwrap_or_else(|e| panic!("组内复审重构失败 {plan_id:?}: {e:?}"));
            }
            A::Create { .. } => {
                // 开仓由开仓循环承载（无计划分支）——复审不重复 Create。
            }
        }
    }

    /// Sol 整改 1：簿变更前的可逆快照（本 tick 首次变更保存；后续复用）。
    fn save_plan_book_undo(&mut self) {
        // ⑤b：真变置 dirty（门外——同拍多次写幂等无害；全部业务写点
        // 的统一前奏=置位完备性由写点纪律保证，见字段注释）。
        self.plan_book_dirty = true;
        if !self.plan_undo_saved {
            self.push_undo(GroupUndo::PlanBook {
                prev: Box::new(self.plan_book.clone()),
            });
            self.plan_undo_saved = true;
        }
    }

    /// D3a-3 件4b：账户级首子单报价（预算+报价 → SubmitLimit →
    /// PendingOp 并入 run_round 扣除路径）。既有在途子单的计划跳过
    /// （remaining 校验/成交推进=D3a-3 后半）。
    ///
    /// 登记差异（D3b 统一收口）：首子单的 urgency 输入=创建时 initial
    /// （session 版报价前重估——含风险观察/behavior 的完整面提取随 D3b
    /// urgency 域）；pause=Unavailable（无暂停判定）。frozen_cash=0
    /// （组内所有权模型：现金已扣在途——保守预算）。
    #[allow(clippy::too_many_arguments)]
    fn chain_quote_children(
        &mut self,
        local: LocalIdx,
        account: crate::AccountId,
        projection: &std::sync::Arc<crate::runtime::world::RootProjection>,
        personal: &crate::session::PlanPersonalState,
        snapshot: &std::sync::Arc<TickSnapshot>,
        market: &crate::strategy::MarketView,
        existing_before: &[crate::plans::PlanId],
    ) -> Result<super::type_aliases::GroupPlanOperations, RuntimeError> {
        let group = self.group;
        let mut ops = Vec::new();
        // D3b 件 3：定向撤单目标（local, stock, desk serial）——
        // QuoteAction::Cancel 的路由产物（票留待 Closed 实体释放——
        // identity 匹配路径已有）。
        let mut cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        // D3b 件 3：撤买终止目标（循环外 apply——借用隔离）。
        let mut withdrawals: Vec<crate::plans::PlanId> = Vec::new();
        let is_continuous = snapshot.calendar.phase_before() == crate::TradingPhase::Continuous;
        let plan_ids = self.plan_book.active_investor_plan_ids_for_account(account);
        if plan_ids.is_empty() {
            return Ok((ops, cancels));
        }
        let Some(group_account) = self.accounts.get(local as usize) else {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("组 {group} belief 位 {local} 账户缺失"),
            });
        };
        // P0 缺陷修复：`chain_params` 为全局名册序——裸 local 会静默取到
        // 组 0 的链参数（不 panic，仅报价参数错——比账户簿缺键更隐蔽）。
        let (params, _style) =
            roster_chain_params(&projection.chain_params, self.roster_offset, local as usize)
                .unwrap_or_else(|| panic!("组 {group} belief 位 {local} 缺链参数投影"));
        // Sol 整改 3：预算现金=可用（已扣在途 purse——所有权口径；frozen
        // 单独为 0 防重复扣，裁决登记）。Sol 整改 3b：existing=本轮开仓
        // 前集合（此前从全部 active 构造——新计划全成 ExistingPlan，
        // NewOpportunity 不可达）。
        let cash = crate::money::Money::from_cents(group_account.cash);
        let existing: std::collections::BTreeSet<crate::plans::PlanId> =
            existing_before.iter().copied().collect();
        // 软预算请求（与 session prepare_classified_plan_quotes 同源纯
        // 函数：买入按涨停预留、卖出按可卖量收敛）。
        let mut requests = Vec::new();
        for &plan_id in &plan_ids {
            let plan = self
                .plan_book
                .plan(plan_id)
                .unwrap_or_else(|error| panic!("组内计划读取失败 {plan_id:?}: {error}"));
            if snapshot
                .calendar
                .before_projection()
                .stock(*plan.code())
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
                .is_none()
            {
                continue;
            }
            // D3b 件 3：Paused 计划放行到报价决策（共享 decide_plan_quote
            // 的暂停分支产出 Cancel——定向撤单路由）；terminal 跳过。
            // 在途票跳过仅对 Active（防重复挂单）——Paused+在途恰是
            // Cancel 的触发形态，不得跳过。
            if matches!(
                plan.status(),
                crate::plans::PlanStatus::Completed | crate::plans::PlanStatus::Terminated { .. }
            ) || (matches!(plan.status(), crate::plans::PlanStatus::Active)
                && self.child_in_flight.contains_key(&(account, *plan.code())))
            {
                continue;
            }
            let Some(remaining) = plan.remaining_share_qty() else {
                continue;
            };
            let code = plan.code();
            let stock_idx = code.0 as usize;
            let view = snapshot
                .stocks
                .get(stock_idx)
                .unwrap_or_else(|| panic!("组内报价缺股 {code:?} 公共态"));
            let max_order_qty = projection
                .max_order_qty_limit
                .get(code)
                .copied()
                .unwrap_or(0);
            let request = match plan.direction() {
                crate::orderbook::Side::Buy => {
                    // 涨停价预留（session 用 market.up_stop()——公共态
                    // daily_upper_limit 同值）。
                    let reservation_price =
                        crate::money::Money::from_cents(view.daily_upper_limit.max(1));
                    crate::session::buy_allocation_request(
                        &self.config,
                        plan_id,
                        *code,
                        plan.confidence_bp(),
                        reservation_price,
                        remaining,
                        u64::from(params.order_size),
                        plan.urgency(),
                        self.config.lot_size,
                        max_order_qty,
                    )
                }
                crate::orderbook::Side::Sell => {
                    let sellable = group_account.sellable(stock_idx as StockIdx);
                    let qty = crate::session::next_routable_sell_qty_for_urgency(
                        remaining,
                        sellable,
                        u64::from(params.order_size),
                        plan.urgency(),
                        self.config.lot_size,
                        max_order_qty,
                    );
                    qty.map(|qty| crate::plans::AllocationRequest {
                        plan_id,
                        code: *code,
                        side: crate::orderbook::Side::Sell,
                        class: crate::plans::AllocationClass::RiskReduction,
                        confidence_bp: plan.confidence_bp(),
                        requested_cash: crate::money::Money::ZERO,
                        fee_reserve: crate::money::Money::ZERO,
                        requested_sell_qty: qty,
                        sellable_qty: sellable,
                        experience: crate::plans::AllocationExperience::default(),
                    })
                }
            };
            if let Some(mut request) = request {
                // 分类（预算优先级）：卖出=减仓优先；买入=既有计划/新机会。
                request.class = if request.side == crate::orderbook::Side::Sell {
                    crate::plans::AllocationClass::RiskReduction
                } else if existing.contains(&request.plan_id) {
                    crate::plans::AllocationClass::ExistingPlan
                } else {
                    crate::plans::AllocationClass::NewOpportunity
                };
                requests.push(request);
            }
        }
        let grants = if requests.is_empty() {
            None
        } else {
            Some(
                crate::plans::allocate_child_quote_budgets(
                    &crate::plans::AllocationFunds {
                        cash,
                        frozen_cash: crate::money::Money::ZERO,
                    },
                    &requests,
                    self.config.commission_min,
                )
                .unwrap_or_else(|error| panic!("组内预算分配失败 {account:?}: {error}")),
            )
        };
        #[cfg(feature = "simulation-diagnostics")]
        if let Some(allocation) = &grants {
            self.quote_causal_budget = Some(crate::diagnostics::causal::CausalFactKind::Budget {
                account,
                available_cents: allocation.available_cash.cents(),
                allocated_cents: allocation
                    .grants
                    .iter()
                    .map(|grant| grant.allocated_cash.cents())
                    .collect(),
            });
            self.quote_trace_constraints
                .extend(allocation.grants.iter().filter_map(|grant| {
                    grant
                        .constraint
                        .map(|constraint| format!("{:?}: {constraint:?}", grant.plan_id))
                }));
        }
        // 逐计划报价（共享 decide_plan_quote——与 session 版同一函数）。
        let mut submits: Vec<(
            crate::plans::PlanId,
            crate::StockId,
            StockIdx,
            crate::orderbook::Side,
            crate::money::Money,
            u64,
        )> = Vec::new();
        for &plan_id in &plan_ids {
            let plan = self
                .plan_book
                .plan(plan_id)
                .unwrap_or_else(|error| panic!("组内计划读取失败 {plan_id:?}: {error}"));
            let Some(stock_day) = snapshot
                .calendar
                .before_projection()
                .stock(*plan.code())
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: error.to_string(),
                })?
                .date_session_ordinal()
            else {
                continue;
            };
            // D3b 件 3：Paused 计划放行到报价决策（共享 decide_plan_quote
            // 的暂停分支产出 Cancel——定向撤单路由）；terminal 跳过。
            // 在途票跳过仅对 Active（防重复挂单）——Paused+在途恰是
            // Cancel 的触发形态，不得跳过。
            if matches!(
                plan.status(),
                crate::plans::PlanStatus::Completed | crate::plans::PlanStatus::Terminated { .. }
            ) || (matches!(plan.status(), crate::plans::PlanStatus::Active)
                && self.child_in_flight.contains_key(&(account, *plan.code())))
            {
                continue;
            }
            let Some(remaining) = plan.remaining_share_qty() else {
                continue;
            };
            // D3b 件 3：暂停/撤买前置分支（session generate_next_plan_quote
            // 头段的组内等价——共享 decide_plan_quote 不含该面）：Paused
            // 或（买方向且非反手信号 ≤0）→ Cancel/Keep/Wait + 撤买终止。
            // 位置在预算查找**之前**（撤单不是下单——不依赖软预算分配；
            // Sell 计划 sellable 不足时无 grant，暂停撤单不得被预算挡住，
            // session 头段同序）。
            let code = plan.code();
            {
                let reversing_to_sell = plan.direction() == Side::Buy
                    && plan.opinion().signal_score_bp
                        <= -(plan_book_policy_reverse_threshold(self));
                let withdraw = plan.direction() == Side::Buy
                    && plan.opinion().signal_score_bp <= 0
                    && !reversing_to_sell;
                let paused = matches!(plan.status(), crate::plans::PlanStatus::Paused { .. });
                if paused || withdraw {
                    match plan.active_child_order_id() {
                        // 不可撤时沿用复审的等待决定，保留子单身份以接收后续成交。
                        Some(_) if !is_continuous => continue,
                        Some(order_id) => {
                            let serial = desk_order_serial(order_id.0);
                            cancels.push((local, code.0 as StockIdx, serial));
                        }
                        None => {}
                    }
                    if withdraw {
                        // 撤买终止（session 的 Terminate 动作组内等价）——
                        // 借用冲突，收集后循环外 apply。
                        withdrawals.push(plan_id);
                    }
                    continue;
                }
            }
            let Some(grant) = grants
                .as_ref()
                .and_then(|result| result.grants.iter().find(|g| g.plan_id == plan_id))
                .cloned()
            else {
                continue;
            };
            let code = plan.code();
            let stock_idx = code.0 as usize;
            let view = snapshot
                .stocks
                .get(stock_idx)
                .unwrap_or_else(|| panic!("组内报价缺股 {code:?} 公共态"));
            let per_share = personal
                .belief
                .entry(code)
                .and_then(|entry| match &entry.valuation {
                    crate::strategy::ValuationOutcome::Available { per_share, .. } => {
                        Some(*per_share)
                    }
                    crate::strategy::ValuationOutcome::Unavailable { .. } => None,
                });
            let max_order_qty = projection
                .max_order_qty_limit
                .get(code)
                .copied()
                .unwrap_or(0);
            // 机构大资金出货时严格受盘口买方深度约束：单笔卖单不超过买方前五档总挂单量的 25%
            // （买盘为空时收缩为 1/8 小单温和挂卖），避免单笔大单砸穿盘口产生脉冲。
            let effective_order_size = if plan.direction() == Side::Sell && is_continuous {
                let bid_depth: u64 = view.depth_bids.iter().map(|(_, qty)| *qty).sum();
                let lot = u64::from(self.config.lot_size);
                let cap = if bid_depth > 0 {
                    (bid_depth / 4).max(lot)
                } else {
                    (u64::from(params.order_size) / 8).max(lot)
                };
                u64::from(params.order_size).min(cap)
            } else {
                u64::from(params.order_size)
            };
            // TradingPlan 保存紧迫级别。报价时依本股时钟和本人的当前风险区分
            // 临期与风险减仓，风险优先级与 assess_urgency 一致。
            let deadline_only = plan.urgency() == crate::plans::Urgency::Urgent
                && plan.horizon_trading_days() > 1
                && plan.last_valid_trading_day().checked_sub(stock_day).is_some_and(|left| {
                    left <= u64::from(projection.urgency_policy.urgent_remaining_trading_days)
                })
                && !(plan.direction() == Side::Sell && matches!(
                    group_reduction_risk_at_view(
                        group_account, &personal.belief, market, plan, &projection.urgency_policy,
                    ),
                    crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
                        reason: crate::plans::UrgencyReason::RiskReductionDrawdown,
                        ..
                    }
                ));
            let decision = crate::session::decide_plan_quote(crate::session::PlanQuoteInputs {
                account,
                plan,
                price: crate::money::Money::from_cents(view.observation_price()),
                best_bid: view.best_bid.map(crate::money::Money::from_cents),
                best_ask: view.best_ask.map(crate::money::Money::from_cents),
                phase: snapshot.calendar.phase_before(),
                band_up: crate::money::Money::from_cents(view.daily_upper_limit.max(1)),
                band_down: crate::money::Money::from_cents(view.min_sell_price.max(1)),
                legal_bound: match plan.direction() {
                    crate::orderbook::Side::Buy => {
                        crate::money::Money::from_cents(view.max_buy_price.max(1))
                    }
                    crate::orderbook::Side::Sell => {
                        crate::money::Money::from_cents(view.min_sell_price.max(1))
                    }
                },
                // 价格笼子：与 session 同判（连续相位 ∧ config 开启）——
                // decide_quote 的笼子分支（chase 限制）需要信号（复核
                // 发现收口：legal_bound 已含交集但信号不得丢）。
                apply_price_cage: is_continuous && self.config.price_cage_enabled,
                per_share: per_share.as_ref(),
                urgency: plan.urgency(),
                deadline_only,
                pause: crate::plans::PauseAssessment::Unavailable {
                    reason: "group first-child quote keeps the initial urgency (D3b
 收口:报价前重估含风险观察/behavior)"
                        .to_owned(),
                },
                remaining,
                order_size: effective_order_size,
                lot: self.config.lot_size,
                max_order_qty,
                sellable: group_account.sellable(stock_idx as StockIdx),
                active_child: None,
                cancellable_now: is_continuous,
                tick_size: crate::money::Money::from_cents(
                    projection.tick_size_cents.get(code).copied().unwrap_or(1),
                ),
                allocation_cash: grant.allocated_cash,
                config: &self.config,
            });
            let Some(decision) = decision else {
                continue;
            };
            #[cfg(feature = "simulation-diagnostics")]
            if matches!(
                decision.reason,
                crate::plans::quote_policy::QuoteReason::InsufficientBudget
                    | crate::plans::quote_policy::QuoteReason::NoLegalPriceWithinProtection
                    | crate::plans::quote_policy::QuoteReason::PauseRequested
                    | crate::plans::quote_policy::QuoteReason::PendingReconsideration
            ) {
                self.quote_trace_constraints
                    .push(format!("{plan_id:?}: {:?}", decision.reason));
            }
            match decision.action {
                crate::plans::QuoteAction::Submit { price, qty } => {
                    // 保护价生效后仍可按真实买一卖出，才按该档容量重新拆分普通子单。
                    // 被动挂单、风险减仓和首档与买一不符的快照都沿用原数量。
                    let qty = match view.depth_bids.first() {
                        Some(&(bid, depth))
                            if is_continuous
                                && plan.direction() == Side::Sell
                                && plan.urgency() == crate::plans::Urgency::Normal
                                && view.best_bid == Some(bid)
                                && price.cents() == bid
                                && depth < effective_order_size =>
                        {
                            let lot = self.config.lot_size;
                            let Some(reduced) = crate::session::next_routable_sell_qty_for_urgency(
                                remaining,
                                group_account.sellable(stock_idx as StockIdx),
                                depth.max(u64::from(lot)),
                                plan.urgency(),
                                lot,
                                max_order_qty,
                            ) else {
                                continue;
                            };
                            reduced
                        }
                        _ => qty,
                    };
                    if qty == 0 {
                        continue;
                    }
                    submits.push((
                        plan_id,
                        *code,
                        stock_idx as StockIdx,
                        plan.direction(),
                        price,
                        qty,
                    ));
                }
                crate::plans::QuoteAction::Cancel { order_id } => {
                    // D3b 件 3：定向撤单路由（OrderRef 合成逆——serial=
                    // 低 48 位；票保留至 Closed 释放）。
                    let serial = desk_order_serial(order_id.0);
                    cancels.push((local, stock_idx as StockIdx, serial));
                }
                _ => {}
            }
        }
        // D3b 件 3：撤买终止（session Terminate 动作的组内等价——
        // 撤信号 ≤0 的买计划终止；子单 Cancel 已入 cancels）。
        for plan_id in withdrawals {
            self.save_plan_book_undo();
            let stock_day = self
                .stock_trading_day(*self.plan_book.plan(plan_id).expect("撤买计划存在").code())?
                .ok_or_else(|| RuntimeError::ProtocolInvariant {
                    detail: "closed 计划不可终止".to_owned(),
                })?;
            self.plan_book
                .apply(
                    plan_id,
                    crate::plans::PlanEvent::Terminated {
                        reason: crate::plans::TerminationReason::Cancelled,
                        trading_day: stock_day,
                    },
                )
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!("本股撤买计划终止失败：{error}"),
                })?;
        }
        // 执行腿登记（借用外——D3a-3：挂出即登记，execution 腿在=后续轮
        // 报价跳过——同计划不重复挂子单；remaining 校验/成交推进见
        // apply_staging 的 fills 段）。expires 近似=当日市场分钟上限
        //（挂单 TTL 域登记——撤销/到期释放的腿清理随撤销路径补）。
        for (plan_id, code, stock, side, price, qty) in submits {
            let prev = self.child_in_flight.insert(
                (account, code),
                ChildTicket {
                    qty,
                    side,
                    price: price.cents(),
                    order_id: None,
                    // Sol 二审修复集 2/四审修复 1：实时余量/desk 扣减起步值。
                    remaining: qty,
                    charged_cents: 0,
                    repurchase: None,
                },
            );
            // 在途卖余量镜像由 run_round 挂出臂统一维护（Sol 五审：
            // 计划链子单与外部/retail 单同口径——此处再加会双计）。
            // 防御：同键重复置入=上游跳过条件失效（显式失败，铁律二）。
            assert!(
                prev.is_none(),
                "组内子单在途票重复置入：{account:?} {code:?}"
            );
            self.push_undo(GroupUndo::ChildInFlight {
                account,
                code,
                prev: None,
            });
            // Sol 整改 1：簿快照覆盖全部簿变更（install/record 亦然）。
            self.save_plan_book_undo();
            self.plan_book
                .install_execution(
                    plan_id,
                    qty,
                    price,
                    snapshot
                        .calendar
                        .before_projection()
                        .stock(code)
                        .map_err(|error| RuntimeError::ProtocolInvariant {
                            detail: error.to_string(),
                        })?
                        .current_date_first_minute_key()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "closed 计划不可建立 execution leg".to_owned(),
                        })?
                        .checked_add(u64::from(crate::observation::GAME_INTRADAY_MINUTES_PER_DAY))
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "execution leg 本股分钟日界溢出".to_owned(),
                        })?,
                )
                .unwrap_or_else(|error| panic!("组内执行腿登记失败 {account:?} {code:?}: {error}"));
            ops.push((
                plan_id,
                super::decision::PendingOp {
                    local,
                    stock,
                    side,
                    routed: RoutedPrice::Fixed(price.cents()),
                    purse_reference: price.cents(),
                    qty,
                },
            ));
        }
        Ok((ops, cancels))
    }

    /// 执行一轮：脚本计划 → 实体扣除（记逆操作）→ 分段 flush → GroupReport。
    fn run_round(
        &mut self,
        tick: u64,
        round: u32,
        desk_txs: &[Sender<super::protocol::DeskMsg>],
        up_tx: &CoordinatorSender<UpMsg>,
    ) -> Result<(), RuntimeError> {
        #[cfg(feature = "simulation-diagnostics")]
        self.round_decision_traces.clear();
        #[cfg(feature = "simulation-diagnostics")]
        let group = self.group;
        // 决策来源：内联 decide_data（批 4）或测试脚本。
        enum Pending {
            Op(PendingOp),
            RetailOp(PendingOp, Option<OpeningMotive>),
            InstitutionOp(crate::PlanId, PendingOp),
            #[cfg(feature = "simulation-diagnostics")]
            ObservedNpcOp {
                kind: crate::AccountKind,
                observed_tick: u64,
                op: PendingOp,
            },
            ExternalOp(PendingOp),
            CancelAll {
                local: LocalIdx,
                stock: StockIdx,
                #[cfg(feature = "simulation-diagnostics")]
                source: super::diagnostics::OperationSource,
            },
        }
        // D4 相位计时：决策段（decide_data 内联/测试脚本产计划）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::DecisionAndContinuation,
        );
        let mut pendings: Vec<Pending> = Vec::new();
        let mut momentum_reviews = Vec::new();
        // D3a-3：profiles 借用期内的 next_due 重排待办（undo 入账延后到
        // 借用释放——Sol 二审修复集 5 语义不变）。
        let mut pending_next_due: Vec<(LocalIdx, u64)> = Vec::new();
        let mut continuation = false;
        let mut due_npcs = 0u64;
        let mut decide_calls = 0u64;
        let mut cancel_intents_skipped = 0u64;
        let mut panic_payload: Option<String> = None;
        let mut stall: Option<Duration> = None;
        // D3b 件 3：belief 链定向撤单目标（决策块内收集，缓冲创建后下发）。
        let mut chain_cancels: Vec<(LocalIdx, StockIdx, u64)> = Vec::new();
        #[cfg(test)]
        let mut lifecycle_actions_for_test = Vec::new();
        if let Some((profiles, gap)) = &mut self.decision {
            // Continue 轮跳过普通 due 筛选（F §4.3）——只推进计划链；
            // 测试脚本路径不受限（脚本按轮定义行为，是续行注入面）。
            if round > 0 {
                let _ = (profiles, gap);
            } else {
                let snapshot =
                    self.snapshot
                        .clone()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 决策缺快照（Start 未达即 Continue？）",
                                self.group
                            ),
                        })?;
                let group_mix = (self.group as u64).wrapping_mul(0x9E3779B9);
                // 每组每轮只建一次市场视图和各股公开异动，候选账户按自身敞口与关注列表取信号。
                let shared_market = super::decision::build_market_view(&snapshot);
                let signals = crate::session::AttentionSignals::new(&shared_market).with_rhythm(
                    self.config.intraday_u_curve_enabled,
                    snapshot.calendar.phase_before(),
                    snapshot.calendar.observation_instant_before().second_of_day(),
                );
                // D3a-3：belief 位的决策链轮（observe 直调——方向 A 深移植）
                // 与 retail 的 decide_data 轮分离：due 判定+重排在 profiles
                // 借用内完成（Sol 二审修复集 5 的 undo 语义），observe 链
                // 在借用外执行（组态/簿的演进借用互斥）。
                let mut chain_due: Vec<LocalIdx> = Vec::new();
                // D5 #4 retail 链：retail 位（个人态在位+零售风格）的
                // 决策延后到借用释放（组态写回与决策档案借用互斥）。
                let mut retail_due: Vec<LocalIdx> = Vec::new();
                {
                    // ⑤a 收袋刀：due 候选源——heap 延迟删除筛选（默认）。
                    // 原全名册线性扫描 O(名册)/拍（B fixture 20000 位/组，
                    // perf 实锤 run_round 符号内 ~55-60% 为扫描面：stride
                    // 0x240 决策档流读+belief_states/chain_params/
                    // retail_style 三查询对未 due 位全部空转）。延迟删除
                    // 模式：next_due 变化点 push 新值（evaluate 重排/
                    // ForceDue/undo 恢复/构造），pop 时核验
                    // profiles[local].next_due==弹出值（陈旧项丢弃）。
                    // 等价合同（pop_due 序不变）：筛出集=={local :
                    // next_due≤tick}（不变式：∀local 当前值项在堆或已被
                    // 本轮 pop——每写点必 push；pop 仅消费 ≤tick 项）；
                    // sort by local=原全扫描处理序（RNG 流/pendings 序
                    // 逐位不变）；dedup=「每账户恰一次」（同值重复 push
                    // 容忍）。cfg(test) 全扫描对照路径承载双跑等价测试。
                    #[cfg(test)]
                    let full_scan = DUE_FILTER_FULL_SCAN.load(Ordering::Relaxed);
                    #[cfg(not(test))]
                    let full_scan = false;
                    let due_candidates: Vec<LocalIdx> = if full_scan {
                        // ⑤a 红证锚（cfg(test)）：对照路径触达=名册长/拍。
                        #[cfg(test)]
                        DUE_FILTER_TOUCHED.fetch_add(profiles.len() as u64, Ordering::Relaxed);
                        (0..profiles.len() as LocalIdx).collect()
                    } else {
                        let mut due_locals: Vec<LocalIdx> = Vec::new();
                        while let Some(&std::cmp::Reverse((due_tick, local))) = self.due_heap.peek()
                        {
                            if due_tick > tick {
                                break;
                            }
                            self.due_heap.pop();
                            #[cfg(test)]
                            DUE_FILTER_TOUCHED.fetch_add(1, Ordering::Relaxed);
                            // 延迟删除核验：弹出值≠当前 next_due=陈旧项
                            //（已被 evaluate/ForceDue/undo 改排），丢弃。
                            if profiles[local as usize].next_due == due_tick {
                                due_locals.push(local);
                            }
                        }
                        // 处理序=local 升序（与原全扫描序一致）；dedup
                        // 容忍同值重复 push（undo 恢复 push 回原值等形态）。
                        due_locals.sort_unstable();
                        due_locals.dedup();
                        due_locals
                    };
                    for local in due_candidates {
                        let participant = self.belief_states
                            .get(local as usize)
                            .and_then(Option::as_ref);
                        let belief_seeded = participant.is_some();
                        let account = &self.accounts[local as usize];
                        let watchlist = participant.map(|person| &person.watchlist);
                        let signal = signals.reaction(
                            account.attention_signal(&signals, watchlist),
                            watchlist,
                            profiles[local as usize].attention_base,
                            self.ticks_per_day,
                        );
                        // D5 #4：链位判定加链参数面——retail 位个人态在位
                        // 但无机构链参数，走 retail 链（观察+behavior 决策）。
                        let chain_params_seeded = self.root_projection.as_ref().is_some_and(|p| {
                            p.chain_params
                                .get(self.roster_offset + local as usize)
                                .is_some_and(|c| c.is_some())
                        });
                        let chain_local =
                            self.root_projection.is_some() && belief_seeded && chain_params_seeded;
                        let retail_local = self.root_projection.is_some()
                            && belief_seeded
                            && !chain_params_seeded
                            && profiles[local as usize].retail_style.is_some();
                        if chain_local || retail_local {
                            if tick < profiles[local as usize].next_due {
                                continue;
                            }
                            // D5 #2：signal-based evaluate 门（旧管线
                            // evaluate_candidate_with_signal 同式：共享续流+
                            // observe 门+wait 采样；observe=false 只重排不
                            // 决策（链轮跳过——决策频率语义与旧管线对齐，
                            // 此前均匀 gap 近似使 epoch 双轨显红）。
                            let (observes, prev_due) = super::decision::evaluate_attention(
                                &mut profiles[local as usize],
                                signal,
                                tick,
                            );
                            due_npcs += 1;
                            pending_next_due.push((local, prev_due));
                            // ⑤a：重排即 dirty 项——push 新值（延迟删除：
                            // 旧堆项留给 pop 时核验丢弃）。
                            self.due_heap.push(std::cmp::Reverse((
                                profiles[local as usize].next_due,
                                local,
                            )));
                            // P2-3e：evaluate 消费过 RNG/重排 next_due——
                            // 稀疏上行演进位标记（observe=false 也演进）。
                            self.attention_evolved.push(local);
                            if observes {
                                decide_calls += 1;
                                if chain_local {
                                    chain_due.push(local);
                                } else {
                                    retail_due.push(local);
                                }
                            }
                            continue;
                        }
                        // D5 #2：due 外判（decide_account 内判已随纯决策化
                        // 移除——调用方控制契约）。
                        if tick < profiles[local as usize].next_due {
                            continue;
                        }
                        // D5 #2：retail 同式 evaluate 门（observe=false 只
                        // 重排不决策）。
                        let (observes, prev_due) = super::decision::evaluate_attention(
                            &mut profiles[local as usize],
                            signal,
                            tick,
                        );
                        due_npcs += 1;
                        pending_next_due.push((local, prev_due));
                        // ⑤a：重排即 dirty 项——push 新值（同上链位分支）。
                        self.due_heap.push(std::cmp::Reverse((
                            profiles[local as usize].next_due,
                            local,
                        )));
                        // P2-3e：同上——稀疏上行演进位标记。
                        self.attention_evolved.push(local);
                        if observes {
                            decide_calls += 1;
                            let (ops, cancels, reviews) = decide_account_with_queue_access(
                                &mut profiles[local as usize],
                                group_mix,
                                tick,
                                local,
                                &shared_market,
                                account,
                                &self.config,
                                Some(snapshot.calendar.phase_before()),
                            );
                            for (stock, price) in reviews {
                                momentum_reviews.push((local, stock, price));
                            }
                            cancel_intents_skipped += cancels as u64;
                            self.cancel_intents_total += cancels as u64;
                            #[cfg(feature = "simulation-diagnostics")]
                            let observed_kind = if profiles[local as usize].strategy.kind
                                == crate::AccountKind::Hot
                            {
                                if let Some(projection) = self.root_projection.as_ref() {
                                    let account = projection
                                        .account_ids
                                        .get(self.roster_offset + local as usize)
                                        .copied()
                                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                                            detail: format!(
                                                "Hot 观察缺真实名册：group={group} local={local}"
                                            ),
                                        })?;
                                    if snapshot.tick != tick {
                                        return Err(RuntimeError::ProtocolInvariant {
                                            detail: format!(
                                                "Hot 观察 snapshot tick 错配：{} != {tick}",
                                                snapshot.tick
                                            ),
                                        });
                                    }
                                    self.round_decision_traces.push(
                                        super::diagnostics::GroupDecisionTrace {
                                            owner: (group, local),
                                            choice: super::diagnostics::ObservedChoice::Hot(profiles[local as usize].strategy.hot_style),
                                            kind: crate::AccountKind::Hot,
                                            record: Arc::new(
                                                crate::diagnostics::NpcDecisionTraceRecord {
                                                    account,
                                                    tick,
                                                    source_report_ids: Vec::new(),
                                                    expectation_method: None,
                                                    plan_ids: Vec::new(),
                                                    plan_changes: Vec::new(),
                                                    budget_constraints: Vec::new(),
                                                    order_ids: Vec::new(),
                                                    codes: shared_market
                                                        .stocks
                                                        .keys()
                                                        .copied()
                                                        .collect(),
                                                },
                                            ),
                                            causal_facts: vec![
                                            crate::diagnostics::causal::CausalFactKind::Decision {
                                                account,
                                            },
                                        ],
                                            plan_before: Default::default(),
                                        },
                                    );
                                    Some(crate::AccountKind::Hot)
                                } else {
                                    // 孤立协议 fixture 没有 Session 名册，不能补造来源身份。
                                    None
                                }
                            } else {
                                None
                            };
                            for op in ops {
                                #[cfg(feature = "simulation-diagnostics")]
                                if let Some(kind) = observed_kind {
                                    pendings.push(Pending::ObservedNpcOp {
                                        kind,
                                        observed_tick: tick,
                                        op,
                                    });
                                    continue;
                                }
                                pendings.push(Pending::Op(op));
                            }
                        }
                    }
                }
                // retail 的 undo 入账 + belief 位 observe 链（借用已释放）。
                for (local, prev_due) in std::mem::take(&mut pending_next_due) {
                    self.decide_calls_total += 1;
                    self.push_undo(GroupUndo::NextDue {
                        local,
                        prev: prev_due,
                    });
                }
                let information_anchors = if !chain_due.is_empty() || !retail_due.is_empty() {
                    Some(Arc::new(
                        crate::session::information_anchor::information_trading_anchors(
                            snapshot.calendar.day().day_model(),
                            snapshot.calendar.before_projection(),
                        )
                        .map_err(|error| {
                            RuntimeError::ProtocolInvariant {
                                detail: error.to_string(),
                            }
                        })?,
                    ))
                } else {
                    None
                };
                for local in chain_due {
                    let (_record, child_ops, cancels) = self.run_chain_decision(
                        local,
                        tick,
                        true,
                        Arc::clone(
                            information_anchors
                                .as_ref()
                                .expect("非空 chain_due 已准备同批 anchor"),
                        ),
                    )?;
                    #[cfg(test)]
                    lifecycle_actions_for_test.extend(_record.lifecycle_actions_for_test);
                    let mut new_plan_stocks: Vec<StockIdx> = Vec::new();
                    for (plan, op) in child_ops {
                        new_plan_stocks.push(op.stock);
                        pendings.push(Pending::InstitutionOp(plan, op));
                    }
                    chain_cancels.extend(cancels);
                    // 所有持有底仓的机构在连续竞价期均可自然开展日内做 T 降成本（即使该股同时有长期方向性 Plan），
                    // 仅避开本拍刚发出尚未 adopt order_id 的计划子单窗口，避免成交归因错配。
                    if snapshot.calendar.phase_before() == crate::TradingPhase::Continuous {
                        for op in self.emit_institution_intraday_t0_ops(
                            local,
                            tick,
                            &snapshot,
                            &new_plan_stocks,
                        )? {
                            #[cfg(feature = "simulation-diagnostics")]
                            {
                                // 做 T 使用本次机构观察，但没有母单。其持仓股可能不在长期分析候选中。
                                let trace = self.round_decision_traces.last_mut().filter(|trace| {
                                    trace.owner == (group, op.local)
                                        && trace.kind == crate::AccountKind::Inst
                                        && trace.record.tick == tick
                                }).ok_or_else(|| RuntimeError::ProtocolInvariant {
                                    detail: format!("机构做 T 缺当次观察：group={group} local={local} tick={tick}"),
                                })?;
                                let codes = &mut Arc::make_mut(&mut trace.record).codes;
                                let code = crate::StockId(u32::from(op.stock));
                                if let Err(index) = codes.binary_search(&code) {
                                    codes.insert(index, code);
                                }
                                pendings.push(Pending::ObservedNpcOp {
                                    kind: crate::AccountKind::Inst,
                                    observed_tick: tick,
                                    op,
                                });
                            }
                            #[cfg(not(feature = "simulation-diagnostics"))]
                            pendings.push(Pending::Op(op));
                        }
                    }
                }
                // D5 #4 retail 链：观察+决策+trace+经验行（组内权威）。
                // P1-B：复用本轮共享公共视图（原每轮零售位再建一次——
                // 同 snapshot 纯函数，逐位等价）。
                // P2-3a：链观察/等权聚合/behavior 价径面同样上移每轮一次
                //（原每位 build_chain_observation+聚合+paths 克隆——组线程
                // 拷贝放大主源；同轮输入逐位相同 ⇒ 等价论证同 P1-B）。
                if !retail_due.is_empty() {
                    let projection = self.root_projection.as_ref().ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 零售公共观察缺投影（retail 位分类前置已要求投影在位——结构性不可达）",
                                self.group
                            ),
                        }
                    })?;
                    let chain = build_chain_observation(
                        &self.observation_inputs,
                        &snapshot,
                        self.ticks_per_day,
                        projection.auction_ticks,
                        projection.closing_auction_ticks,
                        &self.library,
                        self.current_company_facts()?,
                    );
                    let returns: std::collections::BTreeMap<crate::StockId, Option<f64>> = chain
                        .paths
                        .iter()
                        .map(|(stock, path)| (*stock, path.thirty_minute.return_ratio))
                        .collect();
                    let thirty_minute_market =
                        crate::observation::build_equal_weight_market_observation(&returns)
                            .map_err(|e| RuntimeError::ProtocolInvariant {
                                detail: format!("组 {} 零售公共观察市场聚合失败：{e}", self.group),
                            })?;
                    let behavior = crate::behavior::BehaviorMarketObservation {
                        price_paths: chain.paths.clone(),
                        thirty_minute_market,
                    };
                    let information_anchors = information_anchors
                        .as_ref()
                        .expect("非空 retail_due 已准备同批 anchor");
                    for local in retail_due {
                        let RetailSubmission {
                            ops,
                            motive,
                            cancel,
                        } = self.run_retail_decision(
                            local,
                            tick,
                            &snapshot,
                            &shared_market,
                            &chain,
                            &behavior,
                            information_anchors,
                        )?;
                        if let Some(stock) = cancel {
                            pendings.push(Pending::CancelAll {
                                local,
                                stock,
                                #[cfg(feature = "simulation-diagnostics")]
                                source: super::diagnostics::OperationSource::RetailCancelAll,
                            });
                        }
                        for op in ops {
                            pendings.push(Pending::RetailOp(op, motive));
                        }
                    }
                }
            }
        } else {
            let plan = (self.script)(tick, round);
            panic_payload = plan.panic_payload;
            stall = plan.stall;
            continuation = plan.continuation;
            for c in &plan.cancels {
                pendings.push(Pending::CancelAll {
                    local: c.local,
                    stock: c.stock,
                    #[cfg(feature = "simulation-diagnostics")]
                    source: super::diagnostics::OperationSource::NonPlayerUnresolved,
                });
            }
            for p in &plan.places {
                pendings.push(Pending::Op(super::decision::PendingOp {
                    local: p.local,
                    stock: p.stock,
                    side: p.side,
                    routed: RoutedPrice::Fixed(p.price),
                    purse_reference: p.price,
                    qty: p.qty,
                }));
            }
        }
        // 外部注入计划（玩家意图路由，D2）：并入扣除路径（一次消费即清）。
        let external = std::mem::take(&mut self.external_pending);
        for op in external {
            pendings.push(Pending::ExternalOp(op));
        }
        // D5 终程：外部定向撤单延迟到下单 flush 之后（同批 Place+Cancel
        // 的 desk 到达序——Cancel 须晚于 Place 才能命中）。
        let external_cancels = std::mem::take(&mut self.external_cancels);
        // 计划链推进（批 6）：轮 0=根命令（空结果输入）；轮 k=按本 tick 已见
        // FillFact 推进（Continue 轮先落账再续行——staging 已在 handle_continue
        // 应用，plan_fills 随落账收集）。跨股产物并入同一扣除路径。
        let mut plans_pending = false;
        let fills = std::mem::take(&mut self.plan_fills);
        for plan in self.plans.iter_mut() {
            let step = plan.next_step(&fills);
            for op in step.ops {
                pendings.push(Pending::Op(op));
            }
            plans_pending |= step.has_more_steps;
        }
        continuation |= plans_pending;
        // step_frame 接轨前置约束① fixture 通道：一次性强制续行标记
        //（消费即清——仅驱动 Continue 轮的触发面，不改决策/落账语义）。
        #[cfg(test)]
        if self.force_continuation {
            self.force_continuation = false;
            continuation = true;
        }
        if let Some(payload) = panic_payload {
            std::panic::panic_any(payload);
        }
        if let Some(stall) = stall {
            libos::thread_facade::sleep_current(stall);
        }
        let group = self.group;
        let n_stocks = self.accounts.first().map(|a| a.shares.len()).unwrap_or(0);
        let mut buffers: Vec<Vec<DeskIn>> = vec![Vec::new(); n_stocks];
        // D3b 件 3：定向撤单路由（DeskIn::Cancel{owner, order}——与本轮
        // 下单共用分段 flush 缓冲；票保留至 Closed 实体释放——identity
        // 匹配的 release 路径已有）。
        for (local, stock, serial) in chain_cancels {
            if !self.stock_is_open(stock)? {
                continue;
            }
            buffers[stock as usize].push(DeskIn::Cancel {
                owner: (group, local),
                order: (stock, serial),
                #[cfg(feature = "simulation-diagnostics")]
                source: super::diagnostics::OperationSource::InstitutionCancel,
            });
        }
        let mut buffered = 0usize;
        for (local, stock, price) in momentum_reviews {
            if self.stock_is_open(stock)? {
                buffers[stock as usize].push(DeskIn::CancelBidsBelow {
                    owner: (group, local),
                    price,
                });
                buffered += 1;
            }
        }
        let mut external_cancel_buffer: Vec<(LocalIdx, super::StockIdx, u64)> = external_cancels;
        let mut ops_sent = if round == 0 {
            self.send_issuer_repurchase(desk_txs)?
        } else {
            0
        };
        // D4 相位计时：账户校验段（purse/持仓扣除+在途登记）。
        crate::verification_evidence::enter_phase(
            crate::session::pipeline::TickPhase::AccountValidation,
        );
        // 对齐撤单先于下单（同批次 FIFO；脚本顺序保证）。
        for pending in &pendings {
            let Pending::CancelAll {
                local,
                stock,
                #[cfg(feature = "simulation-diagnostics")]
                source,
            } = *pending else {
                continue;
            };
            if !self.stock_is_open(stock)? {
                self.round_rejections.push(super::DeskReceipt {
                    order: (stock, 0),
                    owner: (group, local),
                    kind: super::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            let active = self.accounts[local as usize].foreign_active[stock as usize];
            if active > 0 {
                buffers[stock as usize].push(DeskIn::CancelAll {
                    owner: (group, local),
                    #[cfg(feature = "simulation-diagnostics")]
                    source,
                });
                buffered += 1;
            }
        }
        for pending in &pendings {
            let p = match pending {
                Pending::Op(op) | Pending::RetailOp(op, _) | Pending::InstitutionOp(_, op) => *op,
                Pending::ExternalOp(op) => *op,
                #[cfg(feature = "simulation-diagnostics")]
                Pending::ObservedNpcOp { op, .. } => *op,
                _ => continue,
            };
            #[cfg(feature = "simulation-diagnostics")]
            let source = match pending {
                Pending::RetailOp(..) => super::diagnostics::OperationSource::ObservedNpc {
                    kind: crate::AccountKind::Retail,
                    observed_tick: tick,
                },
                Pending::ExternalOp(_) => super::diagnostics::OperationSource::PlayerExternal,
                Pending::InstitutionOp(plan, _) => {
                    super::diagnostics::OperationSource::InstitutionPlan {
                        plan: *plan,
                        observed_tick: tick,
                    }
                }
                Pending::ObservedNpcOp {
                    kind,
                    observed_tick,
                    ..
                } => super::diagnostics::OperationSource::ObservedNpc {
                    kind: *kind,
                    observed_tick: *observed_tick,
                },
                _ => super::diagnostics::OperationSource::NonPlayerUnresolved,
            };
            let motive = match pending {
                Pending::RetailOp(_, motive) => *motive,
                Pending::InstitutionOp(id, _)
                    if self.snapshot.as_ref().is_some_and(|s| {
                        s.calendar.phase_before() == crate::TradingPhase::CallAuction
                    }) =>
                {
                    let plan = self.plan_book.plan(*id).expect("机构子单引用当前计划");
                    Some(OpeningMotive::Plan {
                        account: plan.account(),
                        opinion: plan.opinion(),
                    })
                }
                _ => None,
            };
            let owner = (group, p.local);
            if !self.stock_is_open(p.stock)? {
                self.round_rejections.push(super::DeskReceipt {
                    order: (p.stock, 0),
                    owner,
                    kind: super::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            // Sol 复审修复 3（校验顺序）：竞价相位×市价门禁**先于**资源
            // 校验——保证相位显式回执可达（资源不足不误吞相位拒收；
            // 对齐旧管线相位门禁在市场层入口的次序）。相位基准
            // phase_at(tick−1)（与 desk 受理同窗——D5 off-by-one 口径）。
            if matches!(p.routed, super::protocol::RoutedPrice::Market) {
                let snapshot =
                    self.snapshot
                        .as_ref()
                        .ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: "市价准入缺同拍 snapshot".to_owned(),
                        })?;
                let in_auction = matches!(
                    snapshot.calendar.phase_before(),
                    crate::TradingPhase::CallAuction | crate::TradingPhase::ClosingAuction
                );
                if in_auction {
                    self.skipped_orders += 1;
                    self.round_rejections.push(super::DeskReceipt {
                        order: (p.stock, 0),
                        owner,
                        kind: super::ReceiptKind::AuctionLimitOrderRequired,
                    });
                    continue;
                }
            }
            match p.side {
                Side::Buy => {
                    // purse = 最坏情况对价 + 佣金上限 + 过户费上限（F §1.5；
                    // `fees.rs buy_purse_limit`，与现引擎预留同口径。符号价/市价
                    // 的最坏情况 = 日涨停（`purse_reference`，F §1.5）。
                    let purse = buy_purse_limit(
                        &self.config,
                        Money::from_cents(p.purse_reference.max(1)),
                        p.qty,
                        Money::ZERO,
                    )
                    .map_err(|e| RuntimeError::ProtocolInvariant {
                        detail: format!("组 {group} purse 计算失败：{e:?}"),
                    })?
                    .cents();
                    let acct = self.acct_mut(p.local)?;
                    if acct.cash < purse {
                        // 严格所有权：在途退款未到账 ⇒ skip（不部分执行）。
                        // Sol 复审修复 2：计数不替代玩家回执——显式
                        // InsufficientCash 进本轮回执流。
                        self.skipped_orders += 1;
                        self.round_rejections.push(super::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: super::ReceiptKind::InsufficientCash,
                        });
                        continue;
                    }
                    acct.cash -= purse;
                    acct.foreign_active[p.stock as usize] += 1;
                    // Sol 五审：在途买占用镜像（全部买单——公开现金口径
                    // 的加回面；成交/退款由 apply_staging 实体驱动减）。
                    acct.buy_purse_held_cents += purse;
                    self.push_undo(GroupUndo::Cash {
                        local: p.local,
                        delta: -purse,
                    });
                    self.push_undo(GroupUndo::BuyPurseHeld {
                        local: p.local,
                        delta: purse,
                    });
                    self.push_undo(GroupUndo::ForeignActive {
                        local: p.local,
                        stock: p.stock,
                        delta: 1,
                    });
                    buffers[p.stock as usize].push(DeskIn::Place {
                        player_order: matches!(pending, Pending::ExternalOp(_)),
                        motive,
                        owner,
                        side: p.side,
                        price: p.routed,
                        qty: p.qty,
                        purse,
                        #[cfg(feature = "simulation-diagnostics")]
                        source,
                    });
                    buffered += 1;
                }
                Side::Sell => {
                    let lot = u64::from(self.lot);
                    let acct = self.acct_mut(p.local)?;
                    let sellable = acct.sellable(p.stock);
                    if p.qty > sellable {
                        // 含 T+1：当日买入不可卖。Sol 复审修复 2：显式
                        // InsufficientShares 回执（计数不替代玩家结果）。
                        self.skipped_orders += 1;
                        self.round_rejections.push(super::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: super::ReceiptKind::InsufficientShares,
                        });
                        continue;
                    }
                    // 零股须一次性卖出：非整手数量只允许恰好等于全部可卖零头。
                    if p.qty % lot != 0 && p.qty != sellable {
                        self.skipped_orders += 1;
                        self.round_rejections.push(super::DeskReceipt {
                            order: (p.stock, 0),
                            owner,
                            kind: super::ReceiptKind::NotRoundLot,
                        });
                        continue;
                    }
                    // D3a-3 收口：卖出扣除后持仓归零=所有权已转移（挂单在
                    // 途）——session 条目保留（曾持有），组侧置曾持有位
                    // （观察面 held 集等价；undo 冲回——入账延后到借用
                    // 释放）。
                    let mut ever_flip: Option<bool> = None;
                    {
                        let slot = &mut acct.shares[p.stock as usize];
                        *slot -= p.qty;
                        let now_ever = *slot == 0;
                        let prev_ever = acct.ever_held[p.stock as usize];
                        if prev_ever != now_ever {
                            acct.ever_held[p.stock as usize] = now_ever;
                            ever_flip = Some(prev_ever);
                        }
                    }
                    acct.foreign_active[p.stock as usize] += 1;
                    // Sol 五审：在途卖余量镜像（全部卖单——公开持仓
                    // "在手+在途"口径；成交/退款实体驱动减）。
                    acct.pending_sell_qty[p.stock as usize] += p.qty;
                    self.push_undo(GroupUndo::Shares {
                        local: p.local,
                        stock: p.stock,
                        delta: -i128::from(p.qty),
                    });
                    self.push_undo(GroupUndo::ForeignActive {
                        local: p.local,
                        stock: p.stock,
                        delta: 1,
                    });
                    self.push_undo(GroupUndo::PendingSell {
                        local: p.local,
                        stock: p.stock,
                        delta: i128::from(p.qty),
                    });
                    if let Some(prev) = ever_flip {
                        self.push_undo(GroupUndo::EverHeld {
                            local: p.local,
                            stock: p.stock,
                            prev,
                        });
                    }
                    buffers[p.stock as usize].push(DeskIn::Place {
                        player_order: matches!(pending, Pending::ExternalOp(_)),
                        motive,
                        owner,
                        side: p.side,
                        price: p.routed,
                        qty: p.qty,
                        purse: 0,
                        #[cfg(feature = "simulation-diagnostics")]
                        source,
                    });
                    buffered += 1;
                }
            }
            if buffered >= self.chunk {
                ops_sent += flush_buffers(&mut buffers, desk_txs, tick, round, group, false)?;
                buffered = 0;
            }
        }
        // 外部定向撤单在下单 flush 之后（同批 Place+Cancel 的 desk 到达
        // 序——Cancel 晚于 Place 才能命中簿内单）。
        for (local, stock, serial) in std::mem::take(&mut external_cancel_buffer) {
            if !self.stock_is_open(stock)? {
                self.round_rejections.push(super::DeskReceipt {
                    order: (stock, 0),
                    owner: (group, local),
                    kind: super::ReceiptKind::ExchangeClosed,
                });
                continue;
            }
            buffers[stock as usize].push(DeskIn::Cancel {
                owner: (group, local),
                order: (stock, serial),
                #[cfg(feature = "simulation-diagnostics")]
                source: super::diagnostics::OperationSource::PlayerExternal,
            });
        }
        #[cfg(test)]
        if let Some((from, to, witness, after_final_flush)) = self.misroute_ops_once_for_test.take()
        {
            if from == to || usize::from(from) >= buffers.len() || usize::from(to) >= buffers.len()
            {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试错路由要求两个不同合法证券".to_owned(),
                });
            }
            let ops = std::mem::take(&mut buffers[usize::from(from)]);
            if ops.is_empty() {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试错路由缺少真实非空最终缓冲，须缩小请求数或增大 chunk".to_owned(),
                });
            }
            witness
                .send(super::protocol::MisroutedOpsForTest {
                    tick,
                    round,
                    source_stock: from,
                    target_stock: to,
                    ops: ops.clone(),
                    accounts: self.accounts.clone(),
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: "测试错路由见证接收方已退出".to_owned(),
                })?;
            // 有界同步只固定目标故障前的真实发送因果；不能用 sleep 猜测另一组已发送。
            after_final_flush
                .recv_timeout(Duration::from_millis(1000))
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "测试错路由等待另一组 final-flush-sent 超过1000ms或断连：{error}"
                    ),
                })?;
            buffers[usize::from(to)].extend(ops);
        }
        #[cfg(test)]
        if let Some((stock, witness, after_final_flush)) = self.disconnected_flush_for_test.take() {
            let ops = buffers
                .get(usize::from(stock))
                .expect("测试断连证券索引合法");
            if ops.is_empty() {
                return Err(RuntimeError::ProtocolInvariant {
                    detail: "测试断连缺少真实扣资后的非空最终缓冲".to_owned(),
                });
            }
            witness
                .send(super::protocol::GroupFlushWitnessForTest {
                    tick,
                    round,
                    stock,
                    ops: ops.clone(),
                    accounts: self.accounts.clone(),
                })
                .map_err(|_| RuntimeError::SendFailed {
                    detail: "测试断连见证接收方已退出".to_owned(),
                })?;
            // 另一组先真实发齐 final，避免本组失败清场关闭其仍在使用的健康 sender。
            after_final_flush
                .recv_timeout(Duration::from_millis(1000))
                .map_err(|error| RuntimeError::ProtocolInvariant {
                    detail: format!(
                        "测试断连等待另一组 final-flush-sent 超过1000ms或断连：{error}"
                    ),
                })?;
        }
        // 名册末尾：每股发 final_flush 空批作为本组本轮提交标记（可空）。
        ops_sent += flush_buffers(&mut buffers, desk_txs, tick, round, group, true)?;
        #[cfg(test)]
        if let Some(sent) = self.final_flush_sent_once_for_test.take() {
            sent.send(()).map_err(|_| RuntimeError::SendFailed {
                detail: "测试 final-flush-sent 接收方已退出".to_owned(),
            })?;
        }
        // P2-2（视图内生战役）跨轮保留机制：pending 在首轮构建时并入
        // dirty（消费一次、随 dirty 跨轮到 Seal——跨 Start 注入窗口语义
        // 保持）；dirty 在 Continue 轮间不清（清点在 Start）→ Seal 分片
        // 天然含全部轮的演进位。
        // P1-2（Sol 复核）：分片构建点自报告（决策相）迁移到 Seal
        //（apply_deferred 后——含清仓经历转移行），报告不再携带。
        let pending_belief = std::mem::take(&mut self.belief_pending_dirty);
        for local in pending_belief {
            if let Some(flag) = self.belief_dirty.get_mut(local as usize) {
                *flag = true;
            }
        }
        let report = GroupReport {
            #[cfg(test)]
            lifecycle_actions_for_test,
            #[cfg(feature = "simulation-diagnostics")]
            decision_traces: std::mem::take(&mut self.round_decision_traces),
            group,
            tick,
            round,
            ops_sent,
            skipped: self.skipped_orders,
            continuation,
            committed_hash: self.committed_hash,
            due_npcs,
            decide_calls,
            cancel_intents_skipped,
            // 组端业务拒绝（Sol 复审修复 2）：本轮排空上行——Abort 重跑
            // 时由校验路径重新产生（run_round 起点清零）。
            rejections: std::mem::take(&mut self.round_rejections),
        };
        up_tx
            .send(UpMsg::GroupReport(report))
            .map_err(|_| RuntimeError::SendFailed {
                detail: format!("组 {group} GroupReport 发送失败"),
            })
    }

    /// P1-2（Sol 复核阻断）：belief 稀疏分片构建（dirty 在册位——P2-2a
    /// 语义）。构建点=Seal 的 apply_deferred 之后（含清仓经历转移行；
    /// 此前随 GroupReport 决策相构建早于延迟相，终轮清仓后发布/session
    /// 仍留持仓经历——fault2051 形态）。
    fn belief_shard_from_dirty(
        &self,
    ) -> Vec<(super::LocalIdx, super::world::BeliefParticipantSnapshot)> {
        self.belief_states
            .iter()
            .zip(self.belief_dirty.iter())
            .enumerate()
            .filter_map(|(i, (slot, dirty))| {
                (*dirty)
                    .then(|| slot.as_ref().map(|s| (i as super::LocalIdx, s.clone())))
                    .flatten()
            })
            .collect()
    }

    /// 期末上交。
    fn final_state(&self) -> GroupFinalState {
        GroupFinalState {
            #[cfg(test)]
            plan_book_for_test: self.plan_book.clone(),
            group: self.group,
            // 低频（shutdown 一次）：展开为值（Arc COW 的分片收益在
            // SealAck 高频面——此处保持协议形状）。
            accounts: self.accounts.iter().map(|a| (**a).clone()).collect(),
            skipped_orders: self.skipped_orders,
            decide_calls_total: self.decide_calls_total,
            cancel_intents_total: self.cancel_intents_total,
            state_hash: self.state_hash(),
            committed_hash: self.committed_hash,
            seal_handle_ns: self.seal_handle_ns,
            seal_drain_batches: self.seal_drain_batches,
            seal_wait_batches: self.seal_wait_batches,
            seal_deferred_ns: self.seal_deferred_ns,
            seal_shard_ns: self.seal_shard_ns,
            observed: self.observed.clone(),
        }
    }
}

/// D3b 件 4：组线程复审宿主（PlanReviewHost 的组内实现——输入全部
/// 组权威：账户（成本基/T+1/在途）、belief 簿（experience/policy）、
/// 快照行情、观察基分钟序列、投影策略面）。接线于 run_chain_decision
/// （observe 之后、开仓循环之前）；quiet 门控校准=apply_lifecycle_action
/// 内的 record_review（session 每动作前同式记录，比对 last_review_* 基线）。
struct GroupReviewHost<'a> {
    state: &'a GroupState,
    local: LocalIdx,
    // 复审上下文保留显式账户身份，当前 PlanReviewHost 方法暂不读取。
    _account: crate::AccountId,
    market: crate::strategy::MarketView,
    /// 复审时点 belief（observe 输出——复审的 assessments 与行为面同源；
    /// belief_states 是 observe 前旧态，session 版复审定在 observe 后原地
    /// 演进的 belief 上，时点必须对齐）。
    belief: &'a crate::strategy::BeliefBook,
    /// 复审时点 information（同上——acquired 计数与 observe 后状态一致）。
    information: &'a crate::information::NpcInformationState,
    /// 复审时刻的分钟收盘（observation_inputs 预转换——run_chain_decision
    /// 组装时映射复审候选股；价格路径观察输入）。
    minutes_by_code:
        std::collections::BTreeMap<crate::StockId, Vec<crate::observation::MarketMinuteClose>>,
    /// 复审时刻（ExperienceMoment 组装——快照 civil+市场分钟）。
    moment: crate::experience::ExperienceMoment,
}

impl<'a> crate::session::PlanReviewHost for GroupReviewHost<'a> {
    fn urgency_at_view(
        &self,
        plan: &crate::plans::TradingPlan,
        return_30min_bp: Option<i32>,
        return_1min_bp: Option<i32>,
    ) -> (
        crate::plans::UrgencyAssessment,
        crate::plans::urgency::risk::RiskUrgencyAssessment,
    ) {
        group_urgency_at_view(
            &self
                .state
                .accounts
                .iter()
                .map(std::sync::Arc::as_ref)
                .collect::<Vec<_>>(),
            self.belief,
            self.state.root_projection.as_ref().expect("复审位投影在"),
            self.local,
            &self.market,
            &self.moment,
            self.state
                .stock_trading_day(*plan.code())
                .expect("复审本股时钟合法")
                .expect("closed 证券不得复审"),
            plan,
            return_30min_bp,
            return_1min_bp,
        )
    }
    fn review_facts(&self, _account: crate::AccountId, code: &crate::StockId) -> (Money, u32) {
        let price = self
            .market
            .stocks
            .get(code)
            .map(|v| v.last_price)
            .unwrap_or_else(|| panic!("组内复审缺股 {code:?} 行情"));
        // acquired 数：issuer 记录计数（group_review_acquired——session
        // plan_review_facts 同式：股→发行人→information 记录；复审时点
        // 的 observe 输出面）。
        let acquired = group_review_acquired(
            self.state
                .current_company_facts()
                .expect("复审位需要 current CompanyReadFacts"),
            self.information,
            code,
        );
        (price, acquired)
    }
    fn review_resources(
        &self,
        _account: crate::AccountId,
        code: &crate::StockId,
    ) -> crate::plans::ReviewResources {
        let acct = &self.state.accounts[self.local as usize];
        let idx = code.0 as usize;
        crate::plans::ReviewResources {
            cash: Money::from_cents(acct.cash),
            frozen_cash: crate::money::Money::ZERO,
            held_qty: account_held_qty(acct, idx),
            t1_locked: acct.frozen_today.get(idx).copied().unwrap_or(0),
        }
    }
    fn child_cancellable_now(&self) -> bool {
        // Start 的 tick 是本拍结束序号。盘前最后一拍不能提前释放仍在簿中的子单。
        self.state
            .snapshot
            .as_ref()
            .expect("机构复审须有当前拍的 Calendar")
            .calendar
            .phase_before()
            == crate::TradingPhase::Continuous
    }
    fn initial_urgency(
        &self,
        direction: Side,
        confidence_bp: u32,
        horizon: u32,
    ) -> crate::plans::Urgency {
        let style = self.belief_style();
        initial_group_urgency(
            direction,
            confidence_bp,
            horizon,
            style,
            &self
                .state
                .root_projection
                .as_ref()
                .expect("复审位投影在")
                .urgency_policy,
        )
    }
    fn minute_closes(&self, code: &crate::StockId) -> &[crate::observation::MarketMinuteClose] {
        // 组内等价：observation_inputs 的分钟序列预转换（与 build_
        // observations 同式 c.max(1)——字段不得分叉）；非候选股兜底
        // 空切片（session 版 get().unwrap_or(&[]) 同式）。
        self.minutes_by_code
            .get(code)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
    fn belief_style(&self) -> Option<crate::strategy::InstitutionStyle> {
        // 复审时点面（observe 输出——与宿主其余面同源；profile 冻结故
        // 与 belief_states 旧态值恒同，时点统一消分叉面）。
        match self.belief.profile() {
            crate::strategy::StrategyProfile::Institution(style) => Some(*style),
            _ => None,
        }
    }
    fn phase_continuous(&self) -> bool {
        self.child_cancellable_now()
    }
    fn urgency_policy(&self) -> &crate::plans::UrgencyPolicy {
        &self
            .state
            .root_projection
            .as_ref()
            .expect("复审位投影在")
            .urgency_policy
    }
    fn institution_behavior(
        &self,
        belief: &crate::strategy::BeliefBook,
        code: &crate::StockId,
        paused: Option<crate::plans::PauseReason>,
    ) -> crate::session::InstitutionBehavior {
        group_institution_behavior(
            &self
                .state
                .accounts
                .iter()
                .map(std::sync::Arc::as_ref)
                .collect::<Vec<_>>(),
            self.local,
            &self.market,
            &self.moment,
            belief,
            code,
            paused,
        )
    }
    fn max_holdable_shares(&self, code: &crate::StockId) -> u64 {
        group_max_holdable_shares(
            self.state
                .current_company_facts()
                .expect("复审位需要 current CompanyReadFacts"),
            code,
        )
    }
}

/// 机构行为评估（组内输入组装：policy/experience/成本基/现价/时刻——
/// 复审宿主与开仓后复评共用；与 session `institution_behavior` 同式：
/// cost_price 自组账目推导（D3a-2c 件1 投影对账背书）、account_risk 面
/// 同式 belief 权威。参数=组账户切片（开仓循环在簿可变借用旁调用）。
// Seal 攻顶 A-1：借用视图（&[&GroupAccount]——Arc 解引用数组，调用点
// 指针收集零值拷贝；体内字段访问经 &GroupAccount 自动 deref，语义不变）。
fn group_institution_behavior(
    accounts: &[&GroupAccount],
    local: LocalIdx,
    market: &crate::strategy::MarketView,
    moment: &crate::experience::ExperienceMoment,
    belief: &crate::strategy::BeliefBook,
    code: &crate::StockId,
    paused: Option<crate::plans::PauseReason>,
) -> crate::session::InstitutionBehavior {
    let price = market
        .stocks
        .get(code)
        .map(|v| v.last_price)
        .unwrap_or_else(|| panic!("组内行为评估缺股 {code:?} 行情"));
    institution_behavior_at_price(
        accounts[local as usize],
        moment,
        belief,
        code,
        paused,
        price,
    )
}

/// 母单复审与底仓交易共用本人风险、成交经历和含在途卖量的成本。
fn institution_behavior_at_price(
    acct: &GroupAccount,
    moment: &crate::experience::ExperienceMoment,
    belief: &crate::strategy::BeliefBook,
    code: &crate::StockId,
    paused: Option<crate::plans::PauseReason>,
    price: Money,
) -> crate::session::InstitutionBehavior {
    let policy = belief
        .institution_policy()
        .expect("机构 belief 簿有冻结行为策略");
    let experience = belief.experience();
    let idx = code.0 as usize;
    // 成本信号与持仓同源：含账户级在途卖余量，否则纯在途/部分在途时
    // 分母缩水会放大成本收益信号。
    let cost = crate::account::Position::from_restored_parts(
        account_held_qty(acct, idx),
        acct.frozen_today.get(idx).copied().unwrap_or(0),
        acct.invested_cents.get(idx).copied().unwrap_or(0),
        acct.recovered_cents.get(idx).copied().unwrap_or(0),
    )
    .cost_price()
    .filter(|c| c.cents() > 0);
    crate::session::assess_institution_behavior(
        policy,
        experience,
        code,
        cost,
        price,
        *moment,
        paused,
        if belief.institution_account_risk_paused() {
            Some(true)
        } else {
            experience.peak_equity.map(|_| false)
        },
    )
    .expect("组内机构行为评估失败")
}

/// 组内机构账户风险观察（组权威账户 + 在途票）。
///
/// 风险持仓 qty 与权益读面必须同一口径：组 shares 在下单时已实扣在途卖
/// 单量，故持仓 qty = 在手 + `pending_sell_qty`（账户级实时未成交余量，
/// 覆盖计划链票与外部/无票卖单）。只读 shares 会让同一份观察“权益含在途、
/// 持仓不含在途”，把回撤放大、仓位权重压小；纯在途股（shares==0）同样
/// 入观察。真清仓（qty==0）不构造零量 `RiskPositionInput`。
///
/// 复杂度：每股 O(1) 读镜像，总计 O(股票数)；只在计划复审/报价点调用，
/// 不进入逐 tick 全员热路径。
fn account_risk_observation_at_view(
    acct: &GroupAccount,
    market: &crate::strategy::MarketView,
    experience: &crate::experience::RetailExperienceState,
    peak: crate::money::Money,
) -> crate::observation::AccountRiskObservation {
    // 权益与持仓共用一遍扫描：缺行情与估值溢出在权益读面显式失败，
    // 不为持仓面另造默认价。
    let mut positions: std::collections::BTreeMap<
        crate::StockId,
        crate::observation::RiskPositionInput,
    > = std::collections::BTreeMap::new();
    let equity = for_each_held_position(acct, market, |code, qty, price| {
        let idx = code.0 as usize;
        positions.insert(
            code,
            crate::observation::RiskPositionInput {
                qty,
                cost_price: crate::account::Position::from_restored_parts(
                    qty,
                    acct.frozen_today[idx],
                    acct.invested_cents[idx],
                    acct.recovered_cents[idx],
                )
                .cost_price()
                .filter(|cost| cost.cents() > 0),
                last_price: price,
                peak_price_since_entry: experience
                    .stocks
                    .get(&code)
                    .and_then(|stock| stock.peak_price_since_entry)
                    .map(|observed| observed.max(price)),
            },
        );
    });
    crate::observation::build_account_risk_observation(
        crate::money::Money::from_cents(cash_with_pending_at(acct)),
        &positions,
        experience.reference_equity,
        Some(peak.max(equity)),
    )
    .expect("组内机构风险观察构建失败")
}

fn group_reduction_risk_at_view(
    acct: &GroupAccount,
    belief: &crate::strategy::BeliefBook,
    market: &crate::strategy::MarketView,
    plan: &crate::plans::TradingPlan,
    policy: &crate::plans::UrgencyPolicy,
) -> crate::plans::urgency::risk::RiskUrgencyAssessment {
    use crate::plans::urgency::risk::{assess_existing_reduction_urgency, RiskUrgencyAssessment};
    // 风险观察/权益读面统一使用账户级在途卖余量镜像。
    let experience = belief.experience();
    match experience.peak_equity {
        None => RiskUrgencyAssessment::Unavailable {
            reason: "no own-observed institution equity peak".to_owned(),
        },
        Some(peak) => {
            let observed = account_risk_observation_at_view(acct, market, experience, peak);
            // 在途卖余量仍属可减仓位：纯在途股不得因 shares==0 被排除，
            // 否则自有减仓计划拿不到风险回撤紧迫度。
            let held = account_held_qty(acct, plan.code().0 as usize);
            let reducing = plan.direction() == Side::Sell
                && plan.remaining_share_qty().is_some_and(|qty| qty > 0)
                && held > 0;
            assess_existing_reduction_urgency(reducing, &observed, policy)
                .expect("组内计划风险紧迫度失败")
        }
    }
}

/// 组内报价/复审期紧迫度+风险评估（session `plan_execution_urgency_at_
/// view` 的组内等价——字段级显式参数：开仓后复评在簿可变借用旁调用，
/// 经宿主委托或直接传字段）。
#[allow(clippy::too_many_arguments)]
fn group_urgency_at_view(
    accounts: &[&GroupAccount],
    belief: &crate::strategy::BeliefBook,
    projection: &std::sync::Arc<super::world::RootProjection>,
    local: LocalIdx,
    market: &crate::strategy::MarketView,
    moment: &crate::experience::ExperienceMoment,
    stock_day: u64,
    plan: &crate::plans::TradingPlan,
    return_30min_bp: Option<i32>,
    return_1min_bp: Option<i32>,
) -> (
    crate::plans::UrgencyAssessment,
    crate::plans::urgency::risk::RiskUrgencyAssessment,
) {
    use crate::plans::urgency::risk::RiskUrgencyAssessment;
    use crate::plans::UrgencyInputs;
    let risk = group_reduction_risk_at_view(
        accounts[local as usize], belief, market, plan, &projection.urgency_policy,
    );
    let (risk_reduction_active, account_drawdown_bp) = match &risk {
        RiskUrgencyAssessment::Assessed {
            risk_reduction_active,
            account_drawdown_bp,
            ..
        } => (*risk_reduction_active, *account_drawdown_bp),
        RiskUrgencyAssessment::Unavailable { .. } => (false, None),
    };
    let behavior = group_institution_behavior(
        accounts,
        local,
        market,
        moment,
        belief,
        plan.code(),
        match plan.status() {
            crate::plans::PlanStatus::Paused { reason } => Some(reason),
            _ => None,
        },
    );
    let style = match belief.profile() {
        crate::strategy::StrategyProfile::Institution(style) => Some(style),
        _ => None,
    };
    let inputs = UrgencyInputs {
        side: plan.direction(),
        return_30min_bp,
        return_1min_bp,
        risk_pressure_pause: plan.direction() == Side::Buy
            && behavior.risk_pressure_pause == Some(true),
        adverse_selection_pause: plan.direction() == Side::Buy && behavior.adverse_selection_pause,
        risk_reduction_active,
        account_drawdown_bp,
        remaining_trading_days: u32::try_from(
            plan.last_valid_trading_day().saturating_sub(stock_day),
        )
        .expect("live plan remaining days fit its u32 horizon"),
        confidence_bp: plan.confidence_bp(),
        style: match style {
            Some(crate::strategy::InstitutionStyle::DeepValue) => {
                crate::plans::PatienceStyle::DeepValue
            }
            _ => crate::plans::PatienceStyle::Other,
        },
    };
    let mut urgency = crate::plans::assess_urgency(&inputs, &projection.urgency_policy)
        .expect("组内计划紧迫度评估失败");
    if style == Some(&crate::strategy::InstitutionStyle::ActiveTrader)
        && urgency.reason == crate::plans::UrgencyReason::HorizonDeadline
    {
        urgency.urgency = crate::plans::Urgency::Normal;
        urgency.reason = crate::plans::UrgencyReason::DefaultNormal;
    }
    (urgency, risk)
}

/// 复审仅统计本人已获知材料；发行人身份来自当前共同事实。
fn group_review_acquired(
    facts: &crate::company::CompanyReadFacts,
    information: &crate::information::NpcInformationState,
    code: &crate::StockId,
) -> u32 {
    let company = facts
        .issuer_of_stock(*code)
        .unwrap_or_else(|error| panic!("组内复审缺发行人 {code:?}: {error:?}"));
    u32::try_from(information.company_acquired_count(&company))
        .expect("publication ids fit in u32")
}

/// 当前总股本保持 u64（ADR-0049 Phase 2b：策略执行数量上限同步升级至 u64）。
fn group_max_holdable_shares(
    facts: &crate::company::CompanyReadFacts,
    code: &crate::StockId,
) -> u64 {
    let issuer = facts
        .issuer_of_stock(*code)
        .unwrap_or_else(|error| panic!("组内持仓上限缺发行人 {code:?}: {error:?}"));
    let (_, shares) = facts
        .company_spec(&issuer)
        .unwrap_or_else(|error| panic!("组内持仓上限缺公司 {issuer:?}: {error:?}"));
    shares
}

/// 组簿反手阈值（D3b 件 3 辅助——plan_book.policy() 的只读便捷）。
fn plan_book_policy_reverse_threshold(state: &GroupState) -> i32 {
    state.plan_book.policy().reverse_revision_threshold_bp
}

impl GroupState {
    /// 底仓交易独立于母单记账，但须使用本次观察更新后的风险记忆。
    /// 暂停期间不追加买入，不强制卖出；卖出仍限于实际可卖股数。
    fn emit_institution_intraday_t0_ops(
        &self,
        local: LocalIdx,
        tick: u64,
        snapshot: &TickSnapshot,
        new_plan_stocks: &[StockIdx],
    ) -> Result<Vec<PendingOp>, RuntimeError> {
        use crate::strategy::Rng;
        let missing = |field: &str| RuntimeError::ProtocolInvariant {
            detail: format!(
                "机构底仓交易缺{field}：group={} local={local} tick={tick}",
                self.group
            ),
        };
        let acct = self
            .accounts
            .get(local as usize)
            .ok_or_else(|| missing("账户"))?;
        let projection = self
            .root_projection
            .as_ref()
            .ok_or_else(|| missing("名册"))?;
        let account_id = *projection
            .account_ids
            .get(self.roster_offset + local as usize)
            .ok_or_else(|| missing("AccountId"))?;
        let belief = &self
            .belief_states
            .get(local as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| missing("信念簿"))?
            .belief;
        if belief.npc() != account_id || belief.institution_policy().is_none() {
            return Err(RuntimeError::ProtocolInvariant {
                detail: format!("机构底仓交易信念簿与名册不符：{account_id:?} tick={tick}"),
            });
        }
        // 与其他策略分流，同一账户不因线程分组与组内座次变化而改抽样。
        let personal_seed = crate::session::npc_rng_seed(
            projection.session_seed ^ u64::from_le_bytes(*b"inst-t0!"),
            tick,
            account_id,
        );
        let clock = snapshot.calendar.before_projection();
        let moment = crate::experience::ExperienceMoment {
            civil_date: snapshot.civil_date,
            market_minute: clock.completed_shared_minute_count(),
            trading_day: clock.completed_shared_session_count(),
        };
        let lot = u64::from(self.lot.max(1));
        let mut ops = Vec::new();
        let mut remaining_cash = acct.cash.max(0);
        for (stock_idx, view) in snapshot.stocks.iter().enumerate() {
            let observation_price = view.observation_price();
            let held = acct.shares.get(stock_idx).copied().unwrap_or(0);
            if held < lot || observation_price <= 0 || view.last_close <= 0 {
                continue;
            }
            if !self.stock_is_open(stock_idx as StockIdx)? {
                continue;
            }
            // 允许在已有长期 Plan 的股票上同步做 T 降成本；仅避开本拍刚提交或尚未 adopt order_id 的
            // 计划子单窗口（1 拍），一旦计划子单已确定 order_id，成交会按 order_id 精确路由互不干扰。
            let code = crate::StockId(stock_idx as u32);
            if new_plan_stocks.contains(&(stock_idx as StockIdx))
                || self
                    .child_in_flight
                    .get(&(account_id, code))
                    .is_some_and(|ticket| ticket.order_id.is_none())
            {
                continue;
            }
            let plan = self.plan_book.active_investor_plan(account_id, &code);
            let paused = plan.and_then(|p| match p.status() {
                crate::plans::PlanStatus::Paused { reason } => Some(reason),
                _ => None,
            });
            let behavior = institution_behavior_at_price(
                acct,
                &moment,
                belief,
                &code,
                paused,
                Money::from_cents(observation_price),
            );
            // 紧迫计划只禁止新增反向底仓单，不改已申报订单和母单余量。
            let urgent_side = plan
                .filter(|p| {
                    p.status() == crate::plans::PlanStatus::Active
                        && p.urgency() == crate::plans::Urgency::Urgent
                })
                .map(crate::plans::TradingPlan::direction);
            let buy_paused = paused.is_some()
                || urgent_side == Some(Side::Sell)
                || behavior.risk_pressure_pause == Some(true)
                || behavior.adverse_selection_pause;
            // 游戏假设：与本人正在执行的方向相反时，信心越强越愿意等待更好的报价。
            // 只折减主动成交意愿，保留原有被动报价与持仓、资金约束。
            let crossing_probability = |side: Side| {
                let opposing = plan.filter(|p| {
                    p.status() == crate::plans::PlanStatus::Active && p.direction() != side
                });
                opposing.map_or(0.60, |p| {
                    0.60 * (1.0 - f64::from(p.confidence_bp()) / 10_000.0)
                })
            };
            let mut qrng = crate::session::SplitMix64::new(
                personal_seed ^ (stock_idx as u64).wrapping_mul(0x94D0_49BB_1331_11EB),
            );
            // 计算日内参考锚（昨收与近期均价各半）及短周期速度
            let recent_avg = if view.recent_prices.is_empty() {
                view.last_close
            } else {
                let sum: i128 = view.recent_prices.iter().map(|&p| i128::from(p)).sum();
                (sum / view.recent_prices.len() as i128) as i64
            };
            let anchor = ((i128::from(view.last_close) + i128::from(recent_avg)) / 2).max(1) as i64;
            // 首笔前仅用真实可执行的对手价复核底仓机会。成本、行情、速度和母单仍用原观察。
            let opportunity = if view.daily_active_trade_count == 0 {
                opportunity::executable_reference(
                    observation_price,
                    anchor,
                    view.best_bid,
                    view.best_ask,
                    acct.foreign_active[stock_idx] != 0,
                )
            } else {
                observation_price
            };
            let executable_edge = opportunity != observation_price;
            let dev_bp = ((i128::from(opportunity) - i128::from(anchor)) * 10_000
                / i128::from(anchor)) as i64;
            let vel_bp = if view.recent_prices.len() >= 4 {
                let prev = view.recent_prices[view.recent_prices.len() - 4].max(1);
                ((i128::from(observation_price) - i128::from(prev)) * 10_000 / i128::from(prev))
                    as i64
            } else {
                0
            };
            let sellable = acct.sellable(stock_idx as StockIdx);
            // 买卖分别取本方向的价格区间。被动报价不得跨越观察时的对手价，
            // 同拍双边申报也不能互穿。没有合法空间时仅放弃该方向。
            let sell_floor = view.min_sell_price.max(1);
            let buy_floor = view.daily_lower_limit.max(1);
            // 本方缺档时，以个人观察价和对手价外一分中更保守的一侧为起点。
            // 仍按个人偏移等待，不能因昨收已越过对手价就放弃所有合法挂单。
            let passive_ask = |offset| {
                let price = view
                    .best_ask
                    .unwrap_or_else(|| {
                        view.best_bid.map_or(observation_price, |bid| {
                            observation_price.max(bid.saturating_add(1))
                        })
                    })
                    .saturating_add(offset)
                    .max(sell_floor);
                (price <= view.daily_upper_limit && view.best_bid.is_none_or(|bid| price > bid))
                    .then_some(price)
            };
            let passive_bid = |offset| {
                let price = view
                    .best_bid
                    .unwrap_or_else(|| {
                        view.best_ask.map_or(observation_price, |ask| {
                            observation_price.min(ask.saturating_sub(1))
                        })
                    })
                    .saturating_sub(offset)
                    .min(view.max_buy_price);
                (price >= buy_floor && view.best_ask.is_none_or(|ask| price < ask)).then_some(price)
            };
            let sealed_up = view.best_ask.is_none()
                && view.daily_upper_limit > 0
                && view.best_bid == Some(view.daily_upper_limit);
            let sealed_down = view.best_bid.is_none()
                && view.daily_lower_limit > 0
                && view.best_ask == Some(view.daily_lower_limit);
            let seal_ratio = if sealed_up || sealed_down {
                let sample_count = view.daily_bars.len().min(20);
                let avg_daily_vol = if sample_count == 0 {
                    view.volume_today as f64
                } else {
                    let hist_avg = view
                        .daily_bars
                        .iter()
                        .rev()
                        .take(sample_count)
                        .map(|bar| bar.4 as f64)
                        .sum::<f64>()
                        / sample_count as f64;
                    hist_avg.max(view.volume_today as f64)
                };
                crate::strategy::compute_limit_seal_ratio(
                    view.best_bid.map(crate::Money::from_cents),
                    view.best_ask.map(crate::Money::from_cents),
                    view.depth_bids.first().map_or(0, |(_, q)| *q),
                    view.depth_asks.first().map_or(0, |(_, q)| *q),
                    crate::Money::from_cents(view.daily_upper_limit),
                    crate::Money::from_cents(view.daily_lower_limit),
                    avg_daily_vol,
                )
            } else {
                0.0
            };

            // 1. 高抛做 T（急涨或高于日内锚）：主动卖 + 贴卖一弹性卖单；
            //    涨停厚封单时同样受卖飞恐惧制约，不再每拍大额砸向涨停封单。
            if sellable >= lot && (dev_bp >= 40 || vel_bp >= 35) {
                if urgent_side == Some(Side::Buy) {
                    continue;
                }
                if sealed_up
                    && seal_ratio >= 0.15
                    && qrng.next_f64() < (0.92 * seal_ratio.sqrt()).clamp(0.0, 0.96)
                {
                    continue;
                }
                let intensity = ((dev_bp.max(vel_bp * 2) - 35) as f64 / 350.0).clamp(0.15, 1.0);
                let raw_qty = ((sellable as f64) * (0.002 + 0.008 * intensity)) as u64;
                let qty = ((raw_qty.clamp(lot, 40_000).min(sellable)) / lot) * lot;
                if qty >= lot {
                    let visible_bid = view
                        .depth_bids
                        .first()
                        .filter(|(price, _)| Some(*price) == view.best_bid)
                        .map(|&(_, depth)| depth);
                    // 只复核自由高抛，紧迫减仓和账户风险优先，原有计划子单独立执行。
                    if urgent_side != Some(Side::Sell)
                        && behavior.risk_pressure_pause != Some(true)
                        && visible_bid.is_some_and(|depth| {
                            overnight::prefer_holding(
                                observation_price,
                                view.last_close,
                                view.order_book_imbalance,
                                depth,
                                qty,
                                belief
                                    .institution_policy()
                                    .expect("已校验机构行为策略")
                                    .adverse_move_threshold_bp(),
                            )
                        })
                    {
                        continue;
                    }
                    // 只重新考虑原本会挂卖一等待的高抛。最近一次低吸已有可兑现价差，
                    // 才允许改报买一，仍需通过母单方向、隔夜惜售与冲击判断。
                    let rebound_sale = !sealed_up
                        && view.daily_active_trade_count > 0
                        && acct.foreign_active[stock_idx] == 0
                        && visible_bid.is_some_and(|depth| depth >= qty)
                        && belief.experience().stocks.get(&code).is_some_and(|memory| {
                            match (
                                memory.entry_reference_price,
                                memory.last_buy_price,
                                view.best_bid,
                            ) {
                                (Some(entry), Some(buy), Some(bid))
                                    if memory.last_buy_order_id.is_some() =>
                                {
                                    rebound::worth_taking(
                                        entry.cents(),
                                        buy.cents(),
                                        observation_price,
                                        bid,
                                        belief
                                            .institution_policy()
                                            .expect("已校验机构行为策略")
                                            .cost_profit_threshold_bp(),
                                    )
                                }
                                _ => false,
                            }
                        });
                    let active_sell = (rebound_sale
                        || vel_bp >= 35
                        || dev_bp >= 120
                        || (executable_edge && dev_bp >= 40))
                        && view.best_bid.is_some()
                        && qrng.next_f64()
                            < match visible_bid {
                                Some(depth) => sale_impact::willingness(
                                    crossing_probability(Side::Sell),
                                    qty,
                                    depth,
                                ),
                                // 只有价格、没有对应档量时无法估计冲击，保留原有意愿。
                                None => crossing_probability(Side::Sell),
                            };
                    let price = if active_sell {
                        let bid = view.best_bid.expect("主动卖出已确认存在买一");
                        if bid < sell_floor || bid > view.daily_upper_limit {
                            continue;
                        }
                        bid
                    } else if sealed_up {
                        continue;
                    } else {
                        let offset = (qrng.next_f64() * 4.0).floor() as i64;
                        let Some(price) = passive_ask(offset) else {
                            continue;
                        };
                        price
                    };
                    ops.push(PendingOp {
                        local,
                        stock: stock_idx as StockIdx,
                        side: Side::Sell,
                        routed: RoutedPrice::Fixed(price),
                        purse_reference: 0,
                        qty,
                    });
                }
            } else if remaining_cash > 0 && (dev_bp <= -40 || vel_bp <= -35) {
                if buy_paused {
                    continue;
                }
                // 2. 低吸做 T（急跌或低于日内锚）：主动承接 + 贴买一弹性买垫；
                //    跌停厚封单时受接飞刀恐惧制约，避免 T+1 锁仓接盘导致跌停爆量。
                if sealed_down
                    && seal_ratio >= 0.15
                    && qrng.next_f64() < (0.92 * seal_ratio.sqrt()).clamp(0.0, 0.96)
                {
                    continue;
                }
                let intensity =
                    (((-dev_bp).max((-vel_bp) * 2) - 35) as f64 / 350.0).clamp(0.15, 1.0);
                let active_buy = (vel_bp <= -35
                    || dev_bp <= -120
                    || (executable_edge && dev_bp <= -40))
                    && view.best_ask.is_some()
                    && qrng.next_f64() < crossing_probability(Side::Buy);
                let price = if active_buy {
                    let ask = view.best_ask.expect("主动买入已确认存在卖一");
                    if ask < buy_floor || ask > view.max_buy_price {
                        continue;
                    }
                    ask
                } else if sealed_down {
                    continue;
                } else {
                    let offset = (qrng.next_f64() * 4.0).floor() as i64;
                    let Some(price) = passive_bid(offset) else {
                        continue;
                    };
                    price
                };
                let cash_budget = remaining_cash / 25;
                let unit_cost = i128::from(price) * 1005 / 1000 + 1;
                let max_affordable =
                    ((i128::from(cash_budget) / unit_cost).min(40_000) as u64 / lot) * lot;
                let raw_qty = ((held as f64) * (0.002 + 0.008 * intensity)) as u64;
                let qty = ((raw_qty.clamp(lot, 40_000).min(max_affordable)) / lot) * lot;
                if qty >= lot {
                    remaining_cash = remaining_cash.saturating_sub(
                        (i128::from(qty) * unit_cost).min(i128::from(i64::MAX)) as i64,
                    );
                    ops.push(PendingOp {
                        local,
                        stock: stock_idx as StockIdx,
                        side: Side::Buy,
                        routed: RoutedPrice::Fixed(price),
                        purse_reference: price,
                        qty,
                    });
                }
            } else if !sealed_up && !sealed_down && qrng.next_f64() < 0.35 {
                // 3. 窄幅震荡期：双边近端温和挂单，自然形成厚五档流动性
                let small_qty = (((held as f64 * 0.0015) as u64).clamp(lot, 10_000) / lot) * lot;
                let own_ask = if urgent_side != Some(Side::Buy)
                    && sellable >= small_qty
                    && small_qty >= lot
                {
                    passive_ask((qrng.next_f64() * 4.0).floor() as i64)
                } else {
                    None
                };
                if let Some(ask_p) = own_ask {
                    ops.push(PendingOp {
                        local,
                        stock: stock_idx as StockIdx,
                        side: Side::Sell,
                        routed: RoutedPrice::Fixed(ask_p),
                        purse_reference: 0,
                        qty: small_qty,
                    });
                }
                if !buy_paused && remaining_cash > 0 && small_qty >= lot {
                    let bid_offset = (qrng.next_f64() * 4.0).floor() as i64;
                    let Some(bid_p) =
                        passive_bid(bid_offset).filter(|bid| own_ask.is_none_or(|ask| *bid < ask))
                    else {
                        continue;
                    };
                    let unit_cost = i128::from(bid_p) * 1005 / 1000 + 1;
                    let max_aff =
                        ((i128::from(remaining_cash / 40) / unit_cost).min(10_000) as u64 / lot)
                            * lot;
                    let bq = small_qty.min(max_aff);
                    if bq >= lot {
                        remaining_cash = remaining_cash.saturating_sub(
                            (i128::from(bq) * unit_cost).min(i128::from(i64::MAX)) as i64,
                        );
                        ops.push(PendingOp {
                            local,
                            stock: stock_idx as StockIdx,
                            side: Side::Buy,
                            routed: RoutedPrice::Fixed(bid_p),
                            purse_reference: bid_p,
                            qty: bq,
                        });
                    }
                }
            }
        }
        Ok(ops)
    }
}

/// 组内初始紧迫度（与 session `initial_plan_urgency` 同一 `assess_urgency`
/// 输入面——风格/策略为构造期投影）。
fn initial_group_urgency(
    direction: crate::orderbook::Side,
    confidence_bp: u32,
    horizon_trading_days: u32,
    style: Option<crate::strategy::InstitutionStyle>,
    policy: &crate::plans::UrgencyPolicy,
) -> crate::plans::Urgency {
    use crate::plans::{assess_urgency, PatienceStyle, UrgencyInputs};
    let inputs = UrgencyInputs {
        side: direction,
        return_30min_bp: None,
        return_1min_bp: None,
        risk_pressure_pause: false,
        adverse_selection_pause: false,
        risk_reduction_active: false,
        account_drawdown_bp: None,
        remaining_trading_days: horizon_trading_days.saturating_sub(1),
        confidence_bp,
        style: match style {
            Some(crate::strategy::InstitutionStyle::DeepValue) => PatienceStyle::DeepValue,
            _ => PatienceStyle::Other,
        },
    };
    assess_urgency(&inputs, policy)
        .unwrap_or_else(|error| panic!("组内初始紧迫度失败：{error:?}"))
        .urgency
}

/// D3a-2c 件2：组线程为当前 root local 组装单账户 RootReadContext（与
/// `RootReadContext::capture` 同一字段面——本人组账户投影保留现金、持仓、
/// T+1 冻结与成本基，其他共享数据和时间面仍来自当前组状态与快照）。
/// 当前决策只读取本人的账户；组内其余账户不进入这次 root 读面。
#[allow(clippy::too_many_arguments)]
fn build_root_read_context(
    accounts: &[std::sync::Arc<GroupAccount>],
    local: usize,
    account_id: crate::AccountId,
    company_facts: &Arc<crate::company::CompanyReadFacts>,
    library: &std::sync::Arc<crate::information::PublicLibrary>,
    plans: &crate::plans::PlanBook,
    _tick: u64,
    _ticks_per_day: u64,
    snapshot: &TickSnapshot,
    information_anchors: Arc<
        std::collections::BTreeMap<
            crate::StockId,
            crate::observation::information_clock::InformationTradingAnchor,
        >,
    >,
) -> crate::session::RootReadContext {
    let group_account = &accounts[local];
    let mut book = crate::session::AccountBook::default();
    // Sol 整改 3：含在途现金（买 purse 加回——挂单期间权益观察不
    // 缩水，对齐旧管线 escrow 口径）。
    let mut account = crate::account::Account::new(
        account_id,
        crate::account::AccountKind::Inst,
        crate::money::Money::from_cents(cash_with_pending_at(group_account)),
    );
    // 持仓含账户级在途卖余量（外部/无票单同口径）。
    account.fixture_set_positions(projected_positions(group_account));
    book.insert(account_id, account);
    let day = u32::try_from(
        snapshot
            .calendar
            .before_projection()
            .completed_shared_session_count(),
    )
    .expect("共享 before 会话数超过 u32");
    let market_minute = snapshot
        .calendar
        .before_projection()
        .completed_shared_minute_count();
    crate::session::RootReadContext {
        accounts: book,
        company_facts: Arc::clone(company_facts),
        library: std::sync::Arc::clone(library),
        // 组内计划簿（D3a-2c 件4 起承载开仓产物——与 session 投影同源；
        // 此前恒空簿的起点形态在件4 落地后退役）。
        plans: plans.clone(),
        civil_date: snapshot.civil_date,
        market_minute,
        day,
        information_anchors,
    }
}

/// D3a-2c 件2：组线程组装 DecisionChainObservation（market=广播快照视图、
/// paths/technical=组内链观察纯构建器（D3a-2 同源）、now=共享秒映射、
/// exposed=空集起步——公司披露曝光面登记差异，随披露载荷补）。
fn build_chain_observation(
    inputs: &[ObservationInputs],
    snapshot: &TickSnapshot,
    _ticks_per_day: u64,
    _auction_ticks: u64,
    _closing_auction_ticks: u64,
    library: &std::sync::Arc<crate::information::PublicLibrary>,
    company_facts: &crate::company::CompanyReadFacts,
) -> crate::session::DecisionChainObservation {
    let market = super::decision::build_market_view(snapshot);
    let mut paths = std::collections::BTreeMap::new();
    let mut technical = std::collections::BTreeMap::new();
    for (stock, inputs) in inputs.iter().enumerate() {
        let (path, tech) = inputs.build_observations(snapshot.stocks.get(stock));
        paths.insert(crate::StockId(stock as u32), path);
        technical.insert(crate::StockId(stock as u32), tech);
    }
    let now = snapshot.calendar.observation_instant_after();
    // Sol 整改 5：曝光面收口（此前空集——生产发现路径丢披露曝光权重；
    // 与 session 版同一共享函数 exposed_stocks_shared）。
    let exposed = crate::session::exposed_stocks_shared(library, company_facts, now);
    crate::session::DecisionChainObservation {
        market,
        paths,
        technical,
        now,
        exposed,
    }
}

/// 分段 flush：非空缓冲直发目标交易部；`final` 时每股必发（空批=提交标记）。
fn flush_buffers(
    buffers: &mut [Vec<DeskIn>],
    desk_txs: &[Sender<super::protocol::DeskMsg>],
    tick: u64,
    round: u32,
    group: GroupIdx,
    final_flush: bool,
) -> Result<u64, RuntimeError> {
    let mut sent = 0u64;
    for (stock, buf) in buffers.iter_mut().enumerate() {
        if buf.is_empty() && !final_flush {
            continue;
        }
        let ops = std::mem::take(buf);
        sent += ops.len() as u64;
        desk_txs[stock]
            .send(super::protocol::DeskMsg::Ops {
                tick,
                round,
                group,
                ops,
                final_flush,
            })
            .map_err(|_| RuntimeError::SendFailed {
                detail: format!("组 {group} → 交易部 {stock} Ops 发送失败"),
            })?;
    }
    Ok(sent)
}

/// FNV-1a 混合（数值直传）。
fn fnv(state: u64, value: u64) -> u64 {
    let mut h = state;
    for b in value.to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 组线程主循环（骨架）。panic 运输：处理体 `catch_unwind` 捕获 → 回滚自身
/// overlay → `TaskDied`（原 payload）→ Final 上交 → 退出。
pub(crate) fn group_main(
    state: GroupState,
    desk_txs: Vec<Sender<super::protocol::DeskMsg>>,
    rx: Receiver<GroupIn>,
    context: super::worker_context::WorkerContext,
) -> Result<(), RuntimeError> {
    let super::worker_context::WorkerContext {
        up_tx,
        abort,
        shutdown,
        watchdog,
        capture,
    } = context;
    /// D4：每条消息处理期安装当前捕获绑定（无捕获=None 零开销；完成
    /// 信号在作用域退出（绑定释放）后发出——沿用旧协议保证）。
    fn with_capture<R>(
        capture: &Arc<std::sync::Mutex<crate::verification_evidence::PhaseTimingBinding>>,
        work: impl FnOnce() -> R,
    ) -> R {
        let binding = capture.lock().expect("capture 槽锁被 poison").clone();
        crate::verification_evidence::with_phase_timing_binding(binding, work)
    }
    let who = WorkerId::Group(state.group);
    #[cfg(test)]
    let mut desk_txs = desk_txs;
    let mut state = state;
    let mut result = Ok(());
    loop {
        // Sol 终审三审：退出判定用 shutdown（永久关停——sever/Drop）；
        // abort 只管本 tick 回滚语义（本 worker 失败时置位通知对端）。
        // B-1' 分级自旋（协调者批 2026-10-19——首版只组线程，desk 走
        // 原 worker_recv）：热态自旋窗免深 C-state futex 唤醒延迟
        //（spread 94μs 无归属段归因——seal-spread-wakeup-design.md）。
        let msg = match worker_recv_spin(&rx, &watchdog, &shutdown, who, spin_config()) {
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
        // pending 行政 overlay 仅允许本事务控制或无副作用读面。
        if state.admin_pending.is_some()
            && !matches!(
                &msg,
                GroupIn::AdminCommit { .. }
                    | GroupIn::AdminAbort { .. }
                    | GroupIn::AdminPrepare { .. }
                    | GroupIn::EchoAccounts
                    | GroupIn::EchoAccountsSparse { .. }
                    | GroupIn::Shutdown
            )
        {
            let error = RuntimeError::ProtocolInvariant {
                detail: format!("组 {who} 行政事务 pending 时收到改变状态的消息"),
            };
            let failure = match &msg {
                GroupIn::Start { tick, snapshot } => {
                    UpMsg::PendingStartRejected(super::protocol::PendingStartRejection {
                        group: state.group,
                        tick: *tick,
                        prior_tick: state.cur_tick,
                        calendar: Arc::clone(&snapshot.calendar),
                        error: error.clone(),
                    })
                }
                _ => UpMsg::Failed {
                    who,
                    error: error.clone(),
                },
            };
            let _ = up_tx.send(failure);
            result = Err(error);
            break;
        }
        match msg {
            #[cfg(test)]
            GroupIn::AdminFaultForTest { phase, fault } => state.admin_fault = Some((phase, fault)),
            #[cfg(test)]
            GroupIn::MisrouteOpsOnceForTest {
                from,
                to,
                witness,
                after_final_flush,
            } => {
                assert!(
                    state
                        .misroute_ops_once_for_test
                        .replace((from, to, witness, after_final_flush))
                        .is_none(),
                    "测试错路由控制不能覆盖未消费的请求"
                );
            }
            #[cfg(test)]
            GroupIn::SignalFinalFlushOnceForTest { sent } => {
                assert!(
                    state.final_flush_sent_once_for_test.replace(sent).is_none(),
                    "测试 final-flush-sent 不能覆盖未消费的信号"
                );
            }
            #[cfg(test)]
            GroupIn::DisconnectDeskSenderForTest {
                stock,
                witness,
                after_final_flush,
            } => {
                let (disconnected, receiver) = std::sync::mpsc::channel();
                drop(receiver);
                // 只替换本组已持有的 clone；World 与其他组的真实通道均保持连通。
                *desk_txs
                    .get_mut(usize::from(stock))
                    .expect("测试断连证券索引合法") = disconnected;
                assert!(
                    state
                        .disconnected_flush_for_test
                        .replace((stock, witness, after_final_flush))
                        .is_none(),
                    "测试断连不能覆盖未消费的见证"
                );
            }
            GroupIn::AdminPrepare {
                id,
                operations,
                stage_layout,
                information,
                information_clock,
                repurchase,
            } => {
                if !state.handle_admin_message(
                    id,
                    super::protocol::AdminPhase::Prepare,
                    admin_transaction::AdminPrepareInput {
                        operations,
                        stage_layout,
                        information,
                        information_clock,
                        repurchase,
                    },
                    &up_tx,
                    who,
                ) {
                    break;
                }
            }
            GroupIn::AdminCommit { id } => {
                if !state.handle_admin_message(
                    id,
                    super::protocol::AdminPhase::Commit,
                    admin_transaction::AdminPrepareInput {
                        operations: Vec::new(),
                        stage_layout: None,
                        information: None,
                        information_clock: None,
                        repurchase: None,
                    },
                    &up_tx,
                    who,
                ) {
                    break;
                }
            }
            GroupIn::AdminAbort { id } => {
                if !state.handle_admin_message(
                    id,
                    super::protocol::AdminPhase::Abort,
                    admin_transaction::AdminPrepareInput {
                        operations: Vec::new(),
                        stage_layout: None,
                        information: None,
                        information_clock: None,
                        repurchase: None,
                    },
                    &up_tx,
                    who,
                ) {
                    break;
                }
            }
            GroupIn::Batch(batch) => {
                // eager 分域即时相：到达即应用 F1/F2/F3（等待窗=组空闲
                // recv——与协调者收 DeskReport 的 Seal 屏障重叠，回收串行
                // 税）；F4/F5/F6 暂存延迟相（Continue/Seal 消息点重放）。
                // 失败显式上报（与 Seal 期处理同形态——不静默）。
                state.observed.push(Observed::Batch(batch.tick));
                state.seal_wait_batches += 1;
                // SealAck 后到达=锁步破坏面（计数供 Start 防御；日结 Drain
                // 序列由 DayEnd 消化清零——批次本身照常即时应用，防御
                // 不改变落账行为只改变上报时点）。
                if state.seal_acked_len.is_some() {
                    state.batches_after_seal += 1;
                }
                let (cur_tick, cur_round) = (state.cur_tick, state.cur_round);
                if let Err(e) = state.apply_batch_immediate(batch, cur_tick, cur_round) {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
            }
            GroupIn::Start { tick, snapshot } => {
                state.inherited_calendar = None;
                state.observed.push(Observed::Start(tick));
                if snapshot.tick != tick {
                    abort.store(true, Ordering::SeqCst);
                    let e = RuntimeError::ProtocolInvariant {
                        detail: format!("组 {} Start 快照 tick 不一致", state.group),
                    };
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
                let calendar_check = (|| {
                    let (source, bindings) = state.calendar_owner.as_ref().ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: "组缺少构造期 Calendar owner".to_owned(),
                        }
                    })?;
                    snapshot
                        .calendar
                        .validate_for(
                            source,
                            bindings,
                            snapshot.civil_date,
                            crate::session::exchange_calendar_model::SessionTickLayout {
                                ticks_per_day: state.ticks_per_day,
                                auction_ticks: state.auction_ticks,
                                closing_auction_ticks: state.closing_auction_ticks,
                            },
                            snapshot.calendar.before_input(),
                        )
                        .map_err(|error| RuntimeError::ProtocolInvariant {
                            detail: error.to_string(),
                        })?;
                    if snapshot.calendar.before_input().tick != state.cur_tick
                        || snapshot.calendar.after_input().tick != tick
                    {
                        return Err(RuntimeError::ProtocolInvariant {
                            detail: "组 Calendar before/after tick 与 Start 失步".to_owned(),
                        });
                    }
                    Ok(())
                })();
                if let Err(error) = calendar_check {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: error.clone(),
                    });
                    result = Err(error);
                    break;
                }
                state.snapshot = Some(snapshot);
                let start_prior_tick = state.cur_tick;
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    with_capture(&capture, || state.handle_start(tick, &desk_txs, &up_tx))
                }));
                match outcome {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        // 仅撤本拍已开启的 working；Start 前置拒绝不能倒放上一已发布拍的日志。
                        if state.cur_tick != start_prior_tick {
                            state.rollback();
                        }
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: e.clone(),
                        });
                        result = Err(e);
                        break;
                    }
                    Err(payload) => {
                        // 回滚自身 overlay（可逆日志逆序回放），上交已收敛态后退出。
                        state.rollback();
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::TaskDied { who, payload });
                        break;
                    }
                }
            }
            GroupIn::Continue { tick, round } => {
                state.observed.push(Observed::Continue(tick, round));
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    with_capture(&capture, || {
                        state.handle_continue(tick, round, &desk_txs, &up_tx)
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
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::TaskDied { who, payload });
                        break;
                    }
                }
            }
            #[cfg(test)]
            GroupIn::EchoTickForTest => {
                up_tx
                    .send(UpMsg::GroupTickForTest {
                        group: state.group,
                        tick: state.cur_tick,
                        committed_tick: state.committed_tick,
                    })
                    .expect("测试游标回声通道必须可达");
            }
            GroupIn::Abort { tick } => {
                state.observed.push(Observed::Abort(tick));
                state.rollback();
            }
            GroupIn::AbortDayEnd { tick } => {
                state.observed.push(Observed::Abort(tick));
                let outcome = state.rollback_day_end(tick).and_then(|()| {
                    up_tx.send(UpMsg::DayEndAborted { who, tick }).map_err(|_| {
                        RuntimeError::SendFailed {
                            detail: format!("组 {who} 日结撤销确认发送失败"),
                        }
                    })
                });
                if let Err(error) = outcome {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: error.clone(),
                    });
                    result = Err(error);
                    break;
                }
            }
            GroupIn::DayEnd(directive) => {
                state.observed.push(Observed::DayEnd(directive.day));
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    state.handle_day_end(&directive)
                }));
                match outcome {
                    Ok(Ok(())) => {
                        let done = UpMsg::GroupDayDone {
                            group: state.group,
                            day: directive.day,
                            accounts: state.accounts.iter().map(|a| (**a).clone()).collect(),
                            state_hash: state.state_hash(),
                        };
                        if up_tx.send(done).is_err() {
                            abort.store(true, Ordering::SeqCst);
                            result = Err(RuntimeError::SendFailed {
                                detail: format!("组 {who} GroupDayDone 发送失败"),
                            });
                            break;
                        }
                    }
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
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::TaskDied { who, payload });
                        break;
                    }
                }
            }
            GroupIn::ExternalPlan { ops, cancels } => {
                // 玩家意图路由（D2 批）：外部计划存缓冲，run_round 消费。
                state.external_pending.extend(ops);
                state.external_cancels.extend(cancels);
            }
            GroupIn::ApplyEtfInKindTransfer {
                local,
                transfers,
                cash_delta_cents,
            } => {
                if let Some(acct_arc) = state.accounts.get_mut(local as usize) {
                    let acct = std::sync::Arc::make_mut(acct_arc);
                    acct.cash = acct.cash.saturating_add(cash_delta_cents);
                    for (stock, qty_delta, cost_delta) in transfers {
                        let idx = stock as usize;
                        if idx >= acct.shares.len() {
                            continue;
                        }
                        if qty_delta < 0 {
                            let deduct = (-qty_delta) as u64;
                            acct.shares[idx] = acct.shares[idx].saturating_sub(deduct);
                            acct.frozen_today[idx] = acct.frozen_today[idx].min(acct.shares[idx]);
                            let cost_out = (-cost_delta).max(0);
                            acct.invested_cents[idx] =
                                acct.invested_cents[idx].saturating_sub(cost_out);
                        } else if qty_delta > 0 {
                            let credit = qty_delta as u64;
                            acct.shares[idx] = acct.shares[idx].saturating_add(credit);
                            acct.invested_cents[idx] =
                                acct.invested_cents[idx].saturating_add(cost_delta.max(0));
                            acct.ever_held[idx] = true;
                        }
                    }
                }
            }
            GroupIn::InformationDelivery {
                now,
                clock,
                library,
                attentions,
            } => {
                // Belief-1b·下：组内纯函数推进（与 session 版同输入同
                // 演进）。codes=当前持仓∪watchlist（组账户无"曾持有"
                // 零量条目面——差异登记）。快照缺席（未跑 tick 即投递）
                // 如实上行空更新。
                let as_of_anchors = clock.anchors();
                let identities = (|| {
                    state.validate_information_clock(&clock)?;
                    if now != clock.through() {
                        return Err(RuntimeError::ProtocolInvariant {
                            detail: "普通 INFO through 与证明不同".to_owned(),
                        });
                    }
                    let projection = state.root_projection.as_ref().ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: "信息投递缺少真实账户名册".to_owned(),
                        }
                    })?;
                    for (stock, _) in projection.catalog.iter() {
                        if !as_of_anchors.contains_key(&stock) {
                            return Err(RuntimeError::ProtocolInvariant {
                                detail: format!("INFO 缺少完整目录 anchor：{stock:?}"),
                            });
                        }
                    }
                    let mut seen = std::collections::BTreeSet::new();
                    for (local, account_id, _) in &attentions {
                        let index = *local as usize;
                        let actual = projection.account_ids.get(state.roster_offset + index);
                        if actual != Some(account_id) || !seen.insert(*local) {
                            return Err(RuntimeError::ProtocolInvariant {
                                detail: format!("组内信息投递身份错误：group={} local={local} expected={actual:?} actual={account_id:?}", state.group),
                            });
                        }
                        let personal = state.belief_states.get(index).and_then(Option::as_ref)
                            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                                detail: format!("组内信息投递缺个人态：group={} local={local} account={account_id:?}", state.group),
                            })?;
                        personal
                            .belief
                            .validate_information_anchors(|stock| {
                                as_of_anchors.get(&stock).copied()
                            })
                            .map_err(|error| RuntimeError::ProtocolInvariant {
                                detail: format!(
                                    "INFO 整 Book 校验失败：account={account_id:?}，{error}"
                                ),
                            })?;
                        if personal.information.owner() != *account_id
                            || personal.belief.npc() != *account_id
                        {
                            return Err(RuntimeError::ProtocolInvariant {
                                detail: format!("组内信息投递个人属主错误：group={} local={local} account={account_id:?} information={:?} belief={:?}", state.group, personal.information.owner(), personal.belief.npc()),
                            });
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = identities {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: error.clone(),
                    });
                    result = Err(error);
                    break;
                }
                let company_facts = match state.current_company_facts() {
                    Ok(facts) => Arc::clone(facts),
                    Err(error) => {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                };
                state.library = library;
                let mut updates = Vec::new();
                if let Some(snapshot) = state.snapshot.clone() {
                    let market = super::decision::build_market_view(&snapshot);
                    for (local, account_id, _attention) in attentions {
                        let li = local as usize;
                        let snap = state.belief_states[li]
                            .as_mut()
                            .expect("投递前已经完整验证个人态存在与属主");
                        let mut codes: std::collections::BTreeSet<crate::StockId> = state.accounts
                            [li]
                            .shares
                            .iter()
                            .enumerate()
                            .filter(|(_, &q)| q > 0)
                            .map(|(idx, _)| crate::StockId(idx as u32))
                            .collect();
                        codes.extend(snap.watchlist.stocks.keys().copied());
                        let issuer_of =
                            |code: crate::StockId| company_facts.issuer_of_stock(code).ok();
                        let spec_of = |company: &crate::company::CompanyId| {
                            company_facts.company_spec(company).ok()
                        };
                        let as_of_anchor = |stock| as_of_anchors.get(&stock).copied();
                        match crate::session::notices::deliver_information_for_npc(
                            crate::session::notices::InformationDeliveryContext {
                                id: account_id,
                                now,
                                as_of_anchor: &as_of_anchor,
                                codes,
                                issuer_of_stock: &issuer_of,
                                company_spec: &spec_of,
                                library: &state.library,
                                market: &market,
                            },
                            crate::session::notices::InformationDeliveryState {
                                // 组内 attention 才是可更新的权威；payload 来自
                                // Session 镜像，非 EveryTick 下可能滞后。
                                attention: &snap.attention,
                                information: &snap.information,
                                belief: &snap.belief,
                            },
                        ) {
                            Ok(Some((_, information, belief, attention))) => {
                                snap.information = information;
                                snap.belief = belief;
                                // 只推进信息 cadence 两字段；payload 来自 Session
                                // 镜像，DayEnd/OnDemand 可能滞后，不能覆盖组权威
                                // 的 rng_state/next_attention_candidate_tick。
                                snap.attention.information_cadence = attention.information_cadence;
                                snap.attention.next_information_check =
                                    attention.next_information_check;
                                let mut group_attention = snap.attention.clone();
                                group_attention.information_cadence = attention.information_cadence;
                                group_attention.next_information_check =
                                    attention.next_information_check;
                                // P2-1a：投递演进=dirty（EchoBelief 掩码+
                                // 驱动器重装面）。INFO 投递发生在两个 Start 之间，
                                // 下一 Start 会清 tick 内 dirty，因此同时登记跨 Start
                                // pending，保证更新随下一拍 Seal 分片上送 Session。
                                if let Some(flag) = state.belief_dirty.get_mut(li) {
                                    *flag = true;
                                }
                                state.belief_pending_dirty.push(local);
                                updates.push((local, group_attention, snap.clone()));
                            }
                            Ok(None) => {}
                            Err(e) => {
                                abort.store(true, Ordering::SeqCst);
                                let detail = format!("组内信息投递失败：{e:?}");
                                let _ = up_tx.send(UpMsg::Failed {
                                    who,
                                    error: RuntimeError::ProtocolInvariant {
                                        detail: detail.clone(),
                                    },
                                });
                                result = Err(RuntimeError::ProtocolInvariant { detail });
                                break;
                            }
                        }
                    }
                }
                let information_check_floor = state
                    .belief_states
                    .iter()
                    .filter_map(Option::as_ref)
                    .filter(|personal| {
                        personal.attention.information_cadence
                            != crate::session::notices::NpcInformationCadence::Immediate
                    })
                    .map(|personal| personal.attention.next_information_check)
                    .min();
                if up_tx
                    .send(UpMsg::GroupDeliveryDone {
                        group: state.group,
                        updates,
                        information_check_floor,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupDeliveryDone 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::EchoInformationHandover { source } => {
                let captured = state.capture_information_handover(source);
                match captured {
                    Ok((handover, library, facts, profiles)) => {
                        if up_tx
                            .send(UpMsg::GroupInformationHandover {
                                group: state.group,
                                source,
                                handover,
                                library,
                                facts,
                                profiles,
                            })
                            .is_err()
                        {
                            result = Err(RuntimeError::SendFailed {
                                detail: "GroupInformationHandover 上行失败".to_owned(),
                            });
                            break;
                        }
                    }
                    Err(error) => {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                }
            }
            GroupIn::InstallInitialInformationHandover {
                source,
                roster,
                handover,
                library,
                facts,
                accounts,
                personals,
                attention,
                inherited_calendar,
            } => {
                match state.install_initial_information_handover(
                    source,
                    &roster,
                    handover,
                    library,
                    facts,
                    accounts,
                    personals,
                    attention,
                    inherited_calendar,
                ) {
                    Ok(()) => {
                        if up_tx
                            .send(UpMsg::GroupInformationHandoverInstalled {
                                group: state.group,
                                source,
                            })
                            .is_err()
                        {
                            result = Err(RuntimeError::SendFailed {
                                detail: "GroupInformationHandoverInstalled 上行失败".to_owned(),
                            });
                            break;
                        }
                    }
                    Err(error) => {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                }
            }
            GroupIn::EchoPersonalFull { source } => {
                let full = (|| {
                    // SealAck 已确认本拍落账并由 World 发布；旧 committed_tick 到下一 Start 才隐式转正。
                    let sealed_static = state.seal_acked_len.is_some()
                        && state.batches_after_seal == 0
                        && state.staging_deferred.is_empty();
                    if source.tick != state.cur_tick
                        || (state.cur_tick != state.committed_tick && !sealed_static)
                        || state.admin_pending.is_some()
                    {
                        return Err(RuntimeError::ProtocolInvariant {
                            detail: format!("Full 个人读取不是已提交静点：group={} source={source:?} committed={} current={}", state.group, state.committed_tick, state.cur_tick),
                        });
                    }
                    let root = state.root_projection.as_ref().ok_or_else(|| {
                        RuntimeError::ProtocolInvariant {
                            detail: format!("Full 个人读取缺真实名册：group={}", state.group),
                        }
                    })?;
                    let mut slots = Vec::new();
                    for (local, account) in root
                        .account_ids
                        .iter()
                        .skip(state.roster_offset)
                        .take(state.accounts.len())
                        .enumerate()
                    {
                        let personal = state.belief_states.get(local).ok_or_else(|| RuntimeError::ProtocolInvariant {
                            detail: format!("Full 个人真实名册缺槽：group={} local={local} account={account:?}", state.group),
                        })?;
                        slots.push((local as LocalIdx, *account, personal.clone()));
                    }
                    Ok(slots)
                })();
                match full {
                    Ok(slots) => {
                        if up_tx
                            .send(UpMsg::GroupPersonalFull {
                                group: state.group,
                                source,
                                slots,
                            })
                            .is_err()
                        {
                            result = Err(RuntimeError::SendFailed {
                                detail: "GroupPersonalFull 上行失败".to_owned(),
                            });
                            break;
                        }
                    }
                    Err(error) => {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                }
            }
            GroupIn::EchoBelief => {
                // P2-2a：稀疏上行——只 clone 本 tick dirty 且在册的条目
                //（省全名册深拷贝；驱动器增量缓存承载全量读面语义）。
                let pending = std::mem::take(&mut state.belief_pending_dirty);
                let states: Vec<(_, _)> = state
                    .belief_states
                    .iter()
                    .zip(state.belief_dirty.iter())
                    .enumerate()
                    .filter_map(|(i, (slot, dirty))| {
                        (*dirty || pending.contains(&(i as super::LocalIdx)))
                            .then(|| slot.as_ref().map(|s| (i as super::LocalIdx, s.clone())))
                            .flatten()
                    })
                    .collect();
                if up_tx
                    .send(UpMsg::GroupBelief {
                        group: state.group,
                        states,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupBelief 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::ChildAccepted {
                stock,
                owner,
                order_serial,
            } => {
                // Sol 整改受理通道：受理即身份（OrderRef 合成——不等首笔
                // fill；adopt 数量=挂出量）。非本组/非计划链单（无票）跳过。
                if owner.0 == state.group {
                    state
                        .observed
                        .push(Observed::ChildAccepted(stock, owner, order_serial));
                    if let Err(e) = state.adopt_child_on_accepted(stock, owner.1, order_serial) {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: e.clone(),
                        });
                        result = Err(e);
                        break;
                    }
                }
            }
            GroupIn::AcceptedBatch { entries } => {
                // P1-A 受理按组批发：逐条走与 ChildAccepted 完全相同的
                // 消费路径（Observed 记录+adopt——发送侧已按 owner 分桶，
                // 过滤判定保留为防御不变式）。批内顺序=该轮 desk_lifecycle
                // 原序；任一条失败即整轮失败（不静默跳过）。
                for (stock, owner, order_serial) in entries {
                    if owner.0 == state.group {
                        state
                            .observed
                            .push(Observed::ChildAccepted(stock, owner, order_serial));
                        if let Err(e) = state.adopt_child_on_accepted(stock, owner.1, order_serial)
                        {
                            abort.store(true, Ordering::SeqCst);
                            let _ = up_tx.send(UpMsg::Failed {
                                who,
                                error: e.clone(),
                            });
                            result = Err(e);
                            break;
                        }
                    }
                }
            }
            #[cfg(test)]
            GroupIn::InstallPersonal { local, snapshot } => {
                // D3b 件 5：个人态注入——组权威覆盖（Personal undo 可逆；
                // Abort 冲回后需重发）。缺位/越界=注入面漂移，显式失败。
                let prev = state.belief_states.get(local as usize).cloned().flatten();
                match prev {
                    Some(prev) => {
                        state.undo.push(GroupUndo::Personal {
                            local,
                            prev: Box::new(prev),
                        });
                        if let Some(slot) = state.belief_states.get_mut(local as usize) {
                            *slot = Some(snapshot);
                        }
                        // P2-2a：注入=跨 Start 待上行（Start 会清本 tick
                        // 的 belief_dirty——注入态由 pending 承载到上行消费）。
                        state.belief_pending_dirty.push(local);
                    }
                    None => {
                        abort.store(true, Ordering::SeqCst);
                        let e = RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 个人态注入目标位 {local} 缺信念态（非机构位或越界）",
                                state.group
                            ),
                        };
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: e.clone(),
                        });
                        result = Err(e);
                        break;
                    }
                }
            }
            #[cfg(test)]
            GroupIn::ApplyPlanEvents { events } => {
                // 整批先校验归属与迁移；失败不留下前半批事件或游标。
                let applied = (|| {
                    let mut candidate = state.plan_book.clone();
                    for (plan_id, event) in events {
                        if !state.owns_plan_account(plan_id.owner) {
                            return Err(RuntimeError::ProtocolInvariant {
                                detail: format!(
                                    "PlanWriterOwnershipViolation：group={}, plan={plan_id:?}",
                                    state.group
                                ),
                            });
                        }
                        candidate.apply(plan_id, event).map_err(|error| {
                            RuntimeError::ProtocolInvariant {
                                detail: format!(
                                    "组 {} 注入计划事件失败 {plan_id:?}：{error:?}",
                                    state.group
                                ),
                            }
                        })?;
                    }
                    Ok(candidate)
                })();
                match applied {
                    Ok(candidate) => {
                        state.save_plan_book_undo();
                        state.plan_book = candidate;
                    }
                    Err(error) => {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                }
            }
            #[cfg(test)]
            GroupIn::InjectReviewAssessments {
                account,
                assessments,
            } => {
                // D3b 件 4 fixture 通道：存入待办（run_chain_decision 按
                // 账户匹配消费一次即清——不复读）。
                if !state.owns_plan_account(account) {
                    let error = RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "PlanWriterOwnershipViolation：group={}, review_owner={account:?}",
                            state.group
                        ),
                    };
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: error.clone(),
                    });
                    result = Err(error);
                    break;
                }
                state.injected_assessments.push((account, assessments));
            }
            #[cfg(test)]
            GroupIn::MutatePlanBookForTest { owner, mutate } => {
                // 先在私有簿验证归属，失败不安装任何计划或游标。
                let mut candidate = state.plan_book.clone();
                mutate(&mut candidate);
                if let Err(error) = state.validate_plan_writer(owner, &candidate) {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: error.clone(),
                    });
                    result = Err(error);
                    break;
                }
                state.save_plan_book_undo();
                state.plan_book = candidate;
            }
            #[cfg(test)]
            GroupIn::InjectObservationMinutes { stock, minutes } => {
                // D3b 件 4 fixture 通道：观察基分钟覆盖槽登记（Start 的
                // 整值刷新会覆盖直写——覆盖槽在刷新后套用，持续到改写）。
                state.observation_overrides.insert(stock, Arc::new(minutes));
            }
            #[cfg(test)]
            GroupIn::MutateBeliefForTest { account, mutate } => {
                // D3b 件 4 fixture 通道：belief 簿测试变换（account→local
                // 经投影名册映射——目标位缺失=显式失败）。
                //
                // ⚠️ 已知坐标缺陷（未修，见 agents/multi-group-roster-offset
                // /ledger.md「待办」）：`position()` 返回的是**全局**名册
                // 下标，此处却当**组内** local 用（正确式应为
                // `idx - roster_offset`）。当前不显错仅因该消息硬连线到
                // `group_txs.first()`（world.rs）——只在组 0 可达，而组 0
                // 的 roster_offset==0 使全局序恰好等于局部序。
                // **不要**据此认为"映射正确"：一旦放开路由到非 0 组，
                // 此式会静默改错 belief 位（不 panic）。
                let local = state
                    .root_projection
                    .as_ref()
                    .and_then(|p| {
                        p.account_ids
                            .iter()
                            .position(|id| *id == account)
                            .map(|idx| idx as LocalIdx)
                    })
                    .unwrap_or_else(|| {
                        panic!("MutateBeliefForTest 目标账户 {account:?} 不在组名册")
                    });
                match state.belief_states.get_mut(local as usize) {
                    Some(Some(snapshot)) => {
                        let prev = snapshot.clone();
                        state.undo.push(GroupUndo::Personal {
                            local,
                            prev: Box::new(prev),
                        });
                        mutate(&mut snapshot.belief);
                    }
                    _ => panic!("MutateBeliefForTest 目标位 {local} 无 belief 态"),
                }
            }
            #[cfg(test)]
            GroupIn::SetSealKnobsForTest { tamper, skip_last } => {
                // 批 1 旋钮桩：只置位（分片构建点批 2 接消费）。
                state.seal_knob_tamper_shard = tamper;
                state.seal_knob_skip_last_shard = skip_last;
            }
            #[cfg(test)]
            GroupIn::ForceContinuationForTest => {
                // step_frame 接轨前置约束① fixture 通道：下一次轮上报
                // 强制 continuation=true（一次消费即清——Start 间窗口
                // 注入则由下一次 run_round 消费，指令本身无状态残留）。
                state.force_continuation = true;
            }
            #[cfg(test)]
            GroupIn::DeferDueForTest { locals, tick } => {
                // D5 #4 fixture 通道（cfg(test)）：推远 next_due——"无 due
                // tick"形态构造（组权威调度面的测试控制；效果入可逆日志）。
                for local in locals {
                    if let Some((profiles, _)) = &mut state.decision {
                        if let Some(p) = profiles.get_mut(local as usize) {
                            let prev = p.next_due;
                            if prev < tick {
                                state.undo.push(GroupUndo::NextDue { local, prev });
                                p.next_due = tick;
                                // ⑤a：推远也是变化——push 新值。
                                state.due_heap.push(std::cmp::Reverse((tick, local)));
                            }
                        }
                    }
                }
            }
            #[cfg(test)]
            GroupIn::ForceDue {
                locals,
                tick,
                ensure_observe,
            } => {
                // Sol 整改注入通道（cfg(test) 语义）：显式强制到期——组
                // 验证目标 tick 晚于已转正 tick 后登记待办；效果延迟到
                // 下一 Start 应用（Sol 二审修复集 4：归下一 tick 的日志
                // 域——Abort 冲回强制前值，指令失效需重发）。
                if tick <= state.committed_tick {
                    abort.store(true, Ordering::SeqCst);
                    let e = RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {} ForceDue 目标 tick {tick} 不晚于已转正 {}（过期指令拒绝）",
                            state.group, state.committed_tick
                        ),
                    };
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
                for local in locals {
                    state.pending_force_due.push((local, tick, ensure_observe));
                }
            }
            GroupIn::EchoPlans => {
                // 保留原 dirty 诊断协议；EveryTick 完整汇合使用 EchoPlansFull，
                // 不再以空簿猜测是否覆盖 session 镜像。
                let plans = if state.plan_book_dirty {
                    state.plan_book_dirty = false;
                    state.plan_book.clone()
                } else {
                    crate::plans::PlanBook::default()
                };
                if up_tx
                    .send(UpMsg::GroupPlans {
                        group: state.group,
                        plans,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupPlans 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::EchoRepurchase => {
                let rows = state
                    .repurchase_projections
                    .iter()
                    .map(|(id, projection)| {
                        (
                            *id,
                            (projection.clone(), state.repurchase_source_snapshot(*id)),
                        )
                    })
                    .collect();
                if up_tx
                    .send(UpMsg::GroupRepurchase {
                        group: state.group,
                        rows,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "回购来源读面发送失败".into(),
                    });
                    break;
                }
            }
            GroupIn::EchoPlansFull => {
                // ⑤b：计划簿读面（幂等全量）——不受生产通道 dirty 门控
                // 影响；测试/诊断直读组簿现值（同 collect_group_attention
                // 全量面先例）。
                let plans = state.plan_book.clone();
                if up_tx
                    .send(UpMsg::GroupPlans {
                        group: state.group,
                        plans,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupPlans(全量读面) 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::EchoOpenDerivation => {
                // D3a-2c/3 读面：observe 直调（纯观察——组态/簿不演进、
                // 无 undo、幂等；market/now 为组内实际消费值——红证同输入锚）。
                let mut derivations = Vec::new();
                let mut derivation_market = None;
                let mut derivation_now = None;
                let mut projection_missing = false;
                if let Some(projection) = state.root_projection.clone() {
                    if let Some(snapshot) = state.snapshot.clone() {
                        derivation_market = Some(super::decision::build_market_view(&snapshot));
                        derivation_now = Some(
                            crate::calendar::CivilInstant::new(
                                snapshot.civil_date,
                                crate::session::intraday_observation_second(
                                    snapshot.tick % state.ticks_per_day,
                                    state.ticks_per_day,
                                    projection.auction_ticks,
                                    projection.closing_auction_ticks,
                                ),
                            )
                            .expect("快照自然日与日内秒构成合法 CivilInstant"),
                        );
                        let information_anchors = Arc::new(
                            crate::session::information_anchor::information_trading_anchors(
                                snapshot.calendar.day().day_model(),
                                snapshot.calendar.before_projection(),
                            )
                            .expect("Start 已完整验证同源 Calendar，读面不重造时钟"),
                        );
                        for local in 0..state.belief_states.len() as LocalIdx {
                            if state.belief_states[local as usize].is_none() {
                                continue;
                            }
                            match state.run_chain_decision(
                                local,
                                snapshot.tick,
                                false,
                                Arc::clone(&information_anchors),
                            ) {
                                Ok((record, _, _)) => derivations.push(record),
                                Err(e) => {
                                    abort.store(true, Ordering::SeqCst);
                                    let _ = up_tx.send(UpMsg::Failed {
                                        who,
                                        error: e.clone(),
                                    });
                                    result = Err(e);
                                    break;
                                }
                            }
                        }
                    } else {
                        projection_missing = true;
                    }
                } else {
                    projection_missing = true;
                }
                let _ = projection_missing;
                let (derivation_market, derivation_now) = (
                    derivation_market.unwrap_or_else(|| crate::strategy::MarketView {
                        stocks: Default::default(),
                        tick: 0,
                        market_minute: 0,
                    }),
                    derivation_now.unwrap_or_else(|| {
                        crate::calendar::CivilInstant::new(
                            crate::calendar::CivilDate::from_ymd(1970, 1, 1).expect("纪元日合法"),
                            0,
                        )
                        .expect("纪元零点合法")
                    }),
                );
                if up_tx
                    .send(UpMsg::GroupOpenDerivations {
                        group: state.group,
                        market: derivation_market,
                        now: derivation_now,
                        derivations,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupOpenDerivations 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::EchoObservations => {
                // D3a-2：每股链观察（价格路径+技术面）——纯构建器与
                // session 读面同源（build_price_path_observation /
                // build_technical_observation_from_recent_trades）。
                let observations: Vec<(
                    crate::observation::PricePathObservation,
                    crate::observation::TechnicalObservation,
                )> = state
                    .observation_inputs
                    .iter()
                    .enumerate()
                    .map(|(idx, inputs)| {
                        inputs.build_observations(
                            state
                                .snapshot
                                .as_deref()
                                .and_then(|snapshot| snapshot.stocks.get(idx)),
                        )
                    })
                    .collect();
                if up_tx
                    .send(UpMsg::GroupObservations {
                        group: state.group,
                        observations,
                    })
                    .is_err()
                {
                    result = Err(RuntimeError::SendFailed {
                        detail: "GroupObservations 上行失败".to_owned(),
                    });
                    break;
                }
            }
            GroupIn::EchoAttention => {
                // D5 #2：next_due+注意力 rng 续传态（evaluate 共享流——
                // session rng_state 同源写回）。D5 restore 链最后一层：
                // 构造期组因子混入在回传时逆运算——session 面存纯值
                //（restore 再构造混入恰一次，不叠加）。
                let attention = match &state.decision {
                    Some((profiles, _)) => profiles
                        .iter()
                        .enumerate()
                        .take(
                            state
                                .root_projection
                                .as_ref()
                                .map_or(profiles.len(), |root| {
                                    root.account_ids
                                        .len()
                                        .saturating_sub(state.roster_offset)
                                        .min(profiles.len())
                                }),
                        )
                        .map(|(i, p)| {
                            let mixed = (state.group as u64)
                                .wrapping_mul(0x9E3779B97F4A7C15)
                                .wrapping_add(i as u64);
                            (i as LocalIdx, p.next_due, p.seed ^ mixed)
                        })
                        .collect(),
                    None => Vec::new(),
                };
                let msg = UpMsg::GroupAttention {
                    group: state.group,
                    attention,
                };
                if up_tx.send(msg).is_err() {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} GroupAttention 发送失败"),
                    });
                    break;
                }
            }
            GroupIn::EchoAttentionSparse => {
                // P2-3e：生产安装段稀疏上行——只回本 tick 演进位
                //（evaluate 消费 RNG/重排 next_due，或 ForceDue 改排的位）。
                // 非演进位 session 镜像==组权威（构造期同源+只经本通道
                // 同步——不变式同 belief P2-2a），全量语义由驱动器缓存/
                // session 镜像承载。全量读面用 EchoAttention（构造恢复/
                // Abort 测试锚）不变。
                let evolved = std::mem::take(&mut state.attention_evolved);
                let attention = match &state.decision {
                    Some((profiles, _)) => evolved
                        .into_iter()
                        .map(|i: LocalIdx| {
                            let mixed = (state.group as u64)
                                .wrapping_mul(0x9E3779B97F4A7C15)
                                .wrapping_add(u64::from(i));
                            (
                                i,
                                profiles[i as usize].next_due,
                                profiles[i as usize].seed ^ mixed,
                            )
                        })
                        .collect(),
                    None => Vec::new(),
                };
                let msg = UpMsg::GroupAttention {
                    group: state.group,
                    attention,
                };
                if up_tx.send(msg).is_err() {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} GroupAttention(稀疏) 发送失败"),
                    });
                    break;
                }
            }
            GroupIn::EchoRetailTraces => {
                // D5 #4 retail 链：本拍 trace 上行（瞬态读面——Start 清、
                // 生产写入存活到提交）。
                let msg = UpMsg::RetailTraces {
                    group: state.group,
                    traces: state.retail_traces.clone(),
                };
                if up_tx.send(msg).is_err() {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} RetailTraces 发送失败"),
                    });
                    break;
                }
            }
            GroupIn::EchoAccounts => {
                // 在途买占用为账户级维护字段（Sol 五审：run_round 挂出/
                // apply_staging 成交与退款驱动——全部买单，不限计划链票）。
                let echo = UpMsg::GroupEcho {
                    group: state.group,
                    accounts: state.accounts.iter().map(|a| (**a).clone()).collect(),
                };
                if up_tx.send(echo).is_err() {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} GroupEcho 发送失败"),
                    });
                    break;
                }
            }
            GroupIn::Seal { tick, round_final } => {
                // Q2 Seal 收尾确认（S1-S4）：drain 本拍全部批次——S4 锁步
                // 不变量：协调者收齐全部 DeskReport（desk 批次 FIFO 先于
                // DeskReport 入组收件箱）后才发 Seal ⇒ 组处理到 Seal 时
                // 全部批次已在收件箱，逐条消费进 staging 后一次落账
                //（S2：落账点从下一 Start 前移到 Seal——apply_staging
                // 唯一化）。落账进 undo 日志（Abort 可冲回——S3：undo
                // 跨发布无害，Start 清点不变）。期末哈希随 SealAck 上行。
                if tick != state.cur_tick || round_final != state.cur_round {
                    // 铁律二收口（seal_failed_injection_tests 发现的缺口）：
                    // 协议错位退出必须 Failed 上行+abort 置位（对齐其他
                    // 失败分支——不静默只 break 会使协调者退化为
                    // watchdog/断连超时发现）。
                    abort.store(true, Ordering::SeqCst);
                    let e = RuntimeError::ProtocolInvariant {
                        detail: format!(
                            "组 {} Seal 错位：期望 ({},{})，收到 ({tick},{round_final})",
                            state.group, state.cur_tick, state.cur_round
                        ),
                    };
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
                // Seal 地板分解诊断：组端处理段（drain→Ack 发送前）计时。
                let seal_handle_started = crate::clock::Instant::now();
                // 收件箱顺序 drain：Seal 前入队的全部数据面消息（S4：
                // desk 批次 FIFO 先于其 DeskReport ⇒ 先于 Seal 入队）。
                // 数据面=Batch（实体批次）与 AcceptedBatch（受理身份）；
                // 其他消息（外部意图/回声请求等）属协议错位——
                // Seal 相位不应出现，显式失败不静默。Abort 例外（Sol
                // 复核 P1-3）：协调者收集超时后 [Seal, Abort] 同队列
                // 竞态——Seal 处理期到达的 Abort 是合法产物，非错位。
                let mut seal_aborted = false;
                loop {
                    match rx.try_recv() {
                        Ok(GroupIn::Batch(batch)) => {
                            // eager 分域即时相（Seal drain 批次与等待窗批次
                            // 同路径——S4 FIFO 锁步语义不变）。
                            state.observed.push(Observed::Batch(batch.tick));
                            state.seal_drain_batches += 1;
                            if let Err(e) = state.apply_batch_immediate(batch, tick, round_final) {
                                abort.store(true, Ordering::SeqCst);
                                let _ = up_tx.send(UpMsg::Failed {
                                    who,
                                    error: e.clone(),
                                });
                                result = Err(e);
                                break;
                            }
                        }
                        Ok(GroupIn::AcceptedBatch { entries }) => {
                            for (stock, owner, order_serial) in entries {
                                if owner.0 == state.group {
                                    state.observed.push(Observed::ChildAccepted(
                                        stock,
                                        owner,
                                        order_serial,
                                    ));
                                    if let Err(e) =
                                        state.adopt_child_on_accepted(stock, owner.1, order_serial)
                                    {
                                        abort.store(true, Ordering::SeqCst);
                                        let _ = up_tx.send(UpMsg::Failed {
                                            who,
                                            error: e.clone(),
                                        });
                                        result = Err(e);
                                        break;
                                    }
                                }
                            }
                            if result.is_err() {
                                break;
                            }
                        }
                        Ok(GroupIn::Abort { tick: abort_tick }) => {
                            // Sol 复核阻断 P1-3：Seal 处理期的 Abort=本拍
                            // 已被协调者判死（收集超时/失败）——回滚本拍
                            // 已应用面、不发 SealAck、**存活**回主循环
                            //（Abort 语义：同 tick 可重试——与常规 Abort
                            // 臂同式，不判协议错位退出）。
                            state.observed.push(Observed::Abort(abort_tick));
                            state.rollback();
                            seal_aborted = true;
                            break;
                        }
                        Ok(other) => {
                            let _ = other;
                            // 铁律二收口：同上——协议错位显式上报（不静默）。
                            abort.store(true, Ordering::SeqCst);
                            let e = RuntimeError::ProtocolInvariant {
                                detail: format!(
                                    "组 {} Seal 期收到非数据面消息（协议错位）",
                                    state.group
                                ),
                            };
                            let _ = up_tx.send(UpMsg::Failed {
                                who,
                                error: e.clone(),
                            });
                            result = Err(e);
                            break;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            result = Err(RuntimeError::Disconnected {
                                who: None,
                                stage: format!("组 {} Seal drain 收件箱断连", state.group),
                            });
                            break;
                        }
                    }
                }
                if result.is_err() {
                    break;
                }
                if seal_aborted {
                    // P1-3：跳过 Seal 收尾（无延迟相/分片/SealAck/基线）
                    //——主循环继续等待（重试 Start 重跑本拍）。
                    continue;
                }
                let deferred_started = crate::clock::Instant::now();
                // 终轮延迟相（S2 落账点唯一化——eager 分域版）：即时相
                // 已随 Batch 到达/Seal drain 应用；此处重放 F4/F5/F6
                // 延迟域（早轮批次的延迟项已随各自 handle_continue
                // 消费，只剩终轮）。
                if let Err(e) = state.apply_deferred() {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
                if !state.retail_orders.is_empty() {
                    let outcome = state
                        .retail_tick_moment()
                        .and_then(|moment| state.flush_retail_fills(moment));
                    if let Err(error) = outcome {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                        break;
                    }
                }
                state.seal_deferred_ns += deferred_started.elapsed().as_nanos();
                // Q2：final_hash 用 O(1) 指纹口径（设计稿 §3.2——与
                // committed_hash 同族合成，**非** state_hash 全名册遍历：
                // B 口径 20000×5 股×8 域的 O(N) 哈希 ≈2ms/tick 串行屏障
                // 实测打回）。指纹含落账事实量（undo 长度+延迟载荷余量）
                // 供未来 Abort 对账观察点扩展。
                let final_hash = (0xcbf2_9ce4_8422_2325u64 ^ tick ^ ((round_final as u64) << 32))
                    .wrapping_mul(0x100000001b3)
                    ^ (state.undo.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let shard_started = crate::clock::Instant::now();
                // P1-2（Sol 复核阻断）：belief 稀疏分片在 apply_deferred
                // 之后构建（清仓经历转移已置 dirty——终轮清仓行随本拍
                // SealAck 上行，发布/session/save 同拍一致；此前随
                // GroupReport 决策相构建早于延迟相）。
                let belief_sparse = std::sync::Arc::new(state.belief_shard_from_dirty());
                // Q2 批 3+eager 分域：账户稀疏分片随 SealAck 上行——
                // account_dirty_set 由 push_undo 即时维护（决策扣除+
                // 全部轮即时域落账的写点；等待窗/Seal drain 消化），Seal
                // 临界路径免原 O(undo_len) 全日志重扫。集合族与原扫描
                // 口径逐族一致（8 个账户域族），等价替换。
                let accounts_sparse: Vec<(_, _)> = std::mem::take(&mut state.account_dirty_set)
                    .into_iter()
                    .filter_map(|local| {
                        state
                            .accounts
                            .get(local as usize)
                            .map(|acct| (local, acct.clone()))
                    })
                    .collect();
                #[cfg(test)]
                let mut accounts_sparse = accounts_sparse;
                // Seal 攻顶批 旋钮（cfg(test) 突变判别）：①篡改首条目
                // cash+1（分片内容源=组账户终态的判别面）；②丢末条目
                //（dirty 集完整性判别面）。生产恒 false 零开销。
                #[cfg(test)]
                {
                    if state.seal_knob_tamper_shard {
                        if let Some((_, acct)) = accounts_sparse.first_mut() {
                            std::sync::Arc::make_mut(acct).cash += 1;
                        }
                    }
                    if state.seal_knob_skip_last_shard {
                        accounts_sparse.pop();
                    }
                }
                if up_tx
                    .send(UpMsg::SealAck {
                        group: state.group,
                        tick,
                        final_hash,
                        accounts_sparse: std::sync::Arc::new(accounts_sparse),
                        belief_sparse,
                    })
                    .is_err()
                {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} SealAck 发送失败"),
                    });
                    break;
                }
                state.seal_shard_ns += shard_started.elapsed().as_nanos();
                state.seal_handle_ns += seal_handle_started.elapsed().as_nanos();
                // eager 分域守卫：记录 SealAck 发送点的日志长度基线。
                // ①日结 Drain 批次的即时记录（Seal 后、DayEnd 前到达）在
                //   日结隐式转正时保留（drain 前段=上一 tick 记录）；
                // ②Start 防御以基线判"Seal 后批次绕锁步"（超基线即证据）。
                state.seal_acked_len = Some(state.undo.len());
                state.batches_after_seal = 0;
            }
            GroupIn::EchoAccountsSparse { wanted } => {
                // P2-4a：生产回写段稀疏上行——只回驱动器 dirty 集指名的
                // 账户（P2-1b 已把**写回**稀疏化，但全量回声仍是每拍
                // 全名册 20000×8 堆 Vec 克隆+主线程 drop 的双热点）。
                // 全量语义由驱动器 dirty 写回承载（等价构造：取回的恰是
                // 原来要写的同一批值）；全量读面用 EchoAccounts 不变。
                // 回执集与请求集的精确一致由收集端校验（缺项
                // =RuntimeError 不静默）。
                let mut accounts: Vec<(LocalIdx, GroupAccount)> = Vec::with_capacity(wanted.len());
                for &local in &wanted {
                    let Some(account) = state.accounts.get(local as usize) else {
                        result = Err(RuntimeError::ProtocolInvariant {
                            detail: format!(
                                "组 {} 稀疏回声请求下标越界：local={local}，名册 {}",
                                state.group,
                                state.accounts.len()
                            ),
                        });
                        break;
                    };
                    accounts.push((local, (**account).clone()));
                }
                if result.is_err() {
                    abort.store(true, Ordering::SeqCst);
                    break;
                }
                let msg = UpMsg::GroupEchoSparse {
                    group: state.group,
                    accounts,
                };
                if up_tx.send(msg).is_err() {
                    abort.store(true, Ordering::SeqCst);
                    result = Err(RuntimeError::SendFailed {
                        detail: format!("组 {who} GroupEchoSparse 发送失败"),
                    });
                    break;
                }
            }
            GroupIn::EchoCandles => {
                // K 线投影面向交易部（协调者直发 desk 通道）；组收到=
                // 路由错误，显式失败。
                return Err(RuntimeError::ProtocolInvariant {
                    detail: format!("组 {} 收到 EchoCandles（路由错误）", state.group),
                });
            }
            GroupIn::Shutdown => {
                state.observed.push(Observed::Shutdown);
                // Drain 实体批次已先于 Shutdown 入队（FIFO）且即时相已
                // 落账（eager 分域）：期末名册须含全部回流——延迟相补齐
                // F4/F5/F6 后上交 Final。
                if let Err(e) = state.apply_deferred() {
                    abort.store(true, Ordering::SeqCst);
                    let _ = up_tx.send(UpMsg::Failed {
                        who,
                        error: e.clone(),
                    });
                    result = Err(e);
                    break;
                }
                if !state.retail_orders.is_empty() {
                    if let Err(error) = state
                        .retail_tick_moment()
                        .and_then(|moment| state.flush_retail_fills(moment))
                    {
                        abort.store(true, Ordering::SeqCst);
                        let _ = up_tx.send(UpMsg::Failed {
                            who,
                            error: error.clone(),
                        });
                        result = Err(error);
                    }
                }
                break;
            }
        }
    }
    state.discard_pending_admin();
    let final_state = state.final_state();
    let send = up_tx.send(UpMsg::GroupFinal(Box::new(final_state)));
    if result.is_ok() {
        if let Err(_e) = send {
            result = Err(RuntimeError::SendFailed {
                detail: format!("组 {} GroupFinal 发送失败", who),
            });
        }
    }
    result
}

// Sol 二审修复集 3 红证（受理身份关联）：组内最小决策链态直调
// apply_staging——外来单的成交/终结事实不得触碰本票执行腿。
// ═══ Sol 五审件 3（四审 A1 指定回归）：正常关停 >50ms 空闲窗 × 在途资源 ═══

#[cfg(all(test, libos_native))]
mod v5_shutdown_idle_window_tests {
    #[cfg(test)]
    use super::{
        group_main, Arc, AtomicBool, DeskBatch, Entity, GroupAccount, GroupIn, GroupSetup,
        GroupState, Observed, Ordering, TickPlan, UpMsg,
    };

    /// 四审 A1 关停竞态的确定性回归：正常关停（Drain→Shutdown→Final
    /// 消息协议）期间 **不置** worker_shutdown 永久标记——空闲 worker
    /// 必须持续等待 Shutdown 消息（协议退出），且
    /// Shutdown 处理 apply_staging 把在途回流实体落账。此前标记驱退
    /// 会使空闲 worker 在 >50ms 窗内提前退出上交 Final，漏合入退款。
    /// 构造：真实组线程通道；Batch（CashRefund 500）入 staging 未落账；
    /// 闲置 120ms（覆盖历史提前退出窗口）；发 Shutdown；
    /// 断言 Final 经协议上交且退款已落账（旧缺陷形态=提前 Final 且
    /// 现金停留在 10_000_000）。
    #[test]
    fn v5_shutdown_over_50ms_idle_window_applies_staged_refunds() {
        let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
        let (desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
        let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
        let abort = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let capture = Arc::new(std::sync::Mutex::new(
            crate::verification_evidence::current_phase_timing_binding(),
        ));
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(10_000_000, 1)],
            chunk: 8,
            lot: 100,
            config: Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        state.cur_tick = 1;
        state.cur_round = 0;
        let handle = {
            let abort = Arc::clone(&abort);
            let shutdown_flag = Arc::clone(&shutdown_flag);
            let capture = Arc::clone(&capture);
            std::thread::spawn(move || {
                group_main(
                    state,
                    vec![desk_tx],
                    group_rx,
                    crate::runtime::worker_context::WorkerContext {
                        up_tx,
                        abort,
                        shutdown: shutdown_flag,
                        watchdog: crate::runtime::watchdog::WatchdogConfig {
                            normal: std::time::Duration::from_secs(30),
                            long: std::time::Duration::from_secs(120),
                        },
                        capture,
                    },
                )
            })
        };
        // 在途资源：退款实体入 staging（未落账——正常关停的典型在途面）。
        group_tx
            .send(GroupIn::Batch(DeskBatch {
                repurchase: Vec::new(),
                stock: 0,
                tick: 1,
                round: 0,
                entities: vec![Entity::CashRefund {
                    local: 0,
                    amount: 500,
                }],
                fills: Vec::new(),
                receipts: Vec::new(),
            }))
            .expect("Batch 入队");
        // 等过历史提前退出窗口，期间不能丢弃待结的回流。
        std::thread::sleep(std::time::Duration::from_millis(120));
        // 正常关停消息（协议路径——不置永久标记）。
        group_tx.send(GroupIn::Shutdown).expect("Shutdown 发送");
        let outcome = handle.join().expect("组线程退出");
        outcome.expect("正常关停协议成功（无失败）");
        // Final 必经协议上交；期末账户含在途回流落账。
        let final_state = match up_rx.recv_deadline(std::time::Duration::from_secs(5), false) {
            Ok(UpMsg::GroupFinal(f)) => *f,
            other => panic!("期望 GroupFinal，收到 {other:?}"),
        };
        assert_eq!(
            final_state.accounts[0].cash, 10_000_500,
            "在途退款实体在 Shutdown 处 apply_staging 落账（>50ms 空闲窗不丢回流）"
        );
        assert!(
            final_state
                .observed
                .iter()
                .any(|o| matches!(o, Observed::Shutdown)),
            "Shutdown 消息被协议处理（非标记驱退）"
        );
        // 永久标记全程未置位（正常关停不旁路协议）。
        assert!(
            !shutdown_flag.load(Ordering::SeqCst),
            "正常关停不置 worker_shutdown 永久标记"
        );
        assert!(!abort.load(Ordering::SeqCst), "无 Abort");
    }

    /// World 级正常关停协议回归（与上行循环级测试互补）：真实世界跑一拍
    /// 后正常 shutdown——全部组的期末观察日志必须含 Shutdown（消息协议
    /// 路径；重引"关停前置永久标记"的缺陷形态下，空闲组在标记驱退中
    /// 提前退出、Shutdown 消息不被处理，observed 缺项即显红）。
    #[test]
    fn v5_world_shutdown_reaches_all_groups_via_message_protocol() {
        let spec = crate::runtime::skeleton_tests::basic_spec(
            2,
            1,
            1,
            Box::new(|_g| Box::new(|_t, _r| TickPlan::default())),
        );
        let mut world = crate::runtime::world::World::spawn(
            spec,
            crate::calendar::TradingCalendar::current_default_calendar()
                .expect("显式 raw Calendar 政策合法"),
        )
        .expect("世界构造");
        world.run_ticks(1).expect("首拍");
        let report = world.shutdown().expect("正常关停成功");
        assert_eq!(report.group_finals.len(), 2, "两组期末态齐");
        for final_state in &report.group_finals {
            assert!(
                final_state
                    .observed
                    .iter()
                    .any(|o| matches!(o, Observed::Shutdown)),
                "组 {} 的 Shutdown 经消息协议处理（非标记驱退提前退出）",
                final_state.group
            );
        }
        for (who, result) in &report.worker_results {
            assert!(result.is_ok(), "worker {who:?} 正常退出：{result:?}");
        }
    }
}

/// Sol 五审再复核 P1-2（确定性 seam 落地后的 World 级回归）：
/// 组 Shutdown 广播前注入 120ms 停顿（World::shutdown_stall_
/// for_test——四审竞态窗"协调者停顿>50ms"的真实复现）。若重引
/// "关停前置永久标记"缺陷，空闲组在停顿窗内被标记驱退提前退出、
/// Shutdown 消息不被处理 → observed 缺项显红（此前无 seam 时该
/// 缺陷被 32/32 漏检——再复核实证）。
#[cfg(all(test, libos_native))]
#[test]
fn v5_world_shutdown_stall_window_keeps_message_protocol() {
    let spec = crate::runtime::skeleton_tests::basic_spec(
        2,
        1,
        1,
        Box::new(|_g| Box::new(|_t, _r| TickPlan::default())),
    );
    let mut world = crate::runtime::world::World::spawn(
        spec,
        crate::calendar::TradingCalendar::current_default_calendar()
            .expect("显式 raw Calendar 政策合法"),
    )
    .expect("世界构造");
    world.run_ticks(1).expect("首拍");
    world.shutdown_stall_for_test = Some(std::time::Duration::from_millis(120));
    let report = world.shutdown().expect("正常关停成功（停顿窗不破坏协议）");
    assert_eq!(report.group_finals.len(), 2, "两组期末态齐");
    for final_state in &report.group_finals {
        assert!(
            final_state
                .observed
                .iter()
                .any(|o| matches!(o, Observed::Shutdown)),
            "组 {} 的 Shutdown 经消息协议处理（停顿窗内不被标记驱退）",
            final_state.group
        );
    }
    for (who, result) in &report.worker_results {
        assert!(result.is_ok(), "worker {who:?} 正常退出：{result:?}");
    }
}

#[cfg(test)]
mod sol_recheck3_tests {
    use super::*;

    /// 最小组态：单账户单股，手工置入计划+执行腿+已受理在途票
    /// （身份=order_id_of((0, 5))——serial 5 为本票，他单用其他 serial）。
    pub(super) fn chain_harness(side: Side) -> GroupState {
        chain_harness_target(side, 200)
    }

    /// 同 chain_harness，但计划目标/执行腿/子单量可变（terminal fixture
    /// 用小目标 100——全额成交即 Completed，不依赖巨量成交）。
    fn chain_harness_target(side: Side, target: u64) -> GroupState {
        chain_harness_stocks(side, target, 1)
    }

    /// 多股变体（风险观察多股/权重断言）：只把股票数与目录扩到
    /// `n_stocks`，计划与在途票仍在 StockId(0)。
    pub(super) fn chain_harness_stocks(side: Side, target: u64, n_stocks: usize) -> GroupState {
        chain_harness_roster(side, target, n_stocks, vec![crate::AccountId(9)])
    }

    /// 名册可替换变体（非零 roster_offset / 多账户隔离断言）。
    pub(super) fn chain_harness_roster(
        side: Side,
        target: u64,
        n_stocks: usize,
        account_ids: Vec<crate::AccountId>,
    ) -> GroupState {
        assert!(n_stocks >= 1, "至少一股");
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(10_000_000, n_stocks)],
            chunk: 8,
            lot: 100,
            config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
            catalog: crate::stock::StockCatalog::from_metas(
                (0..n_stocks)
                    .map(|id| crate::stock::StockMeta::new(format!("{:06}", 600_000 + id)))
                    .collect(),
            )
            .expect("目录构造"),
            initial_company_facts: Arc::new(
                crate::company::CompanyReadFacts::new(
                    (0..n_stocks)
                        .map(|id| {
                            (
                                crate::StockId(id as u32),
                                crate::company::CompanyId(id as u32),
                            )
                        })
                        .collect(),
                    (0..n_stocks)
                        .map(|id| {
                            (
                                crate::company::CompanyId(id as u32),
                                (crate::company::CompanyKind::Industrial, 1_000_000),
                            )
                        })
                        .collect(),
                )
                .expect("fixture 发行人事实合法"),
            ),
            chain_params: account_ids.iter().map(|_| None).collect(),
            account_ids,
            auction_ticks: 0,
            closing_auction_ticks: 3,
            session_seed: 1,
            urgency_policy: crate::plans::UrgencyPolicy::default(),
            max_order_qty_limit: Default::default(),
            tick_size_cents: Default::default(),
        }));
        state
            .install_initial_company_facts(Arc::clone(
                &state
                    .root_projection
                    .as_ref()
                    .expect("fixture root 在位")
                    .initial_company_facts,
            ))
            .expect("fixture 构造静点安装公司事实");
        state.cur_tick = 1;
        state.cur_round = 0;
        let civil_date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            calendar: crate::runtime::calendar_test_support::open_tick(
                state.cur_tick,
                state.ticks_per_day,
                state.auction_ticks,
                state.closing_auction_ticks,
                1,
                civil_date,
            ),
            tick: state.cur_tick,
            market_minute: 0,
            civil_date,
            stocks: Arc::new(Vec::new()),
        }));
        let account = crate::AccountId(9);
        let code = crate::StockId(0);
        let order_id = order_id_of(&(0, 5));
        let pid = state
            .plan_book
            .create(crate::plans::PlanOpen {
                account,
                code,
                direction: side,
                target: crate::plans::PlanTarget::ShareCount(target),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: 3_000,
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: 8_000,
                urgency: crate::plans::Urgency::Normal,
                horizon_trading_days: 5,
                created_trading_day: 0,
            })
            .expect("计划创建");
        state
            .plan_book
            .install_execution(pid, target, crate::money::Money::from_cents(1_000), 240)
            .expect("执行腿登记");
        state
            .plan_book
            .record_child_submitted(account, &code, side, order_id, target, 0)
            .expect("子单身份登记");
        state.child_in_flight.insert(
            (account, code),
            ChildTicket {
                qty: target,
                side,
                price: 1_000,
                order_id: Some(order_id),
                remaining: target,
                charged_cents: 0,
                repurchase: None,
            },
        );
        state
    }

    /// 首日 SSE 休市、次日首开市：重构撤子单与修订必须共用本股 ordinal 0。
    #[test]
    fn restructure_releases_child_on_stock_day_after_first_reopen() {
        use crate::calendar::{
            CalendarExchange, CalendarPolicy, CivilDate, OfficialCoverageEntry, TradingCalendar,
        };
        use crate::session::exchange_calendar_model::{
            SessionTickLayout, SharedClockInput, SharedDayProgress,
        };
        use crate::session::market_calendar_context::MarketCalendarSource;

        let start = CivilDate::from_iso("2030-01-02").unwrap();
        let current = CivilDate::from_iso("2030-01-03").unwrap();
        let mut policy = CalendarPolicy::current_default_policy().unwrap().spec();
        // 合成休市差异仅服务测试，不预测 2030 年交易所公告。
        policy.official_coverage.push(OfficialCoverageEntry::new(
            CalendarExchange::Sse,
            2030,
            vec![(start, start)],
            "synthetic-test".into(),
            "synthetic-test".into(),
        ));
        policy
            .official_coverage
            .sort_by_key(|entry| (entry.exchange, entry.year));
        let calendar =
            TradingCalendar::from_policy(CalendarPolicy::from_parts(policy).unwrap()).unwrap();
        let source = MarketCalendarSource::new(
            calendar,
            start,
            vec![
                (crate::StockId(0), CalendarExchange::Sse),
                (crate::StockId(1), CalendarExchange::Szse),
            ],
        )
        .unwrap();
        let calendar = source
            .day(current)
            .unwrap()
            .tick(
                SessionTickLayout {
                    ticks_per_day: 240,
                    auction_ticks: 0,
                    closing_auction_ticks: 0,
                },
                SharedClockInput {
                    tick: 240,
                    completed_shared_sessions: 1,
                    progress: SharedDayProgress::Trading { completed_ticks: 0 },
                },
            )
            .unwrap();
        assert_eq!(
            calendar
                .before_projection()
                .completed_shared_session_count(),
            1
        );
        assert_eq!(
            calendar
                .before_projection()
                .stock(crate::StockId(0))
                .unwrap()
                .date_session_ordinal(),
            Some(0)
        );

        let mut state = chain_harness(Side::Buy);
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            tick: 241,
            market_minute: 240,
            civil_date: current,
            stocks: Arc::new(Vec::new()),
            calendar,
        }));
        let account = crate::AccountId(9);
        let code = crate::StockId(0);
        let plan_id = state
            .plan_book
            .active_investor_plan(account, &code)
            .unwrap()
            .plan_id();
        let mut market = crate::strategy::MarketView {
            tick: 240,
            market_minute: 240,
            stocks: std::collections::BTreeMap::new(),
        };
        market.stocks.insert(
            code,
            crate::strategy::StockView {
                best_bid: None,
                best_ask: None,
                last_price: Money::from_cents(1_000),
                max_buy_price: Money::from_cents(1_100),
                daily_upper_limit: Money::from_cents(1_100),
                daily_lower_limit: Money::ZERO,
                min_sell_price: Money::from_cents(900),
                recent_prices: Vec::new(),
                recent_market_minute_prices: Vec::new(),
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        );
        let revision = crate::plans::PlanRevision {
            reason: crate::plans::RevisionReason::ConstraintsChanged,
            trading_day: 0,
            direction: Side::Buy,
            target: crate::plans::PlanTarget::ShareCount(300),
            opinion: state.plan_book.plan(plan_id).unwrap().opinion(),
            confidence_bp: 8_000,
            urgency: crate::plans::Urgency::Normal,
            below_filled_rationale: None,
        };
        let mut cancels = Vec::new();
        state.apply_lifecycle_action(
            crate::session::PlanLifecycleAction::Restructure {
                account,
                plan_id,
                code,
                child_order_id: Some(order_id_of(&(0, 5))),
                terminating: false,
                revision,
            },
            &market,
            0,
            account,
            &crate::information::NpcInformationState::new(account),
            &mut cancels,
        );
        let plan = state.plan_book.plan(plan_id).unwrap();
        assert_eq!(plan.last_event_trading_day(), 0);
        assert_eq!(plan.review().last_review_trading_day, 0);
        assert_eq!(plan.target(), crate::plans::PlanTarget::ShareCount(300));
        assert!(plan.active_child_order_id().is_none());
        assert_eq!(cancels, vec![(0, 0, 5)]);
    }

    // Sol 三审修复 3：terminal 记录小型确定性 fixture——target=100 的买
    // 计划经**全额成交**（filled==target）到 Completed（不依赖巨量成交或
    // D3b 复审终止路径）；腿清空、在途票释放（EchoPlans 的组簿内容面）。
    #[test]
    fn sol4th_full_fill_completes_plan_to_terminal() {
        let mut state = chain_harness_target(Side::Buy, 100);
        let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            tick: 1,
            market_minute: 0,
            civil_date: date,
            stocks: Arc::new(Vec::new()),
            calendar: crate::runtime::calendar_test_support::open_tick(
                1,
                state.ticks_per_day,
                state.auction_ticks,
                state.closing_auction_ticks,
                1,
                date,
            ),
        }));
        std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 1_000_000;
        state
            .apply_batch_immediate(
                batch(
                    Vec::new(),
                    vec![FillFact {
                        order: (0, 5),
                        owner: (0, 0),
                        side: Side::Buy,
                        price: 900,
                        qty: 100,
                        commission: 500,
                        stamp_tax: 0,
                        transfer_fee: 1,
                    }],
                ),
                1,
                0,
            )
            .expect("有效全额成交事实正常应用");
        state.apply_deferred().expect("全额成交正常推进");
        // terminal 记录不再出现在 active 面——按 id 直查（记录保留在簿）。
        let plan = state
            .plan_book
            .plan_ids()
            .find_map(|pid| {
                state
                    .plan_book
                    .plan(pid)
                    .ok()
                    .filter(|p| p.account() == crate::AccountId(9))
            })
            .expect("terminal 计划记录仍在簿");
        assert!(
            matches!(plan.status(), crate::plans::PlanStatus::Completed),
            "filled==target ⇒ Completed（实际 {:?}）",
            plan.status()
        );
        assert!(
            plan.execution().is_none(),
            "terminal 后执行腿清空（无悬挂在途）"
        );
        assert!(
            plan.active_child_order_id().is_none(),
            "terminal 后在途子单身份清空"
        );
        assert!(
            !state
                .child_in_flight
                .contains_key(&(crate::AccountId(9), crate::StockId(0))),
            "全成票释放（下一轮可再报价）"
        );
    }

    fn batch(entities: Vec<Entity>, fills: Vec<FillFact>) -> DeskBatch {
        DeskBatch {
            repurchase: Vec::new(),
            stock: 0,
            tick: 1,
            round: 0,
            entities,
            fills,
            receipts: Vec::new(),
        }
    }

    // 3b：票已有身份（serial 5）时，外来单（serial 77）的成交事实必须
    // 显式失败——此前以票身份推进外来单的成交量（执行腿被静默吃掉）。
    #[test]
    fn sol3_fill_with_foreign_order_fails_instead_of_eating_the_leg() {
        let mut state = chain_harness(Side::Buy);
        state
            .apply_batch_immediate(
                batch(
                    Vec::new(),
                    vec![FillFact {
                        order: (0, 77),
                        owner: (0, 0),
                        side: Side::Buy,
                        price: 1_000,
                        qty: 50,
                        commission: 0,
                        stamp_tax: 0,
                        transfer_fee: 0,
                    }],
                ),
                1,
                0,
            )
            .expect("合法外来成交事实正常应用");
        // Sol 六审勘正：外来同键单成交=合法形态（意图路由/测试注入）——
        // 跳过不误挂（Ok 且余量不动），不再显式失败（原 Err 形态实测会
        // 杀死合法外来单的拍——sol7th_foreign 场景红证）。
        state
            .apply_deferred()
            .expect("外来单成交跳过（不构成失败）");
        let plan = state
            .plan_book
            .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
            .expect("计划仍在簿");
        assert_eq!(
            plan.active_child_remaining_qty(),
            Some(200),
            "执行腿余量不被外来单吃掉（跳过——原缺陷形态为静默吃掉 50）"
        );
    }

    // 2：挂 200 成 100 后——组持仓读面加回**真实未成交余量**（100），
    // 不再按原挂出量（200）——与 session 镜像（pending_sell_qty）同口径。
    #[test]
    fn sol2_held_read_face_tracks_remaining_after_partial_fill() {
        let mut state = chain_harness(Side::Sell);
        // 卖出扣除后（挂单在途）：在手 0；挂出时镜像加 200。
        std::sync::Arc::make_mut(&mut state.accounts[0]).shares[0] = 0;
        std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
        state
            .apply_batch_immediate(
                batch(
                    Vec::new(),
                    vec![FillFact {
                        order: (0, 5),
                        owner: (0, 0),
                        side: Side::Sell,
                        price: 1_000,
                        qty: 100,
                        commission: 0,
                        stamp_tax: 50,
                        transfer_fee: 1,
                    }],
                ),
                1,
                0,
            )
            .expect("有效部分成交事实正常应用");
        state.apply_deferred().expect("本单部分成交正常推进");
        // session 镜像口径（fill 推进减 fill.qty）。
        assert_eq!(state.accounts[0].pending_sell_qty[0], 100, "镜像减成交部分");
        // 组读面必须同口径：在手(0)+在途余量(100)=100——原挂出量口径=200。
        let held = held_qty_with_pending_at(
            &state.accounts[0].shares,
            &state.child_in_flight,
            &[crate::AccountId(9)],
            0,
            0,
        );
        assert_eq!(
            held, 100,
            "组持仓读面=在手+真实未成交余量（与 session 镜像一致）"
        );
        // 票余量与镜像一致（三面统一）。
        let ticket = state
            .child_in_flight
            .get(&(crate::AccountId(9), crate::StockId(0)))
            .expect("部分成交票保留");
        assert_eq!(ticket.remaining, 100, "票实时余量=挂出−成交");
        // Sol 四审修复 1：卖腿不占 purse（charged 仅买腿累计）。
        assert_eq!(ticket.charged_cents, 0, "卖腿无 desk purse 扣减累计");
    }

    // Sol 四审修复 1 红证：live purse 按 **desk 实际占用** 维护——价优
    // 部分成交后 desk 仍持有价优差额（三审反例：限价 1000 挂 200、100 股
    // 以 900 成交：purse0=200502、desk 扣减=90000+500+1=90501、desk 余额
    // =110001；重算下界=100001，漏计 10000）。预期全部由字面 desk 扣减
    // 语义推导（总现金−Σcharge 与 加回值= purse0−Σcharge），不复用实现
    // 的费用 helper。
    #[test]
    fn sol4th_buy_purse_tracks_desk_occupancy_with_price_improvement() {
        let mut state = chain_harness(Side::Buy);
        // 挂出扣款：总现金 1_000_000，purse0=200000 对价+500 最低佣金
        // +2 过户费=200502（desk 余额语义独立推导）。
        const PURSE0: i64 = 200_000 + 500 + 2;
        const CHARGE: i64 = 90_000 + 500 + 1;
        std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 1_000_000 - PURSE0;
        std::sync::Arc::make_mut(&mut state.accounts[0]).buy_purse_held_cents = PURSE0;
        state
            .apply_batch_immediate(
                batch(
                    Vec::new(),
                    vec![FillFact {
                        order: (0, 5),
                        owner: (0, 0),
                        side: Side::Buy,
                        price: 900,
                        qty: 100,
                        commission: 500,
                        stamp_tax: 0,
                        transfer_fee: 1,
                    }],
                ),
                1,
                0,
            )
            .expect("有效部分成交事实正常应用");
        state.apply_deferred().expect("本单部分成交正常推进");
        let face = cash_with_pending_at(&state.accounts[0]);
        assert_eq!(
            face,
            1_000_000 - CHARGE,
            "总现金读面=总现金−desk 实际扣减（价优差额仍在 desk）"
        );
        assert_eq!(
            face - state.accounts[0].cash,
            PURSE0 - CHARGE,
            "在途 purse 加回=desk 余额 110001（价优差额不漏计——重算下界=100001 显红）"
        );
        state
            .apply_batch_immediate(
                batch(
                    vec![Entity::CashRefund {
                        local: 0,
                        amount: 10_000,
                    }],
                    Vec::new(),
                ),
                1,
                0,
            )
            .expect("实际价优退款落账");
        state.apply_deferred().expect("退款批次收尾");
        assert_eq!(cash_with_pending_at(&state.accounts[0]), 1_000_000 - CHARGE);
        assert_eq!(state.accounts[0].buy_purse_held_cents, 100_001);
        assert_eq!(state.accounts[0].cash, 1_000_000 - PURSE0 + 10_000);
        // Abort 验证：票占用随 undo 冲回——读面恢复挂出全额。
        state.rollback();
        let face_after = cash_with_pending_at(&state.accounts[0]);
        assert_eq!(
            face_after - state.accounts[0].cash,
            PURSE0,
            "Abort 冲回 charged——在途 purse 恢复挂出全额"
        );
    }

    #[test]
    fn active_order_count_survives_u16_boundary_and_rollback() {
        let mut state = chain_harness(Side::Sell);
        let count = &mut std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0];
        *count = u16::MAX.into();
        *count += 1;
        state
            .apply_batch_immediate(
                batch(
                    vec![Entity::Closed {
                        local: 0,
                        order_serial: 88,
                    }],
                    Vec::new(),
                ),
                1,
                0,
            )
            .unwrap();
        assert_eq!(u64::from(state.accounts[0].foreign_active[0]), 65_535);
        state.rollback();
        assert_eq!(u64::from(state.accounts[0].foreign_active[0]), 65_536);
    }

    // 3c：Closed 按订单身份关联释放——他单（serial 88）的终结不释放本票
    // （serial 5）；本单的 Closed 正常释放（票+执行腿）。
    #[test]
    fn sol3_closed_with_foreign_order_keeps_the_ticket() {
        let mut state = chain_harness(Side::Sell);
        std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
        state
            .apply_batch_immediate(
                batch(
                    vec![Entity::Closed {
                        local: 0,
                        order_serial: 88,
                    }],
                    Vec::new(),
                ),
                1,
                0,
            )
            .expect("他单终结批次即时相落账");
        state
            .apply_deferred()
            .expect("他单终结不构成失败（资源实体照常落账）");
        let key = (crate::AccountId(9), crate::StockId(0));
        assert!(
            state.child_in_flight.contains_key(&key),
            "他单的 Closed 不得释放本票（订单身份关联）"
        );
        let plan = state
            .plan_book
            .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
            .expect("计划仍在簿");
        assert!(
            plan.active_child_order_id().is_some(),
            "他单的 Closed 不得释放执行腿"
        );
        // 对照：本单（serial 5）的 Closed 正常释放。
        std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
        state
            .apply_batch_immediate(
                batch(
                    vec![Entity::Closed {
                        local: 0,
                        order_serial: 5,
                    }],
                    Vec::new(),
                ),
                1,
                0,
            )
            .expect("本单终结批次即时相落账");
        state.apply_deferred().expect("本单终结正常释放");
        assert!(
            !state.child_in_flight.contains_key(&key),
            "本单的 Closed 释放在途票"
        );
    }
    // Sol 三审修复 4：未受理票（order_id=None）的终结关联边界——同
    // (账户,股) 唯一挂出守卫下，未受理票的 Closed/拒收回执即本票的终结
    //（desk 对被拒单的 Closed 与回执共用同一 serial；票尚无受理身份可比
    // 对，(账户,股) 释放是唯一可判定关联）。固化现状语义：释放+卖量镜像
    // 回收；若实测发现错误语义即修（本测试为守卫锚）。
    #[test]
    fn sol4th_unaccepted_ticket_releases_on_closed_and_rejection() {
        // Closed 路径（未受理票）。
        let mut state = chain_harness(Side::Sell);
        let key = (crate::AccountId(9), crate::StockId(0));
        state.child_in_flight.get_mut(&key).expect("票在").order_id = None;
        std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
        std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
        // desk 真实形态：卖单终结 Closed 与余股回流 RefundedShares 成对
        //（镜像回收由 RefundedShares 实体驱动——Sol 五审统一口径）。
        state
            .apply_batch_immediate(
                batch(
                    vec![
                        Entity::RefundedShares { local: 0, qty: 200 },
                        Entity::Closed {
                            local: 0,
                            order_serial: 42,
                        },
                    ],
                    Vec::new(),
                ),
                1,
                0,
            )
            .expect("即时相落账");
        state.apply_deferred().expect("未受理票的 Closed 正常释放");
        assert!(
            !state.child_in_flight.contains_key(&key),
            "未受理票的 Closed 释放在途票（唯一挂出守卫下即本票终结）"
        );
        assert_eq!(
            state.accounts[0].pending_sell_qty[0], 0,
            "卖量镜像随释放回收（余量=挂出全额）"
        );
        // 拒收回执路径（未受理票——被拒单从未受理，serial 无身份可比）。
        let mut state = chain_harness(Side::Sell);
        state.child_in_flight.get_mut(&key).expect("票在").order_id = None;
        std::sync::Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
        std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = 200;
        // desk 拒收形态：RefundedShares（卖单原路退回）+ Closed 与回执
        // 同批（reject() 三件套）。
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: vec![
                        Entity::RefundedShares { local: 0, qty: 200 },
                        Entity::Closed {
                            local: 0,
                            order_serial: 43,
                        },
                    ],
                    fills: Vec::new(),
                    receipts: vec![crate::runtime::DeskReceipt {
                        order: (0, 43),
                        owner: (0, 0),
                        kind: crate::runtime::ReceiptKind::PriceOutOfBand,
                    }],
                },
                1,
                0,
            )
            .expect("未受理票的拒收回执正常应用");
        state.apply_deferred().expect("未受理票的拒收回执正常释放");
        assert!(
            !state.child_in_flight.contains_key(&key),
            "拒收回执释放在途票（被拒单即本票）"
        );
        assert_eq!(
            state.accounts[0].pending_sell_qty[0], 0,
            "卖量镜像随拒收释放回收"
        );
    }
}

#[cfg(test)]
mod sol_recheck1_tests {
    use super::*;

    /// 双买计划预算竞争 fixture：两股同价 1000（涨停 1100）、各余 100 股
    /// （order_size=100）、现金恰够一条腿（约 11.1 万）——预算分类的
    /// 优先级决定谁挂出子单（NewOpportunity=2 让位 ExistingPlan=1，
    /// 平手按信心倒序）。
    fn competing_plans_state() -> GroupState {
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(120_000, 2)],
            chunk: 8,
            lot: 100,
            config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        let account = crate::AccountId(9);
        let chain_params = crate::strategy::BeliefChainParams {
            position_step_bp: 1_000,
            margin: 0.05,
            order_size: 100,
            daily_plan_review: false,
        };
        state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
            catalog: crate::stock::StockCatalog::from_metas(vec![
                crate::stock::StockMeta::new("600000"),
                crate::stock::StockMeta::new("600001"),
            ])
            .expect("目录构造"),
            initial_company_facts: Arc::new(
                crate::company::CompanyReadFacts::new(
                    (0..2)
                        .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                        .collect(),
                    (0..2)
                        .map(|id| {
                            (
                                crate::company::CompanyId(id),
                                (crate::company::CompanyKind::Industrial, 1_000_000),
                            )
                        })
                        .collect(),
                )
                .expect("fixture 发行人事实合法"),
            ),
            account_ids: vec![account],
            auction_ticks: 2,
            closing_auction_ticks: 3,
            chain_params: vec![Some((chain_params, None))],
            session_seed: 1,
            urgency_policy: crate::plans::UrgencyPolicy::default(),
            max_order_qty_limit: [
                (crate::StockId(0), 1_000_000),
                (crate::StockId(1), 1_000_000),
            ]
            .into_iter()
            .collect(),
            tick_size_cents: [(crate::StockId(0), 1), (crate::StockId(1), 1)]
                .into_iter()
                .collect(),
        }));
        state
            .install_initial_company_facts(Arc::clone(
                &state
                    .root_projection
                    .as_ref()
                    .expect("fixture root 在位")
                    .initial_company_facts,
            ))
            .expect("fixture 构造静点安装公司事实");
        state.cur_tick = 1;
        state.cur_round = 0;
        // 计划 A（股 0，信心 3000）与计划 B（股 1，信心 9000）。
        for (stock, confidence) in [(0u32, 3_000u32), (1, 9_000)] {
            state
                .plan_book
                .create(crate::plans::PlanOpen {
                    account,
                    code: crate::StockId(stock),
                    direction: Side::Buy,
                    target: crate::plans::PlanTarget::ShareCount(100),
                    opinion: crate::plans::PlanOpinion {
                        signal_score_bp: 5_000,
                        source: crate::plans::OpinionSource::Blended,
                    },
                    confidence_bp: confidence,
                    urgency: crate::plans::Urgency::Normal,
                    horizon_trading_days: 5,
                    created_trading_day: 0,
                })
                .expect("计划创建");
        }
        state
    }

    fn snapshot_arc() -> std::sync::Arc<TickSnapshot> {
        let stock = |last: i64| super::super::protocol::StockPublic {
            daily_active_turnover_cents: 0,
            daily_active_trade_count: 0,
            last_price: last,
            last_close: last,
            best_bid: None,
            best_ask: None,
            max_buy_price: last * 11 / 10,
            daily_upper_limit: last * 11 / 10,
            daily_lower_limit: last * 9 / 10,
            min_sell_price: last * 9 / 10,
            recent_prices: Vec::new(),
            minute_closes: Vec::new(),
            minute_bars: std::sync::Arc::new(Vec::new()),
            daily_bars: Vec::new(),
            daily_active: None,
            daily_total_completed: 0,
            daily_total_traded: 0,
            volume_today: 0,
            order_book_imbalance: 0.0,
            public_cutoff_serial: 0,
            depth_bids: Vec::new(),
            depth_asks: Vec::new(),
        };
        std::sync::Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            calendar: super::super::calendar_test_support::open_tick(
                1,
                240,
                2,
                0,
                2,
                crate::calendar::CivilDate::from_iso("2026-01-05").unwrap(),
            ),
            // tick 0 < auction_ticks=2 ⇒ 竞价相位（空簿回退 last 价——
            // decide_plan_quote 可 Submit，无需估值条目）。
            tick: 0,
            market_minute: 0,
            civil_date: crate::calendar::CivilDate::from_ymd(2026, 1, 5).expect("日期合法"),
            stocks: std::sync::Arc::new(vec![stock(1_000), stock(1_000)]),
        })
    }

    fn personal(account: crate::AccountId) -> crate::session::PlanPersonalState {
        let mut rng = crate::session::SplitMix64::new(7);
        let profile = crate::strategy::StrategyProfile::Institution(
            crate::strategy::InstitutionStyle::Balanced,
        );
        let analysis =
            crate::strategy::derive_analysis_profile(&profile, account, &mut rng).unwrap();
        crate::session::PlanPersonalState {
            attention: crate::session::NpcAttentionState {
                information_cadence: crate::session::notices::NpcInformationCadence::Immediate,
                next_information_check: crate::calendar::CivilInstant::new(
                    crate::calendar::CivilDate::from_ymd(2026, 1, 5).expect("日期合法"),
                    0,
                )
                .expect("午夜有效"),
                base_probability: 1.0,
                next_attention_candidate_tick: 0,
                rng_state: 1,
            },
            watchlist: crate::experience::PersonalWatchlist::new(),
            price_memory: crate::experience::PersonalPriceMemory::default(),
            history_reads: crate::experience::PersonalHistoryReadLedger::default(),
            information: crate::information::NpcInformationState::new(account),
            belief: crate::strategy::BeliefBook::new(account, profile, analysis, &mut rng),
        }
    }

    fn intraday_fixture(last: i64) -> (GroupState, Arc<TickSnapshot>) {
        let mut state = competing_plans_state();
        let mut snapshot = snapshot_arc();
        let input = Arc::make_mut(&mut snapshot);
        input.tick = 12;
        input.calendar =
            super::super::calendar_test_support::open_tick(12, 240, 2, 0, 2, input.civil_date);
        let stock = &mut Arc::make_mut(&mut input.stocks)[0];
        stock.last_price = last;
        stock.daily_active_trade_count = 1;
        stock.best_bid = Some(last - 1);
        stock.best_ask = Some(last + 1);
        let acct = Arc::make_mut(&mut state.accounts[0]);
        acct.cash = 100_000_000;
        acct.shares[0] = 100_000;
        acct.invested_cents[0] = 100_000_000;
        let owner = personal(crate::AccountId(9));
        state.belief_states = vec![Some(crate::runtime::world::BeliefParticipantSnapshot {
            watchlist: owner.watchlist,
            price_memory: owner.price_memory,
            information: owner.information,
            belief: owner.belief,
            attention: owner.attention,
            history_reads: owner.history_reads,
            retail_experience: None,
        })];
        state.snapshot = Some(Arc::clone(&snapshot));
        (state, snapshot)
    }

    #[test]
    fn paused_buy_withdrawal_keeps_child_until_cancellation_is_possible() {
        use crate::plans::{PauseReason, PlanEvent, PlanRevision, PlanStatus, RevisionReason};
        let account = crate::AccountId(9);
        let code = crate::StockId(0);
        let child = crate::OrderId(42);
        let owner = personal(account);
        let (mut state, continuous) = intraday_fixture(1000);
        intraday_plan(&mut state, Side::Buy, 3000, crate::plans::Urgency::Normal);
        let id = state
            .plan_book
            .active_investor_plan(account, &code)
            .unwrap()
            .plan_id();
        let projection = state.root_projection.clone().unwrap();
        let quote = |state: &mut GroupState, snapshot: &Arc<TickSnapshot>| {
            state.snapshot = Some(Arc::clone(snapshot));
            state
                .chain_quote_children(
                    0,
                    account,
                    &projection,
                    &owner,
                    snapshot,
                    &super::super::decision::build_market_view(snapshot),
                    &[id],
                )
                .unwrap()
        };
        let auction = snapshot_arc();
        assert_eq!(quote(&mut state, &auction).0.len(), 1);
        assert!(state
            .plan_book
            .record_child_submitted(account, &code, Side::Buy, child, 100, 0)
            .unwrap());
        state
            .child_in_flight
            .get_mut(&(account, code))
            .unwrap()
            .order_id = Some(child);
        state
            .plan_book
            .apply(
                id,
                PlanEvent::Paused {
                    reason: PauseReason::RiskPressure,
                    trading_day: 0,
                },
            )
            .unwrap();
        // 弱负信号触发同向修订。复审保留不可撤子单，接下来的报价必须同样等待。
        state
            .plan_book
            .apply(
                id,
                PlanEvent::Revised {
                    revision: PlanRevision {
                        reason: RevisionReason::SignalShift,
                        trading_day: 0,
                        direction: Side::Buy,
                        target: crate::plans::PlanTarget::ShareCount(100),
                        opinion: crate::plans::PlanOpinion {
                            signal_score_bp: -1,
                            source: crate::plans::OpinionSource::Blended,
                        },
                        confidence_bp: 3000,
                        urgency: crate::plans::Urgency::Normal,
                        below_filled_rationale: None,
                    },
                },
            )
            .unwrap();
        let (ops, cancels) = quote(&mut state, &auction);
        assert!(ops.is_empty() && cancels.is_empty());
        let plan = state.plan_book.plan(id).unwrap();
        assert_eq!(plan.active_child_order_id(), Some(child));
        assert!(matches!(plan.status(), PlanStatus::Paused { .. }));
        assert!(state
            .plan_book
            .record_child_fill(account, &code, Side::Buy, child, 40, 0)
            .unwrap());
        let (ops, cancels) = quote(&mut state, &continuous);
        assert!(ops.is_empty());
        assert_eq!(cancels, vec![(0, 0, 42)]);
        let plan = state.plan_book.plan(id).unwrap();
        assert_eq!(plan.filled_qty(), 40);
        assert!(matches!(plan.status(), PlanStatus::Terminated { .. }));
    }

    #[test]
    fn institution_review_cancellation_uses_the_matching_phase_at_both_edges() {
        use crate::session::PlanReviewHost;
        let (mut state, template) = intraday_fixture(1000);
        state.ticks_per_day = 255;
        let projection = Arc::get_mut(state.root_projection.as_mut().unwrap()).unwrap();
        projection.auction_ticks = 15;
        projection.closing_auction_ticks = 3;
        for (daily_tick, expected) in [(15, false), (16, true), (252, true), (253, false)] {
            let mut snapshot = (*template).clone();
            state.cur_tick = 255 + daily_tick;
            snapshot.tick = state.cur_tick;
            snapshot.calendar = super::super::calendar_test_support::open_tick(
                state.cur_tick,
                255,
                15,
                3,
                2,
                snapshot.civil_date,
            );
            state.snapshot = Some(Arc::new(snapshot.clone()));
            let account = crate::AccountId(9);
            let person = personal(account);
            let host = GroupReviewHost {
                state: &state,
                local: 0,
                _account: account,
                market: super::super::decision::build_market_view(&snapshot),
                belief: &person.belief,
                information: &person.information,
                minutes_by_code: Default::default(),
                moment: crate::experience::ExperienceMoment {
                    civil_date: snapshot.civil_date,
                    trading_day: 1,
                    market_minute: 240,
                },
            };
            assert_eq!(host.child_cancellable_now(), expected, "第 {daily_tick} 拍");
        }
    }

    #[test]
    fn intraday_paused_plan_cannot_buy_the_dip_or_post_bids() {
        for last in [980, 1000, 1020] {
            let (mut state, snapshot) = intraday_fixture(last);
            let plan = state
                .plan_book
                .active_investor_plan(crate::AccountId(9), &crate::StockId(0))
                .unwrap();
            let id = plan.plan_id();
            let collect = |state: &GroupState| {
                (12..76)
                    .flat_map(|tick| {
                        state
                            .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                            .unwrap()
                    })
                    .collect::<Vec<_>>()
            };
            let before = collect(&state);
            if last <= 1000 {
                assert!(before.iter().any(|op| op.side == Side::Buy));
            }
            state
                .plan_book
                .apply(
                    id,
                    crate::plans::PlanEvent::Paused {
                        reason: crate::plans::PauseReason::IntradayDropAcceleration,
                        trading_day: 0,
                    },
                )
                .unwrap();
            let after = collect(&state);
            assert!(after.iter().all(|op| op.side == Side::Sell));
            if last >= 1000 {
                assert!(after.iter().any(|op| op.side == Side::Sell));
            }
        }
    }

    #[test]
    fn intraday_individual_loss_response_observes_true_cost() {
        use crate::strategy::{InstitutionExperiencePolicy, InstitutionLossResponse};
        let (mut state, snapshot) = intraday_fixture(930);
        state.plan_book = crate::plans::PlanBook::default();
        let buys = |state: &GroupState| {
            state
                .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
                .unwrap()
                .iter()
                .any(|op| op.side == Side::Buy)
        };
        assert!(buys(&state), "HoldOrAdd 仍可独立回补");
        state.belief_states[0]
            .as_mut()
            .unwrap()
            .belief
            .set_institution_policy(
                InstitutionExperiencePolicy::new(
                    1,
                    InstitutionLossResponse::PauseAndReview,
                    700,
                    1500,
                    2000,
                    1000,
                    3,
                    500,
                )
                .unwrap(),
            );
        assert!(!buys(&state), "本人亏损到门槛时，底仓交易也须暂停买入");
        let acct = Arc::make_mut(&mut state.accounts[0]);
        acct.shares[0] = 50_000;
        acct.pending_sell_qty[0] = 50_000;
        acct.invested_cents[0] = 95_000_000;
        assert!(buys(&state), "挂卖余量仍属本人，成本 950 分而非 1900 分");
        let belief = &mut state.belief_states[0].as_mut().unwrap().belief;
        belief.experience_mut().peak_equity = Some(Money::from_cents(100_000_000));
        belief
            .observe_institution_account_risk(
                Money::from_cents(75_000_000),
                crate::experience::ExperienceMoment {
                    civil_date: snapshot.civil_date,
                    trading_day: 0,
                    market_minute: 0,
                },
            )
            .unwrap();
        assert!(!buys(&state), "无需活动计划也须尊重账户风险暂停");
    }

    #[test]
    fn intraday_draws_are_personal_and_replayable() {
        let (mut state, snapshot) = intraday_fixture(1020);
        state.plan_book = crate::plans::PlanBook::default();
        let orders = |state: &GroupState| {
            (12..44)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let first = orders(&state);
        assert_eq!(first, orders(&state));
        Arc::get_mut(state.root_projection.as_mut().unwrap())
            .unwrap()
            .session_seed += 1;
        let second = orders(&state);
        assert_ne!(first, second, "不同局的随机流不能只看组内编号");
        let id = crate::AccountId(10);
        Arc::get_mut(state.root_projection.as_mut().unwrap())
            .unwrap()
            .account_ids[0] = id;
        state.belief_states[0].as_mut().unwrap().belief = personal(id).belief;
        assert_ne!(second, orders(&state), "不同组的同一 local 也不能共用抽样");
    }

    #[test]
    fn intraday_overnight_outlook_defers_discretionary_sales_but_not_urgent_selling() {
        let (mut state, mut snapshot) = intraday_fixture(1050);
        state.plan_book = crate::plans::PlanBook::default();
        let quote = |state: &mut GroupState, snapshot: &Arc<TickSnapshot>| {
            state.snapshot = Some(Arc::clone(snapshot));
            state
                .emit_institution_intraday_t0_ops(0, 12, snapshot, &[])
                .unwrap()
                .iter()
                .any(|op| op.stock == 0 && op.side == Side::Sell)
        };

        // 同价、同一买一量、未涨停。卖方撤走大半后，延续上涨的预期才值得放弃高抛。
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.depth_bids = vec![(1049, 90_000)];
        stock.depth_asks = vec![(1051, 90_000)];
        stock.order_book_imbalance = 0.0;
        assert!(quote(&mut state, &snapshot));
        let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
        stock.depth_asks = vec![(1051, 10_000)];
        stock.order_book_imbalance = 0.8;
        assert!(!quote(&mut state, &snapshot));
        intraday_plan(&mut state, Side::Sell, 3000, crate::plans::Urgency::Urgent);
        assert!(quote(&mut state, &snapshot));
    }

    #[test]
    fn intraday_rebound_only_reprices_an_available_slice_at_a_nearby_bid() {
        let active = |bid: i64, depth: u64, frozen: u64, bought: i64| {
            let (mut state, mut snapshot) = intraday_fixture(1008);
            state.plan_book = crate::plans::PlanBook::default();
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.best_bid = Some(bid);
            stock.depth_bids = vec![(bid, depth)];
            state.snapshot = Some(Arc::clone(&snapshot));
            Arc::make_mut(&mut state.accounts[0]).frozen_today[0] = frozen;
            state.belief_states[0]
                .as_mut()
                .unwrap()
                .belief
                .experience_mut()
                .stocks
                .insert(
                    crate::StockId(0),
                    crate::experience::RetailStockExperience {
                        entry_reference_price: Some(Money::from_cents(1000)),
                        last_buy_price: Some(Money::from_cents(bought)),
                        last_buy_order_id: Some(42),
                        ..Default::default()
                    },
                );
            (12..76)
                .filter(|&tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                        .iter()
                        .any(|op| {
                            op.stock == 0
                                && op.side == Side::Sell
                                && matches!(op.routed, RoutedPrice::Fixed(p) if p == bid)
                                && op.qty < 100_000
                        })
                })
                .count()
        };
        assert!((1..64).contains(&active(1007, 100_000, 5_000, 950)));
        assert_eq!(active(1007, 100_000, 100_000, 950), 0);
        assert_eq!(active(1007, 100_000, 5_000, 1000), 0);
        assert_eq!(active(1007, 100, 5_000, 950), 0);
        assert_eq!(active(990, 100_000, 5_000, 950), 0);
    }

    #[test]
    fn intraday_sale_waits_more_often_when_visible_best_bid_is_thin() {
        let (mut state, snapshot) = intraday_fixture(1020);
        state.plan_book = crate::plans::PlanBook::default();
        let mut sales = |bids: Vec<(i64, u64)>| {
            let mut input = (*snapshot).clone();
            Arc::make_mut(&mut input.stocks)[0].depth_bids = bids;
            state.snapshot = Some(Arc::new(input.clone()));
            (12..140)
                .map(|tick| {
                    let ops = state
                        .emit_institution_intraday_t0_ops(0, tick, &input, &[])
                        .unwrap();
                    let [sale] = ops.as_slice() else {
                        panic!("高抛底仓时应产生一笔卖单");
                    };
                    assert_eq!((sale.stock, sale.side), (0, Side::Sell));
                    let RoutedPrice::Fixed(price) = sale.routed else {
                        panic!("底仓卖单须有固定限价");
                    };
                    assert!(price == 1019 || price >= 1021);
                    (sale.qty, price == 1019)
                })
                .collect::<Vec<_>>()
        };
        // 同一账户、同一拍、同样的拟卖量，只改变买一承接量。深档不能替代买一。
        let thin = sales(vec![(1019, 100), (1018, 100_000)]);
        let thick = sales(vec![(1019, 100_000), (1018, 100_000)]);
        assert!(thin
            .iter()
            .zip(&thick)
            .all(|(&(q, a), &(r, b))| q == r && (!a || b)));
        assert!(thin.iter().zip(&thick).any(|(&(_, a), &(_, b))| !a && b));
        assert_eq!(sales(vec![(1018, 100)]), sales(Vec::new()));
    }

    #[test]
    fn intraday_plan_confidence_reduces_opposite_aggression_without_banning_sales() {
        let (mut state, snapshot) = intraday_fixture(1020);
        let orders = |state: &GroupState| {
            (12..140)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let planned = orders(&state);
        state.plan_book = crate::plans::PlanBook::default();
        let free = orders(&state);
        let crosses = |ops: &[PendingOp]| {
            ops.iter()
                .filter(|op| op.routed == RoutedPrice::Fixed(1019))
                .count()
        };
        assert!(crosses(&planned) > 0);
        assert!(crosses(&planned) < crosses(&free));
        assert_eq!(planned.len(), free.len());
        assert!(planned.iter().all(|op| op.side == Side::Sell));
    }

    fn intraday_plan(
        state: &mut GroupState,
        direction: Side,
        confidence_bp: u32,
        urgency: crate::plans::Urgency,
    ) {
        state.plan_book = crate::plans::PlanBook::default();
        state
            .plan_book
            .create(crate::plans::PlanOpen {
                account: crate::AccountId(9),
                code: crate::StockId(0),
                direction,
                target: crate::plans::PlanTarget::ShareCount(100),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: if direction == Side::Buy { 5000 } else { -5000 },
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp,
                urgency,
                horizon_trading_days: if urgency == crate::plans::Urgency::Urgent {
                    1
                } else {
                    5
                },
                created_trading_day: 0,
            })
            .unwrap();
    }

    #[test]
    fn intraday_urgent_plan_does_not_place_counter_orders() {
        for direction in [Side::Buy, Side::Sell] {
            for last in [980, 1000, 1020] {
                let (mut state, snapshot) = intraday_fixture(last);
                intraday_plan(&mut state, direction, 3000, crate::plans::Urgency::Urgent);
                let orders: Vec<_> = (12..44)
                    .flat_map(|tick| {
                        state
                            .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                            .unwrap()
                    })
                    .collect();
                assert!(
                    orders.iter().all(|op| op.side == direction),
                    "紧迫计划不能被反向底仓单抵消"
                );
                if last == 1000 {
                    assert!(!orders.is_empty(), "同向挂单仍可申报");
                }
            }
        }
    }

    #[test]
    fn intraday_personal_pause_survives_until_review_and_real_buy_blocks_reentry() {
        let (mut state, snapshot) = intraday_fixture(930);
        state.plan_book = crate::plans::PlanBook::default();
        let buys = |state: &GroupState| {
            state
                .emit_institution_intraday_t0_ops(0, 12, &snapshot, &[])
                .unwrap()
                .iter()
                .any(|op| op.side == Side::Buy)
        };
        let belief = &mut state.belief_states[0].as_mut().unwrap().belief;
        belief.experience_mut().peak_equity = Some(Money::from_cents(100_000_000));
        // Balanced 默认暂停门槛 2400bp，恢复门槛 1200bp。
        for (equity, resumed) in [(75_000_000, false), (85_000_000, false), (89_000_000, true)] {
            state.belief_states[0]
                .as_mut()
                .unwrap()
                .belief
                .observe_institution_account_risk(
                    Money::from_cents(equity),
                    crate::experience::ExperienceMoment {
                        civil_date: snapshot.civil_date,
                        trading_day: 0,
                        market_minute: 0,
                    },
                )
                .unwrap();
            assert_eq!(buys(&state), resumed);
            assert_eq!(buys(&state), resumed, "底仓报价本身不能重置暂停记忆");
        }
        state.belief_states[0]
            .as_mut()
            .unwrap()
            .belief
            .experience_mut()
            .stocks
            .insert(
                crate::StockId(0),
                crate::experience::RetailStockExperience {
                    last_buy_price: Some(Money::from_cents(1000)),
                    last_buy_order_id: Some(42),
                    ..Default::default()
                },
            );
        assert!(
            !buys(&state),
            "真实买入后超过个人不利选择门槛，不能继续回补"
        );
    }

    #[test]
    fn intraday_passive_quotes_never_cross_one_sided_books() {
        for (last, direction) in [
            (1020, Side::Buy),
            (980, Side::Sell),
            (1000, Side::Buy),
            (1000, Side::Sell),
        ] {
            let (mut state, snapshot) = intraday_fixture(last);
            intraday_plan(&mut state, direction, 10_000, crate::plans::Urgency::Normal);
            let mut snapshot = (*snapshot).clone();
            let view = &mut Arc::make_mut(&mut snapshot.stocks)[0];
            view.best_bid = (direction == Side::Buy).then_some(last);
            view.best_ask = (direction == Side::Sell).then_some(last);
            state.snapshot = Some(Arc::new(snapshot.clone()));
            let orders: Vec<_> = (12..140)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .filter(|op| op.side != direction)
                .collect();
            assert!(!orders.is_empty(), "存在合法等待空间");
            assert!(
                orders.iter().all(|op| match (op.side, op.routed) {
                    (Side::Sell, RoutedPrice::Fixed(price)) => price > last,
                    (Side::Buy, RoutedPrice::Fixed(price)) => price < last,
                    _ => false,
                }),
                "被动报价不能吃掉对手挂单"
            );
        }
    }

    #[test]
    fn intraday_first_trade_opportunity_does_not_replace_personal_risk_or_working_orders() {
        for (bid, ask, side, price) in [(1006, 1008, Side::Sell, 1006), (992, 994, Side::Buy, 994)] {
            let (mut state, mut snapshot) = intraday_fixture(1000);
            state.plan_book = crate::plans::PlanBook::default();
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.daily_active_trade_count = 0;
            stock.best_bid = Some(bid);
            stock.best_ask = Some(ask);
            stock.recent_prices.clear();
            state.snapshot = Some(Arc::clone(&snapshot));
            let count = |state: &GroupState| {
                (12..140)
                    .flat_map(|tick| {
                        state
                            .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                            .unwrap()
                    })
                    .filter(|op| {
                        op.stock == 0 && op.side == side && op.routed == RoutedPrice::Fixed(price)
                    })
                    .count()
            };
            let active = count(&state);
            assert!((1..128).contains(&active), "主动意愿仍由个人抽样决定");
            Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 1;
            assert_eq!(count(&state), 0, "无法排除本人挂单时不据此主动成交");
            Arc::make_mut(&mut state.accounts[0]).foreign_active[0] = 0;
            let opposite = if side == Side::Buy { Side::Sell } else { Side::Buy };
            intraday_plan(&mut state, opposite, 3000, crate::plans::Urgency::Urgent);
            assert_eq!(count(&state), 0, "不能冲抵紧迫母单");
            assert_eq!(snapshot.stocks[0].observation_price(), 1000);
        }
    }

    #[test]
    fn intraday_one_sided_waiting_price_respects_the_opposite_quote_and_own_limit() {
        for (side, opposite, range) in [
            (Side::Buy, 984, 980..=983),
            (Side::Sell, 1016, 1017..=1020),
            (Side::Buy, 1020, 997..=1000),
            (Side::Sell, 980, 1000..=1003),
        ] {
            let (mut state, mut snapshot) = intraday_fixture(1000);
            state.plan_book = crate::plans::PlanBook::default();
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.daily_active_trade_count = 0;
            stock.best_bid = (side == Side::Sell).then_some(opposite);
            stock.best_ask = (side == Side::Buy).then_some(opposite);
            state.snapshot = Some(Arc::clone(&snapshot));
            let orders: Vec<_> = (12..140)
                .flat_map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, &snapshot, &[])
                        .unwrap()
                })
                .filter(|op| op.side == side && op.stock == 0)
                .collect();
            assert!(
                !orders.is_empty(),
                "{side:?} 对手价 {opposite} 存在等待空间"
            );
            assert!(orders.iter().all(|op| {
                matches!(op.routed, RoutedPrice::Fixed(price) if range.contains(&price))
            }));
        }
    }

    #[test]
    fn intraday_no_trade_uses_adjusted_reference_and_avoids_self_cross() {
        let (mut state, snapshot) = intraday_fixture(1000);
        let mut input = (*snapshot).clone();
        let stock = &mut Arc::make_mut(&mut input.stocks)[0];
        stock.daily_active_trade_count = 0;
        stock.best_bid = None;
        stock.best_ask = None;
        let quotes = |state: &GroupState, snap: &TickSnapshot| {
            (12..140)
                .map(|tick| {
                    state
                        .emit_institution_intraday_t0_ops(0, tick, snap, &[])
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        state.snapshot = Some(Arc::new(input.clone()));
        let reference = quotes(&state, &input);
        Arc::make_mut(&mut input.stocks)[0].last_price = 930;
        state.snapshot = Some(Arc::new(input.clone()));
        assert!(
            reference == quotes(&state, &input),
            "未成交时，原始成交价变化不得影响底仓报价"
        );
        assert!(reference.iter().any(|row| row.len() == 2));
        for row in reference {
            if let [ask, bid] = row.as_slice() {
                assert_eq!((ask.side, bid.side), (Side::Sell, Side::Buy));
                assert!(
                    matches!((ask.routed, bid.routed), (RoutedPrice::Fixed(a), RoutedPrice::Fixed(b)) if a > b)
                );
            }
        }
    }

    #[test]
    fn personal_attention_keeps_pending_sales_and_rng_cadence() {
        let mut market = super::super::decision::build_market_view(&snapshot_arc());
        market.stocks.get_mut(&crate::StockId(1)).unwrap().relative_volume = 3.0;
        let signals = crate::session::AttentionSignals::new(&market);
        let mut account = GroupAccount::new(10_000, 2);
        let public = account.attention_signal(&signals, None);
        account.shares[1] = 200;
        let held = account.attention_signal(&signals, None);
        assert!(held > public);
        account.shares[1] = 0;
        account.pending_sell_qty[1] = 200;
        assert_eq!(account.attention_signal(&signals, None), held);
        let mut changed = false;
        for seed in 0..64 {
            let mut a = NpcProfile {
                strategy: crate::strategy::StrategyData::retail(1.0, 100, 0.5),
                seed,
                next_due: 1,
                attention_base: 0.1,
                retail_style: None,
            };
            let mut b = a.clone();
            let sees_public = super::super::decision::evaluate_attention(&mut a, public, 1).0;
            let sees_held = super::super::decision::evaluate_attention(&mut b, held, 1).0;
            assert_eq!((a.seed, a.next_due), (b.seed, b.next_due));
            assert!(!sees_public || sees_held);
            changed |= sees_public != sees_held;
        }
        assert!(changed, "同一候选抽样下，持仓异动应能提高本人接受概率");
    }

    #[test]
    fn external_pending_sell_reaches_root_personal_observation() {
        let id = crate::AccountId(9);
        for (shares, pending, expected_equity, expected_cost) in [
            (60, 140, 210_000, 1_500),
            (0, 200, 210_000, 1_500),
            (0, 60, 70_000, 5_000),
        ] {
            let mut account = GroupAccount::new(10_000, 2);
            account.shares[0] = shares;
            account.pending_sell_qty[0] = pending;
            account.invested_cents[0] = 300_000;
            account.ever_held[0] = true;
            let snapshot = snapshot_arc();
            let projection = crate::runtime::information_fixture::projection(vec![id]);
            let library = Arc::new(crate::information::PublicLibrary::default());
            let context = build_root_read_context(
                &[Arc::new(account)],
                0,
                id,
                &projection.initial_company_facts,
                &library,
                &crate::plans::PlanBook::default(),
                snapshot.tick,
                240,
                &snapshot,
                Arc::new(
                    (0..2)
                        .map(|stock| {
                            (crate::StockId(stock),
                    crate::observation::information_clock::InformationTradingAnchor::TradingDay { ordinal: 0 })
                        })
                        .collect(),
                ),
            );
            let observation = crate::session::DecisionChainObservation {
                market: super::super::decision::build_market_view(&snapshot),
                paths: Default::default(),
                technical: Default::default(),
                now: snapshot.calendar.observation_instant_after(),
                exposed: Default::default(),
            };
            let (_, result, _, _) = crate::session::InstitutionDecisionRoot::new(id, personal(id))
                .observe(&context, &observation);
            let experience = result.belief.experience();
            assert_eq!(
                experience.peak_equity,
                Some(crate::Money::from_cents(expected_equity))
            );
            assert_eq!(
                experience.stocks[&crate::StockId(0)].entry_reference_price,
                Some(crate::Money::from_cents(expected_cost))
            );
            assert!(experience.feedback.stocks.contains_key(&crate::StockId(0)));
        }
    }

    #[test]
    fn normal_sale_weighs_the_cost_of_crossing_a_distant_bid() {
        use crate::plans::Urgency::{Normal, Patient, Urgent};
        let account = crate::AccountId(9);
        // 观察价 1000，普通计划只愿将复核幅度中与本人减仓信心对应的部分让给对手。
        for (urgency, confidence, bid, ask, floor, expected) in [
            (Normal, 8000, 930, 1001, 900, 984),
            (Normal, 5000, 930, 1001, 900, 990),
            (Normal, 8000, 930, 1001, 995, 995),
            (Normal, 8000, 930, 931, 900, 930),
            (Normal, 8000, 990, 1001, 900, 990),
            (Patient, 8000, 930, 1001, 900, 1001),
            (Urgent, 8000, 930, 1001, 900, 900),
        ] {
            let (mut state, mut snapshot) = intraday_fixture(1000);
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.best_bid = Some(bid);
            stock.best_ask = Some(ask);
            stock.min_sell_price = floor;
            stock.depth_bids = vec![(bid, 400)];
            intraday_plan(&mut state, Side::Sell, confidence, urgency);
            let projection = state.root_projection.clone().unwrap();
            let (ops, _) = state
                .chain_quote_children(
                    0,
                    account,
                    &projection,
                    &personal(account),
                    &snapshot,
                    &super::super::decision::build_market_view(&snapshot),
                    &[],
                )
                .unwrap();
            assert_eq!(ops.len(), 1);
            assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(expected));
        }
    }

    #[test]
    fn normal_sale_sizes_against_executable_bid_not_deeper_levels() {
        use crate::plans::Urgency::{Normal, Patient, Urgent};
        let account = crate::AccountId(9);
        for (urgency, first, best, floor, quote, expected) in [
            (Normal, 999, 400, 900, 999, 200),
            (Normal, 999, 50, 900, 999, 100),
            (Normal, 999, 8_000, 900, 999, 2_000),
            (Urgent, 999, 400, 900, 900, 4_000),
            (Patient, 999, 400, 900, 1001, 1_000),
            // 保护价高于买一时是被动卖单，买一以下的深度也不能冒充买一。
            (Normal, 999, 400, 1000, 1000, 2_000),
            (Normal, 998, 400, 900, 999, 2_000),
        ] {
            let (mut state, mut snapshot) = intraday_fixture(1000);
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.min_sell_price = floor;
            stock.depth_bids = vec![(first, best), (first - 1, 20_000)];
            let projection = state.root_projection.as_mut().unwrap();
            Arc::get_mut(projection).unwrap().chain_params[0]
                .as_mut()
                .unwrap()
                .0
                .order_size = 4_000;
            let projection = Arc::clone(projection);
            state.plan_book = crate::plans::PlanBook::default();
            let id = state
                .plan_book
                .create(crate::plans::PlanOpen {
                    account,
                    code: crate::StockId(0),
                    direction: Side::Sell,
                    target: crate::plans::PlanTarget::ShareCount(10_000),
                    opinion: crate::plans::PlanOpinion {
                        signal_score_bp: -5_000,
                        source: crate::plans::OpinionSource::Blended,
                    },
                    confidence_bp: 8_000,
                    urgency,
                    horizon_trading_days: 1,
                    created_trading_day: 0,
                })
                .unwrap();
            let (ops, _) = state
                .chain_quote_children(
                    0,
                    account,
                    &projection,
                    &personal(account),
                    &snapshot,
                    &super::super::decision::build_market_view(&snapshot),
                    &[id],
                )
                .unwrap();
            assert_eq!(ops.len(), 1);
            assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(quote));
            assert_eq!(ops[0].1.qty, expected, "{urgency:?} 首档 {first} 保护价 {floor}");
        }
    }

    #[test]
    fn deadline_slice_group_only_restricts_due_multiday_children() {
        let account = crate::AccountId(9);
        for (side, horizon, peak, expected) in [
            (Side::Buy, 1, None, 1100),
            (Side::Buy, 2, None, 1002),
            (Side::Buy, 5, None, 1100),
            // 现金 120000 分，100 股市值 100000 分。回撤恰达 20% 后优先执行风险减仓。
            (Side::Sell, 2, Some(220_000), 998),
            (Side::Sell, 2, Some(275_000), 900),
        ] {
            let mut state = competing_plans_state();
            state.plan_book = crate::plans::PlanBook::default();
            let mut owner = personal(account);
            if let Some(peak) = peak {
                let holdings = Arc::make_mut(&mut state.accounts[0]);
                holdings.shares[0] = 100;
                holdings.invested_cents[0] = 100_000;
                owner.belief.experience_mut().observe_equity(crate::Money::from_cents(peak)).unwrap();
            }
            let id = state.plan_book.create(crate::plans::PlanOpen {
                account,
                code: crate::StockId(0),
                direction: side,
                target: crate::plans::PlanTarget::ShareCount(100),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: if side == Side::Buy { 5_000 } else { -5_000 },
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: 8_000,
                urgency: crate::plans::Urgency::Urgent,
                horizon_trading_days: horizon,
                created_trading_day: 0,
            }).unwrap();
            let mut snapshot = snapshot_arc();
            let stock = &mut Arc::make_mut(&mut Arc::make_mut(&mut snapshot).stocks)[0];
            stock.best_ask = Some(1002);
            stock.best_bid = Some(998);
            let projection = state.root_projection.clone().unwrap();
            let (ops, _) = state.chain_quote_children(
                0, account, &projection, &owner, &snapshot,
                &super::super::decision::build_market_view(&snapshot), &[id],
            ).unwrap();
            assert_eq!(ops.len(), 1);
            assert_eq!(ops[0].1.routed, RoutedPrice::Fixed(expected), "期限 {horizon}");
        }
    }

    // Sol 二审修复集 1：existing_before 成员在现金受限时优先获预算——
    // 同轮新开（不在集合内）=NewOpportunity 让位；若同轮新开被错误归入
    // existing（修复前调用点的实际行为——采集点在开仓循环之后），平手
    // 按信心倒序，高信心新计划抢走既有计划的预算。固化"分类→优先级→
    // 资金→挂出股"的可观察链（调用点采集时点见 run_chain_decision 注记）。
    #[test]
    fn sol1_quote_classification_prefers_pre_existing_under_budget_constraint() {
        let account = crate::AccountId(9);
        let snapshot = snapshot_arc();
        // 正确输入：existing=[A]（B=同轮新开不在集合内）。
        let mut correct = competing_plans_state();
        let projection = correct.root_projection.clone().expect("投影在");
        let a = correct
            .plan_book
            .active_investor_plan(account, &crate::StockId(0))
            .expect("计划 A")
            .plan_id();
        let (ops, _) = correct
            .chain_quote_children(
                0, account, &projection, &personal(account), &snapshot,
                &super::super::decision::build_market_view(&snapshot), &[a],
            )
            .expect("报价");
        assert!(
            !ops.is_empty() && ops.iter().all(|(_, op)| op.stock == 0),
            "现金受限时既有计划（ExistingPlan 优先级 1）获预算挂出；NewOpportunity 让位（实际挂出 {:?}）",
            ops.iter().map(|(_, op)| op.stock).collect::<Vec<_>>()
        );
        // 错误输入（修复前行为）：existing=[A,B]——同轮新开 B 同类平手，
        // 信心 9000>3000 抢先获预算 → 股 1 挂出、股 0 无子单。
        let mut buggy = competing_plans_state();
        let b = buggy
            .plan_book
            .active_investor_plan(account, &crate::StockId(1))
            .expect("计划 B")
            .plan_id();
        let (ops, _) = buggy
            .chain_quote_children(
                0,
                account,
                &projection,
                &personal(account),
                &snapshot,
                &super::super::decision::build_market_view(&snapshot),
                &[a, b],
            )
            .expect("报价");
        assert!(
            !ops.is_empty() && ops.iter().all(|(_, op)| op.stock == 1),
            "同轮新开被归入 existing 时信心序抢占预算（NewOpportunity 不可达的旧形态——股 1 挂出 {:?}）",
            ops.iter().map(|(_, op)| op.stock).collect::<Vec<_>>()
        );
    }
}

// ═══ eager-apply undo 分域合同（第 20 任批 1——红先行）═══
//
// 设计稿：agents/view-campaign/plans/eager-undo-domains-design.md §3。
// 分域：F1（Cash/Shares/Frozen）/F2（CostBasis/PendingSell/BuyPurseHeld）/
// F3（ForeignActive）delta 逆减族=可交换——Batch 到达（等待窗）即应用；
// F4（EverHeld）/F5（Personal/PlanBook）/F6（ChildInFlight）序敏感族
// 延迟到 Continue/Seal 消息点重放（首版 eager 撤回的交错教训根因）。
// 红证形态：批 1 提交含现状语义桩（apply_batch_immediate=staging.push）
// ——合同 2 以"应用后状态必须变化"红；合同 3 是数学性质守卫（现状即绿，
// 防未来把序敏感族混进即时域时数学基础被无声破坏）。批 2 实现后合同 2
// 转绿；突变旋钮红证（延迟项即时化→sol4 红/即时相漏 undo push→合同 2
// 红）随批 2 实证归档 evidence。
#[cfg(all(test, libos_native))]
mod eager_domain_tests {
    use super::*;

    /// 分域合同标准夹具：2 账户 × 3 股、空决策脚本；预置在途/成本基/
    /// 曾持有素材（即时域各族的合法应用前提——如 foreign_active>0 才有
    /// Closed 的 F3 减、pending_sell>0 才有卖腿 fill 的 F2 减）。
    fn domain_harness() -> GroupState {
        let mut a0 = GroupAccount::new(10_000_000, 3);
        a0.shares[0] = 500;
        a0.pending_sell_qty[0] = 200;
        a0.foreign_active[0] = 1;
        let mut a1 = GroupAccount::new(5_000_000, 3);
        a1.shares[2] = 80;
        a1.buy_purse_held_cents = 60_000;
        a1.ever_held[0] = true;
        GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![a0, a1],
            chunk: 8,
            lot: 100,
            config: Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        })
    }

    /// 卖腿成交事实（owner=组 0 位 0；经历转移/成本基的 Sell 路径素材）。
    fn sell_fill(qty: u64) -> FillFact {
        FillFact {
            order: (0, 7),
            owner: (0, 0),
            side: Side::Sell,
            price: 1000,
            qty,
            commission: 5,
            stamp_tax: 1,
            transfer_fee: 1,
        }
    }

    fn test_moment() -> crate::experience::ExperienceMoment {
        crate::experience::ExperienceMoment {
            civil_date: crate::CivilDate::from_iso("2026-01-05").unwrap(),
            market_minute: 0,
            trading_day: 0,
        }
    }

    #[test]
    fn exit_basis_tracks_each_preceding_fill() {
        let mut state = domain_harness();
        Arc::make_mut(&mut state.accounts[0]).invested_cents[0] = 700_000;
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        personal.retail_experience = Some(crate::RetailExperienceState::without_equity_reference());
        state.belief_states = vec![Some(personal), None];
        state.belief_dirty = vec![false; 2];
        let before = state.state_hash();
        let batch = DeskBatch {
            repurchase: Vec::new(),
            stock: 0,
            tick: 1,
            round: 0,
            entities: Vec::new(),
            fills: vec![sell_fill(100), sell_fill(100)],
            receipts: Vec::new(),
        };
        state.apply_batch_immediate(batch, 1, 0).expect("成交落账");
        assert_eq!(
            state.retail_before[&(0, 0)],
            (700, Some(Money::from_cents(1000)))
        );
        assert_eq!(state.retail_orders[&(0, 0, 1, (0, 7))], (200, 200_000));
        state.rollback();
        assert_eq!(state.state_hash(), before, "Abort 恢复成本基和持仓");
    }

    #[test]
    fn retail_fills_update_experience_and_abort_restores_it() {
        let mut state = domain_harness();
        Arc::make_mut(&mut state.accounts[0]).invested_cents[0] = 700_000;
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        let mut experience = crate::RetailExperienceState::without_equity_reference();
        experience
            .initialize_holding_dated(
                &crate::StockId(0),
                Some(Money::from_cents(1000)),
                Money::from_cents(1000),
                test_moment(),
            )
            .unwrap();
        personal.retail_experience = Some(experience);
        state.belief_states = vec![Some(personal.clone()), None];
        state.belief_dirty = vec![false; 2];
        let before = state.state_hash();
        let mut buy = sell_fill(100);
        buy.side = Side::Buy;
        buy.order = (0, 8);
        buy.price = 2000;
        let mut sell = sell_fill(100);
        sell.price = 900;
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: vec![Entity::BoughtShares { local: 0, qty: 100 }],
                    fills: vec![buy, sell],
                    receipts: Vec::new(),
                },
                1,
                0,
            )
            .unwrap();
        state.apply_deferred().unwrap();
        state.flush_retail_fills(test_moment()).unwrap();
        let experience = state.belief_states[0]
            .as_ref()
            .unwrap()
            .retail_experience
            .as_ref()
            .unwrap();
        assert_eq!(
            experience.stocks[&crate::StockId(0)].last_buy_price,
            Some(Money::from_cents(2000))
        );
        assert_eq!(
            experience.consecutive_failed_buys, 1,
            "部分卖出价格低于批前成本"
        );
        assert_eq!(experience.feedback.failure_events.len(), 1);
        state.rollback();
        assert_eq!(state.belief_states[0], Some(personal));
        assert_eq!(state.accounts[0].invested_cents[0], 700_000);
        assert_eq!(state.accounts[0].recovered_cents[0], 0);
        assert_eq!(state.accounts[0].pending_sell_qty[0], 200);
        assert_eq!(state.state_hash(), before);
    }

    #[test]
    fn retail_partial_fills_and_exit_count_one_sell_order() {
        let mut state = domain_harness();
        let account = Arc::make_mut(&mut state.accounts[0]);
        account.shares[0] = 0;
        account.pending_sell_qty[0] = 200;
        account.invested_cents[0] = 200_000;
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        let mut experience = crate::RetailExperienceState::without_equity_reference();
        experience
            .record_fill_dated(
                &crate::StockId(0),
                Side::Buy,
                Money::from_cents(1000),
                0,
                200,
                None,
                Some(3),
                test_moment(),
            )
            .unwrap();
        experience.consecutive_failed_buys = 2;
        personal.retail_experience = Some(experience);
        state.belief_states = vec![Some(personal.clone()), None];
        state.belief_dirty = vec![false; 2];
        let mut fill = sell_fill(100);
        fill.price = 1200;
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: Vec::new(),
                    fills: vec![fill, fill],
                    receipts: Vec::new(),
                },
                1,
                0,
            )
            .unwrap();
        state.apply_deferred().unwrap();
        state.flush_retail_fills(test_moment()).unwrap();
        let experience = state.belief_states[0]
            .as_ref()
            .unwrap()
            .retail_experience
            .as_ref()
            .unwrap();
        assert_eq!(experience.consecutive_failed_buys, 1);
        assert!(experience.stocks[&crate::StockId(0)]
            .cooldown_until_market_minute
            .is_some());
        state.rollback();
        assert_eq!(state.belief_states[0], Some(personal));
    }

    #[test]
    fn retail_same_order_multiround_uses_average_and_dated_feedback() {
        let mut state = domain_harness();
        let account = Arc::make_mut(&mut state.accounts[0]);
        account.shares[0] = 0;
        account.pending_sell_qty[0] = 200;
        account.invested_cents[0] = 200_000;
        let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        state.cur_tick = 1;
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            calendar: crate::runtime::calendar_test_support::open_tick(1, 240, 0, 0, 3, date),
            tick: 1,
            market_minute: 0,
            civil_date: date,
            stocks: Arc::new(Vec::new()),
        }));
        let moment = crate::experience::ExperienceMoment {
            civil_date: date,
            market_minute: 0,
            trading_day: 0,
        };
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        let mut experience = crate::RetailExperienceState::without_equity_reference();
        experience
            .record_fill_dated(
                &crate::StockId(0),
                Side::Buy,
                Money::from_cents(1000),
                0,
                200,
                None,
                Some(3),
                moment,
            )
            .unwrap();
        experience.consecutive_failed_buys = 1;
        personal.retail_experience = Some(experience);
        state.belief_states = vec![Some(personal.clone()), None];
        state.belief_dirty = vec![false; 2];
        for (round, price) in [(0, 1100), (1, 900)] {
            let mut fill = sell_fill(100);
            fill.price = price;
            state
                .apply_batch_immediate(
                    DeskBatch {
                        repurchase: Vec::new(),
                        stock: 0,
                        tick: 1,
                        round,
                        entities: Vec::new(),
                        fills: vec![fill],
                        receipts: Vec::new(),
                    },
                    1,
                    round,
                )
                .unwrap();
            state.apply_deferred().unwrap();
        }
        let moment = state.retail_tick_moment().unwrap();
        assert_eq!(
            moment.market_minute, 0,
            "连续竞价成交使用本拍开始时的市场分钟"
        );
        let mut expected = personal.retail_experience.clone().unwrap();
        expected
            .record_fill_dated(
                &crate::StockId(0),
                Side::Sell,
                Money::from_cents(1000),
                200,
                0,
                Some(Money::from_cents(1000)),
                Some(order_id_of(&(0, 7)).0),
                moment,
            )
            .unwrap();
        state.flush_retail_fills(moment).unwrap();
        let experience = state.belief_states[0]
            .as_ref()
            .unwrap()
            .retail_experience
            .as_ref()
            .unwrap();
        assert_eq!(experience.consecutive_failed_buys, 1);
        assert_eq!(experience, &expected);
        assert!(!experience.feedback.stocks.contains_key(&crate::StockId(0)));
        assert_eq!(experience.feedback.exit_records.len(), 1);
        state.rollback();
        assert_eq!(state.belief_states[0], Some(personal));
    }

    #[test]
    fn retail_first_buy_creates_dated_epoch_and_abort_removes_it() {
        let mut state = domain_harness();
        let account = Arc::make_mut(&mut state.accounts[0]);
        account.shares[0] = 0;
        account.pending_sell_qty[0] = 0;
        let mut personal = crate::runtime::information_fixture::personal(crate::AccountId(1));
        personal.retail_experience = Some(crate::RetailExperienceState::without_equity_reference());
        state.belief_states = vec![Some(personal.clone()), None];
        state.belief_dirty = vec![false; 2];
        let mut fill = sell_fill(100);
        fill.side = Side::Buy;
        state
            .apply_batch_immediate(
                DeskBatch {
                    repurchase: Vec::new(),
                    stock: 0,
                    tick: 1,
                    round: 0,
                    entities: vec![Entity::BoughtShares { local: 0, qty: 100 }],
                    fills: vec![fill],
                    receipts: Vec::new(),
                },
                1,
                0,
            )
            .unwrap();
        state.apply_deferred().unwrap();
        state.flush_retail_fills(test_moment()).unwrap();
        let experience = state.belief_states[0]
            .as_ref()
            .unwrap()
            .retail_experience
            .as_ref()
            .unwrap();
        assert!(experience.feedback.stocks.contains_key(&crate::StockId(0)));
        assert_eq!(
            experience.stocks[&crate::StockId(0)].last_buy_order_id,
            Some(order_id_of(&fill.order).0)
        );
        state.rollback();
        assert_eq!(state.belief_states[0], Some(personal));
    }

    /// 合同 2：等待窗即时相部分应用后 Abort——delta 可交换性保证全冲回
    /// 恒等拍前态（端到端验证分域数学基础；批 1 桩形态=红：等待窗不应用
    /// ⇒ 状态无变化 ⇒ 第一断言红）。两个到达序（b1→b2 与 b2→b1）都必须
    /// 精确恢复——任意批到达序与决策段记录交错无害的判别面。
    #[test]
    fn eager_partial_apply_abort_rolls_back() {
        // 批 1：F1（CashRefund 现金+占用/BoughtShares 持仓+冻结）+
        // F2（RefundedShares 卖余量+持仓、sell fill 成本基/卖余量）+
        // F3（Closed 在途减）+F4/F5/F6 延迟载荷（RefundedShares 曾持有
        // 复位/拒收释放——延迟相重放，Abort 不得触碰）。
        let b1 = DeskBatch {
            repurchase: Vec::new(),
            stock: 0,
            tick: 1,
            round: 0,
            entities: vec![
                Entity::CashRefund {
                    local: 1,
                    amount: 7_000,
                },
                Entity::BoughtShares { local: 0, qty: 100 },
                Entity::RefundedShares { local: 1, qty: 30 },
                Entity::Closed {
                    local: 0,
                    order_serial: 1,
                },
            ],
            fills: vec![sell_fill(50)],
            receipts: vec![super::super::DeskReceipt {
                order: (0, 9),
                owner: (0, 0),
                kind: super::super::ReceiptKind::PriceOutOfBand,
            }],
        };
        // 批 2：买腿 fill（owner=组 0 位 1——BuyPurseHeld F2 减实付）+
        // CashProceeds（F1 加）。
        let b2 = DeskBatch {
            repurchase: Vec::new(),
            stock: 1,
            tick: 1,
            round: 0,
            entities: vec![Entity::CashProceeds {
                local: 0,
                amount: 99_400,
            }],
            fills: vec![FillFact {
                order: (1, 3),
                owner: (0, 1),
                side: Side::Buy,
                price: 1000,
                qty: 30,
                commission: 0,
                stamp_tax: 0,
                transfer_fee: 0,
            }],
            receipts: Vec::new(),
        };
        for order in [0u8, 1] {
            let mut state = domain_harness();
            state.cur_tick = 1;
            state.cur_round = 0;
            let hash_before = state.state_hash();
            let (first, second) = if order == 0 {
                (b1.clone(), b2.clone())
            } else {
                (b2.clone(), b1.clone())
            };
            state
                .apply_batch_immediate(first, 1, 0)
                .expect("即时相批 1 防御通过");
            state
                .apply_batch_immediate(second, 1, 0)
                .expect("即时相批 2 防御通过");
            assert_ne!(
                state.state_hash(),
                hash_before,
                "等待窗即时相必须已落账（到达序 {order}）——分域批 1 红证锚"
            );
            assert!(
                !state.staging_deferred.is_empty(),
                "延迟载荷（F4/F5/F6）须暂存 staging_deferred（到达序 {order}）"
            );
            // Abort：逆序全回放——部分应用的即时域精确冲回拍前态。
            state.rollback();
            assert_eq!(
                state.state_hash(),
                hash_before,
                "Abort 全冲回=拍前态（delta 可交换性，到达序 {order}）"
            );
            assert!(
                state.staging_deferred.is_empty(),
                "Abort 清空延迟载荷（到达序 {order}）"
            );
            // state_hash 不覆盖的成本基/曾持有位：字段级补充断言。
            assert_eq!(state.accounts[0].invested_cents.as_slice(), &[0, 0, 0]);
            assert_eq!(state.accounts[0].recovered_cents.as_slice(), &[0, 0, 0]);
            assert!(
                state.accounts[1].ever_held[0],
                "RefundedShares 的曾持有复位属延迟域——即时相/Abort 均不得触碰"
            );
        }
    }

    /// 合同 3（数学性质守卫）：F1/F2/F3 记录集按两个不同交错序"应用+记录"，
    /// rollback（逆序回放）都必须恢复初始态——delta 逆减族对全应用封闭，
    /// 日志序任意交错无害。这是"批次 delta 与决策段 delta 交错"的分域
    /// 基础（设计稿 §1）；未来若把序敏感族混进即时域，此守卫先红。
    #[test]
    fn delta_undo_shuffled_replay_equivalence() {
        /// 与 rollback 逆算子对称的正向应用（测试专用——只覆盖即时域三族）。
        fn apply_forward(state: &mut GroupState, entry: &GroupUndo) {
            match entry {
                GroupUndo::Cash { local, delta } => {
                    std::sync::Arc::make_mut(&mut state.accounts[*local as usize]).cash += delta;
                }
                GroupUndo::Shares {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                        .shares[*stock as usize];
                    *slot = (i128::from(*slot) + *delta) as u64;
                }
                GroupUndo::ForeignActive {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                        .foreign_active[*stock as usize];
                    *slot = (i64::from(*slot) + i64::from(*delta)) as u32;
                }
                GroupUndo::Frozen {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                        .frozen_today[*stock as usize];
                    *slot = (i128::from(*slot) + *delta) as u64;
                }
                GroupUndo::CostBasis {
                    local,
                    stock,
                    d_invested,
                    d_recovered,
                } => {
                    let acct = std::sync::Arc::make_mut(&mut state.accounts[*local as usize]);
                    acct.invested_cents[*stock as usize] += d_invested;
                    acct.recovered_cents[*stock as usize] += d_recovered;
                }
                GroupUndo::PendingSell {
                    local,
                    stock,
                    delta,
                } => {
                    let slot = &mut std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                        .pending_sell_qty[*stock as usize];
                    *slot = (i128::from(*slot) + *delta) as u64;
                }
                GroupUndo::BuyPurseHeld { local, delta } => {
                    std::sync::Arc::make_mut(&mut state.accounts[*local as usize])
                        .buy_purse_held_cents += delta;
                }
                other => panic!("合同 3 只覆盖即时域三族（F1/F2/F3），收到 {other:?}"),
            }
        }
        // 记录集：全族覆盖+同键多条（同账户同股的重复 delta 是交错判别面）。
        // 取值保证任意应用前缀不触底（pending/占用初始垫高）。
        let entries: Vec<GroupUndo> = vec![
            GroupUndo::Cash {
                local: 0,
                delta: -50_000,
            },
            GroupUndo::Cash {
                local: 1,
                delta: 7_000,
            },
            GroupUndo::Shares {
                local: 0,
                stock: 0,
                delta: 100,
            },
            GroupUndo::Shares {
                local: 0,
                stock: 0,
                delta: -40,
            },
            GroupUndo::Shares {
                local: 1,
                stock: 2,
                delta: 30,
            },
            GroupUndo::ForeignActive {
                local: 0,
                stock: 0,
                delta: 1,
            },
            GroupUndo::ForeignActive {
                local: 0,
                stock: 0,
                delta: -1,
            },
            GroupUndo::Frozen {
                local: 1,
                stock: 1,
                delta: 55,
            },
            GroupUndo::CostBasis {
                local: 0,
                stock: 0,
                d_invested: 100_000,
                d_recovered: 0,
            },
            GroupUndo::CostBasis {
                local: 0,
                stock: 0,
                d_invested: 0,
                d_recovered: 60_000,
            },
            GroupUndo::PendingSell {
                local: 0,
                stock: 0,
                delta: 100,
            },
            GroupUndo::PendingSell {
                local: 0,
                stock: 0,
                delta: -40,
            },
            GroupUndo::BuyPurseHeld {
                local: 1,
                delta: -7_000,
            },
            GroupUndo::BuyPurseHeld {
                local: 0,
                delta: 50_000,
            },
        ];
        // 固定交错置换（决策段/批次记录交错的形态模拟——非逆序非原序）。
        let interleave: [usize; 14] = [7, 0, 13, 3, 8, 1, 9, 4, 10, 2, 11, 5, 12, 6];
        for (label, permutation) in [("原序", None), ("交错序", Some(&interleave[..]))] {
            let mut state = domain_harness();
            state.cur_tick = 1;
            let hash_before = state.state_hash();
            let sequence: Vec<usize> = match permutation {
                None => (0..entries.len()).collect(),
                Some(perm) => perm.to_vec(),
            };
            for i in sequence {
                let entry = entries[i].clone();
                apply_forward(&mut state, &entry);
                state.undo.push(entry);
            }
            assert_ne!(
                state.state_hash(),
                hash_before,
                "夹具须产生状态变更（{label}）"
            );
            state.rollback();
            assert_eq!(
                state.state_hash(),
                hash_before,
                "{label}日志逆序回放=初始态（delta 族可交换性守卫）"
            );
            // 成本基（state_hash 不覆盖域）字段级补充。
            assert_eq!(
                state.accounts[0].invested_cents.as_slice(),
                &[0, 0, 0],
                "{label} invested 冲回"
            );
            assert_eq!(
                state.accounts[0].recovered_cents.as_slice(),
                &[0, 0, 0],
                "{label} recovered 冲回"
            );
        }
    }
}

// ═══ 组端 Seal Failed 路径注入（登记项收口——seal_tests 承载的组内
// 直连形态，私有字段可见性归本模块）═══
#[cfg(all(test, libos_native))]
mod seal_failed_injection_tests {
    use super::*;
    // ═══ 组端 Seal Failed 路径注入（第 20 任登记项收口）═══
    //
    // 协调者侧 SealAck 收集失败已有合同（seal_ack_failure_aborts_then_
    // retry_survives）；组端 Seal 相位自身的两条显式失败防御此前无注入
    // 测试：①Seal tick/round 错位（5183 形态防御）；②Seal drain 期收到
    // 非数据面消息（协议错位——Batch/AcceptedBatch 之外的消息属 Seal
    // 相位不可达形态，显式失败不静默）。组线程直连形态（v5 同款真实
    // 通道）承载。

    /// 防御 ①：Seal tick 错位——组在（tick=1, round=0）收到 Seal{tick=2}。
    #[test]
    fn seal_mismatched_tick_fails_explicitly() {
        use super::GroupIn;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
        let (_desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
        let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
        let abort = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let capture = Arc::new(Mutex::new(
            crate::verification_evidence::current_phase_timing_binding(),
        ));
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(1_000_000, 1)],
            chunk: 8,
            lot: 100,
            config: Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        state.cur_tick = 1;
        state.cur_round = 0;
        let handle = {
            let (abort, shutdown_flag, capture) = (
                Arc::clone(&abort),
                Arc::clone(&shutdown_flag),
                Arc::clone(&capture),
            );
            std::thread::spawn(move || {
                group_main(
                    state,
                    vec![_desk_tx],
                    group_rx,
                    crate::runtime::worker_context::WorkerContext {
                        up_tx,
                        abort,
                        shutdown: shutdown_flag,
                        watchdog: crate::runtime::watchdog::WatchdogConfig {
                            normal: std::time::Duration::from_secs(30),
                            long: std::time::Duration::from_secs(120),
                        },
                        capture,
                    },
                )
            })
        };
        // 错位 Seal（期望 (1,0)，发 (2,0)）——显式失败（ProtocolInvariant）。
        group_tx
            .send(GroupIn::Seal {
                tick: 2,
                round_final: 0,
            })
            .expect("错位 Seal 发送");
        let outcome = handle.join().expect("组线程退出");
        let err = outcome.expect_err("Seal 错位必须显式失败");
        assert!(
            matches!(err, RuntimeError::ProtocolInvariant { .. }),
            "错误面可辨识（ProtocolInvariant）：{err:?}"
        );
        // 线程退出后 Failed 上行到达（break 前已发送；单消费者按序收）。
        let mut saw_failed = false;
        while let Ok(msg) = up_rx.try_recv() {
            if matches!(msg, UpMsg::Failed { .. }) {
                saw_failed = true;
            }
        }
        assert!(saw_failed, "组端退出前 Failed 上行（不静默）");
        assert!(abort.load(Ordering::SeqCst), "abort 标记置位（通知对端）");
    }

    /// 防御 ②：Seal drain 期非数据面消息显式失败不静默吞。Sol 复核 P1-3
    /// 起 Abort 是合法竞态例外（收集超时后 [Seal, Abort] 同队列——存活
    /// 合同由 seal_tests 的真实路径测试承载）；本测试用真外来消息
    ///（EchoAttention 回声请求）锚定 drain 的协议错位面。两条消息在组
    /// 线程启动**前**入队（FIFO——Seal 先处理、drain 确定性消费到回声
    /// 请求，无调度竞态）。
    #[test]
    fn seal_drain_foreign_message_fails_explicitly() {
        use super::GroupIn;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let (group_tx, group_rx) = std::sync::mpsc::channel::<GroupIn>();
        let (_desk_tx, _desk_rx) = std::sync::mpsc::channel::<crate::runtime::protocol::DeskMsg>();
        let (up_tx, up_rx) = libos::wait::coordinator::coordinator_channel::<UpMsg>();
        let abort = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let capture = Arc::new(Mutex::new(
            crate::verification_evidence::current_phase_timing_binding(),
        ));
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(1_000_000, 1)],
            chunk: 8,
            lot: 100,
            config: Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        state.cur_tick = 1;
        state.cur_round = 0;
        // 先入队 Seal（匹配 cur_tick/cur_round——进入 drain），紧随真外来
        // 消息（EchoAttention——Seal 相位不可达的协议错位形态）。
        group_tx
            .send(GroupIn::Seal {
                tick: 1,
                round_final: 0,
            })
            .expect("Seal 入队");
        group_tx
            .send(GroupIn::EchoAttention)
            .expect("协议错位消息入队");
        let handle = {
            let (abort, shutdown_flag, capture) = (
                Arc::clone(&abort),
                Arc::clone(&shutdown_flag),
                Arc::clone(&capture),
            );
            std::thread::spawn(move || {
                group_main(
                    state,
                    vec![_desk_tx],
                    group_rx,
                    crate::runtime::worker_context::WorkerContext {
                        up_tx,
                        abort,
                        shutdown: shutdown_flag,
                        watchdog: crate::runtime::watchdog::WatchdogConfig {
                            normal: std::time::Duration::from_secs(30),
                            long: std::time::Duration::from_secs(120),
                        },
                        capture,
                    },
                )
            })
        };
        let outcome = handle.join().expect("组线程退出");
        let err = outcome.expect_err("Seal drain 期非数据面消息必须显式失败");
        assert!(
            matches!(err, RuntimeError::ProtocolInvariant { .. }),
            "错误面可辨识（协议错位）：{err:?}"
        );
        assert!(
            err.to_string().contains("非数据面消息"),
            "失败须来自 drain 协议错位面（非 Seal 错位）：{err}"
        );
        let mut saw_failed = false;
        while let Ok(msg) = up_rx.try_recv() {
            if matches!(msg, UpMsg::Failed { .. }) {
                saw_failed = true;
            }
        }
        assert!(saw_failed, "组端退出前 Failed 上行（不静默）");
        assert!(abort.load(Ordering::SeqCst), "abort 标记置位");
    }
}

/// P0 缺陷红证：`roster_slice` 名册段切片（B 类静默缺陷的**唯一收口点**
/// ——六个 `cash/held/equity_with_pending` 调用方全部经此取本组段）。
///
/// B 类失效不 panic（组 g≥1 静默读到组 0 的现金/持仓/在途），World 级红证
/// 无法断言到（数值差不足以翻转决策断言——已由 mutation 实测确认：单独
/// 回退 B 类三处，World 级红证仍全绿）。故在此直接钉住切片本身。
#[cfg(test)]
mod roster_offset_tests {
    use super::*;

    #[test]
    fn roster_slice_yields_this_groups_segment() {
        let ids = vec![
            crate::AccountId(7),
            crate::AccountId(8),
            crate::AccountId(9),
        ];
        // 组 0（偏移 0）：本组段=前 1 位。
        assert_eq!(
            roster_slice(&ids, 0, 1),
            &[crate::AccountId(7)],
            "组 0 名册段=全局第 0 位"
        );
        // 组 1（偏移 1，组宽 2）：本组段=8/9——裸 local 会取到 7/8。
        assert_eq!(
            roster_slice(&ids, 1, 2),
            &[crate::AccountId(8), crate::AccountId(9)],
            "组 1 名册段须从 offset=1 起（漏偏移即从组 0 起）"
        );
    }

    /// 尾组补齐空槽：偏移+组宽可超出名册长（per_group=npcs.div_ceil），
    /// 须**截断**而非 panic（与修复前 `.get()`→None 的空槽语义一致）。
    #[test]
    fn roster_slice_truncates_tail_padding_instead_of_panicking() {
        let ids = vec![
            crate::AccountId(7),
            crate::AccountId(8),
            crate::AccountId(9),
        ];
        // 组 1 声明宽 2，但只剩 2 位 ⇒ 恰好；再模拟超出。
        assert_eq!(roster_slice(&ids, 2, 2), &[crate::AccountId(9)]);
        // 偏移等于名册长（全空槽组）：空切片，不 panic。
        assert!(roster_slice(&ids, 3, 2).is_empty());
    }

    /// 1565 红证：`apply_fill_plan_progress` 用 `fill.owner.1`（**组内**
    /// LocalIdx）查全局 `account_ids`，须加 `roster_offset`。
    ///
    /// 漏偏移是**静默**的：尾组 local0 解析成组 0 的账户 ⇒ 该账户无在途票
    /// ⇒ `return Ok(())` ⇒ 计划成交推进整段跳过（不 panic、不报错）。
    /// 故直接断言**本组计划的 filled_qty 被推进**。
    #[test]
    fn fill_plan_progress_resolves_owner_within_group_roster() {
        // 全局名册：[0]=组 0 的账户、[1]=本组（组 1）的账户。
        let mine = crate::AccountId(9);
        let other = crate::AccountId(7);
        let code = crate::StockId(0);
        let mut state = GroupState::new(GroupSetup {
            group: 1,
            accounts: vec![GroupAccount::new(10_000_000, 1)],
            chunk: 8,
            lot: 100,
            config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        // 本组在全局名册的偏移=1（组 1）。
        state.roster_offset = 1;
        state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
            catalog: crate::stock::StockCatalog::from_metas(vec![crate::stock::StockMeta::new(
                "600000",
            )])
            .expect("目录构造"),
            initial_company_facts: Arc::new(
                crate::company::CompanyReadFacts::new(
                    (0..1)
                        .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                        .collect(),
                    (0..1)
                        .map(|id| {
                            (
                                crate::company::CompanyId(id),
                                (crate::company::CompanyKind::Industrial, 1_000_000),
                            )
                        })
                        .collect(),
                )
                .expect("fixture 发行人事实合法"),
            ),
            account_ids: vec![other, mine],
            auction_ticks: 0,
            closing_auction_ticks: 3,
            chain_params: vec![None, None],
            session_seed: 1,
            urgency_policy: crate::plans::UrgencyPolicy::default(),
            max_order_qty_limit: Default::default(),
            tick_size_cents: Default::default(),
        }));
        state
            .install_initial_company_facts(Arc::clone(
                &state
                    .root_projection
                    .as_ref()
                    .expect("fixture root 在位")
                    .initial_company_facts,
            ))
            .expect("fixture 构造静点安装公司事实");
        state.cur_tick = 1;
        state.cur_round = 0;
        // 本组账户的计划 + 执行腿 + 已受理在途票（身份=serial 5）。
        let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            tick: 1,
            market_minute: 0,
            civil_date: date,
            stocks: Arc::new(Vec::new()),
            calendar: crate::runtime::calendar_test_support::open_tick(
                1,
                state.ticks_per_day,
                state.auction_ticks,
                state.closing_auction_ticks,
                1,
                date,
            ),
        }));
        let order_id = order_id_of(&(0, 5));
        let pid = state
            .plan_book
            .create(crate::plans::PlanOpen {
                account: mine,
                code,
                direction: Side::Buy,
                target: crate::plans::PlanTarget::ShareCount(200),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: 3_000,
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: 8_000,
                urgency: crate::plans::Urgency::Normal,
                horizon_trading_days: 5,
                created_trading_day: 0,
            })
            .expect("计划创建");
        state
            .plan_book
            .install_execution(pid, 200, crate::money::Money::from_cents(1_000), 240)
            .expect("执行腿登记");
        state
            .plan_book
            .record_child_submitted(mine, &code, Side::Buy, order_id, 200, 0)
            .expect("子单身份登记");
        state.child_in_flight.insert(
            (mine, code),
            ChildTicket {
                qty: 200,
                side: Side::Buy,
                price: 1_000,
                order_id: Some(order_id),
                remaining: 200,
                charged_cents: 0,
                repurchase: None,
            },
        );
        // 成交事实：owner=(组 1, local 0) ⇒ 应解析到全局第 1 位=mine。
        let fill = FillFact {
            order: (0, 5),
            owner: (1, 0),
            side: Side::Buy,
            price: 1_000,
            qty: 100,
            commission: 0,
            stamp_tax: 0,
            transfer_fee: 0,
        };
        state
            .apply_fill_plan_progress(0, &fill)
            .expect("本组成交推进正常");
        let filled = state
            .plan_book
            .active_investor_plan(mine, &code)
            .expect("本组计划仍在")
            .filled_qty();
        assert_eq!(
            filled, 100,
            "本组（roster_offset=1）local0 的成交须推进**本组账户 9** 的计划：\
             漏 roster_offset 会解析成组 0 的账户 7（无在途票 ⇒ 静默跳过，filled=0）"
        );
    }

    /// 回归测试：计划已无执行腿（`execution == None`）时，残留的未登记在途票
    /// 收到成交或受理回报不得忽略 `record_child_submitted` 返回的 `Ok(false)` 并 panic（`在途腿存在`）。
    #[test]
    fn detached_child_fill_and_accept_without_execution_leg_do_not_panic() {
        let mine = crate::AccountId(7);
        let code = crate::StockId(0);
        let mut state = GroupState::new(GroupSetup {
            group: 0,
            accounts: vec![GroupAccount::new(10_000_000, 1)],
            chunk: 8,
            lot: 100,
            config: std::sync::Arc::new(crate::config::GameConfig::proposed_defaults()),
            ticks_per_day: 240,
            decision: None,
            plans: Vec::new(),
            script: Box::new(|_t, _r| TickPlan::default()),
        });
        state.roster_offset = 0;
        state.root_projection = Some(std::sync::Arc::new(crate::runtime::world::RootProjection {
            catalog: crate::stock::StockCatalog::from_metas(vec![crate::stock::StockMeta::new(
                "600000",
            )])
            .expect("目录构造"),
            initial_company_facts: Arc::new(
                crate::company::CompanyReadFacts::new(
                    (0..1)
                        .map(|id| (crate::StockId(id), crate::company::CompanyId(id)))
                        .collect(),
                    (0..1)
                        .map(|id| {
                            (
                                crate::company::CompanyId(id),
                                (crate::company::CompanyKind::Industrial, 1_000_000),
                            )
                        })
                        .collect(),
                )
                .expect("fixture 发行人事实合法"),
            ),
            account_ids: vec![mine],
            auction_ticks: 0,
            closing_auction_ticks: 3,
            chain_params: vec![None],
            session_seed: 1,
            urgency_policy: crate::plans::UrgencyPolicy::default(),
            max_order_qty_limit: Default::default(),
            tick_size_cents: Default::default(),
        }));
        state
            .install_initial_company_facts(Arc::clone(
                &state
                    .root_projection
                    .as_ref()
                    .expect("fixture root 在位")
                    .initial_company_facts,
            ))
            .expect("fixture 构造静点安装公司事实");
        state.cur_tick = 1;
        state.cur_round = 0;
        let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        state.snapshot = Some(Arc::new(TickSnapshot {
            repurchase_eligibility: Default::default(),
            tick: 1,
            market_minute: 0,
            civil_date: date,
            stocks: Arc::new(Vec::new()),
            calendar: crate::runtime::calendar_test_support::open_tick(
                1,
                state.ticks_per_day,
                state.auction_ticks,
                state.closing_auction_ticks,
                1,
                date,
            ),
        }));
        let order_id = order_id_of(&(0, 9));

        state
            .plan_book
            .create(crate::plans::PlanOpen {
                account: mine,
                code,
                direction: Side::Buy,
                target: crate::plans::PlanTarget::ShareCount(200),
                opinion: crate::plans::PlanOpinion {
                    signal_score_bp: 3_000,
                    source: crate::plans::OpinionSource::Blended,
                },
                confidence_bp: 8_000,
                urgency: crate::plans::Urgency::Normal,
                horizon_trading_days: 5,
                created_trading_day: 0,
            })
            .expect("计划创建");
        // 刻意不安装 execution leg（模拟修订/暂停清空了执行腿，但票仍在途）
        state.child_in_flight.insert(
            (mine, code),
            ChildTicket {
                qty: 200,
                side: Side::Buy,
                price: 1_000,
                order_id: None,
                remaining: 200,
                charged_cents: 0,
                repurchase: None,
            },
        );
        let fill = FillFact {
            order: (0, 9),
            owner: (0, 0),
            side: Side::Buy,
            price: 1_000,
            qty: 100,
            commission: 0,
            stamp_tax: 0,
            transfer_fee: 0,
        };
        state
            .apply_fill_plan_progress(0, &fill)
            .expect("无执行腿时的脱钩成交不应 panic");
        assert!(
            state.non_plan_orders.contains(&order_id.0),
            "被拒绝收养的脱钩单应记入 non_plan_orders"
        );
        assert_eq!(
            state.child_in_flight.get(&(mine, code)).unwrap().order_id,
            None,
            "未成功登记至计划的票不得强行写入 order_id"
        );

        let serial_2 = order_id_of(&(0, 10)).0;
        state
            .adopt_child_on_accepted(0, 0, serial_2)
            .expect("无执行腿时的脱钩受理不应 panic");
        assert!(state.non_plan_orders.contains(&serial_2));
    }

    /// 组 g≥1 的链参数须取**本组**投影值，不得与组 0 相同（钉住
    /// 2798/3323：裸 local 会静默取到组 0 的链参数——不 panic）。
    /// 用**互异的 order_size** 构造，使"取错组"必然显红。
    #[test]
    fn roster_chain_params_yields_this_groups_params() {
        fn params(order_size: u32) -> crate::strategy::BeliefChainParams {
            crate::strategy::BeliefChainParams {
                position_step_bp: 1_000,
                margin: 0.05,
                order_size,
                daily_plan_review: false,
            }
        }
        // 全局名册三位：组 0 一位（order_size=100）、组 1 两位（200/300）。
        let chain_params = vec![
            Some((params(100), None)),
            Some((params(200), None)),
            Some((params(300), None)),
        ];
        // 组 0：local 0 → 全局 0（order_size=100）。
        let (p0, _) = roster_chain_params(&chain_params, 0, 0).expect("组 0 local0 有链参数");
        assert_eq!(p0.order_size, 100, "组 0 取本组参数");
        // 组 1（偏移 1）：local 0/1 → 全局 1/2（200/300）——裸 local 会取 100/200。
        let (p1a, _) = roster_chain_params(&chain_params, 1, 0).expect("组 1 local0 有链参数");
        let (p1b, _) = roster_chain_params(&chain_params, 1, 1).expect("组 1 local1 有链参数");
        assert_eq!(
            p1a.order_size, 200,
            "组 1 local0 取本组参数（非组 0 的 100）"
        );
        assert_eq!(
            p1b.order_size, 300,
            "组 1 local1 取本组参数（非全局 1 的 200）"
        );
        assert_ne!(
            p1a.order_size, p0.order_size,
            "组 1 链参数不得与组 0 相同（漏 roster_offset 即相等）"
        );
        // 越界位=None（不 panic）。
        assert!(roster_chain_params(&chain_params, 1, 9).is_none());
    }

    /// 组数多于名册数（npcs=5 / n_groups=4 ⇒ per_group=2 ⇒ 尾组 offset=6
    /// > 5）：该组全是补齐空槽，须得**空段**——不得 panic（合法配置，
    /// > world.rs 明确以 None 补齐支持）。独立复核发现此前 `assert!` 会
    /// > 把该配置打成组线程崩溃。
    #[test]
    fn roster_slice_empty_for_group_beyond_roster() {
        let ids = vec![
            crate::AccountId(7),
            crate::AccountId(8),
            crate::AccountId(9),
        ];
        assert!(
            roster_slice(&ids, 4, 2).is_empty(),
            "offset>名册长 ⇒ 空段（非 panic）"
        );
        assert!(
            roster_slice(&ids, 3, 2).is_empty(),
            "offset==名册长 ⇒ 空段（尾组全空槽）"
        );
        assert!(
            roster_slice(&ids, 99, 2).is_empty(),
            "远超名册长的偏移同样为空段"
        );
    }

    /// 切片**起点**必须是本组偏移（不得从 0 起）——漏 roster_offset 的
    /// 失效形态正是起点退化为 0（组 g≥1 读到组 0 的账户）。
    #[test]
    fn roster_slice_starts_at_group_offset_not_zero() {
        let ids = vec![
            crate::AccountId(7),
            crate::AccountId(8),
            crate::AccountId(9),
            crate::AccountId(10),
        ];
        assert_eq!(
            roster_slice(&ids, 2, 2),
            &[crate::AccountId(9), crate::AccountId(10)],
            "组 2 段须从 offset=2 起（起点退化为 0 即漏偏移）"
        );
        assert_ne!(
            roster_slice(&ids, 2, 2),
            &ids[0..2],
            "组 2 段不得与组 0 段相同"
        );
    }

    #[test]
    fn root_read_context_projects_only_selected_local_account() {
        let ids = vec![
            crate::AccountId(200),
            crate::AccountId(201),
            crate::AccountId(202),
            crate::AccountId(203),
        ];
        let roster_offset = 1;
        let selected_local = 1;
        let selected_id = ids[roster_offset + selected_local];
        let projection = crate::runtime::information_fixture::projection(ids.clone());
        let company_facts = Arc::clone(&projection.initial_company_facts);
        let accounts = [
            GroupAccount::new(10_000, 2),
            GroupAccount::new(20_000, 2),
            GroupAccount::new(30_000, 2),
            GroupAccount::new(40_000, 2),
        ];
        let mut selected = accounts[1].clone();
        selected.cash = 20_000;
        selected.buy_purse_held_cents = 1_250;
        selected.shares[0] = 140;
        selected.pending_sell_qty[0] = 25;
        selected.frozen_today[0] = 40;
        selected.invested_cents[0] = 98_000;
        selected.recovered_cents[0] = 21_000;
        selected.ever_held[1] = true;
        let accounts = vec![
            Arc::new(accounts[0].clone()),
            Arc::new(selected),
            Arc::new(accounts[2].clone()),
            Arc::new(accounts[3].clone()),
        ];
        let mut child_in_flight = std::collections::BTreeMap::new();
        child_in_flight.insert(
            (selected_id, crate::StockId(0)),
            ChildTicket {
                qty: 90,
                side: Side::Sell,
                price: 1_000,
                order_id: Some(order_id_of(&(0, 5))),
                remaining: 25,
                charged_cents: 0,
                repurchase: None,
            },
        );
        let date = crate::CivilDate::from_iso("2026-01-05").unwrap();
        let snapshot = TickSnapshot {
            repurchase_eligibility: Default::default(),
            calendar: crate::runtime::calendar_test_support::open_tick(1, 240, 0, 3, 1, date),
            tick: 1,
            market_minute: 0,
            civil_date: date,
            stocks: Arc::new(Vec::new()),
        };

        let context = build_root_read_context(
            &accounts,
            selected_local,
            selected_id,
            &company_facts,
            &Arc::new(crate::information::PublicLibrary::default()),
            &crate::plans::PlanBook::default(),
            snapshot.tick,
            240,
            &snapshot,
            Arc::new(std::collections::BTreeMap::new()),
        );

        let account = &context.accounts[&selected_id];
        assert_eq!(account.cash().cents(), 21_250, "现金含在途买入 purse");
        let held = account.position(&crate::StockId(0)).expect("本人持仓投影");
        assert_eq!(held.qty(), 165, "持仓只加回卖票实时 remaining");
        assert_eq!(held.t1_locked(), 40, "保留 T+1 冻结股数");
        assert_eq!(held.invested_cents(), 98_000, "保留累计买入成交额");
        assert_eq!(held.recovered_cents(), 21_000, "保留累计卖出成交额");
        let ever_held = account
            .position(&crate::StockId(1))
            .expect("曾持有零仓仍保留");
        assert_eq!(ever_held.qty(), 0, "曾持有的零仓条目仍存在");
        assert_eq!(
            context.day,
            u32::try_from(
                snapshot
                    .calendar
                    .before_projection()
                    .completed_shared_session_count()
            )
            .expect("会话数在范围内")
        );
        assert_eq!(
            context.market_minute,
            snapshot
                .calendar
                .before_projection()
                .completed_shared_minute_count()
        );
        let projected_ids: Vec<_> = (&context.accounts).into_iter().map(|(id, _)| *id).collect();
        assert_eq!(
            projected_ids,
            vec![selected_id],
            "root observe 只需要并应只投影本次 local 对应账户"
        );
        assert!(
            !projected_ids.contains(&ids[1]) && !projected_ids.contains(&ids[3]),
            "同组其他账户不进入本次 root observe 读面"
        );
        assert!(
            !projected_ids.contains(&crate::AccountId(205)),
            "尾部无全局名册槽位时不构造账户"
        );
    }
}

pub(crate) mod admin_transaction;

mod admin_funds_cost;

#[cfg(test)]
mod origin_consumer_tests;

pub(crate) mod repurchase_funds_candidate;

mod admin_repurchase_funds;

mod repurchase_consumer;

mod repurchase_sender;

/// 在途卖单/买单的风险观察口径红证。
///
/// 组所有权模型（ADR-0043）下卖单挂出时就把 qty 股从组账户实际扣出，权益
/// 读面 `equity_cents_with_pending` 与持仓读面 `held_qty_with_pending_at`
/// 都按“在手 + 在途卖单实时余量”加回；但 `group_urgency_at_view` 传给
/// `build_account_risk_observation` 的 `RiskPositionInput::qty` 曾直接取
/// `acct.shares`（已扣值），且 `shares == 0` 的纯在途股整条被跳过。后果是
/// 同一份观察权益含在途、持仓不含在途：回撤被放大、仓位权重被压小、
/// `reducing` 被误判为无可减仓位。
///
/// 判据=口径等价：组内风险观察的持仓面必须等于“在手 + 在途卖单实时余量”。
/// 未启用 runtime 的串行兼容管线（WASM 宿主；Web 原生默认走
/// World/RuntimeDriver 多线程）在 `plan_execution_urgency_at_view` 直接读
/// `Account::positions()`，下单尚未实扣，天然含在途卖单——同一语义的 oracle。
#[cfg(test)]
mod pending_sell_risk_tests {
    use super::sol_recheck3_tests::{chain_harness, chain_harness_roster, chain_harness_stocks};
    use super::*;

    const ACCOUNT: crate::AccountId = crate::AccountId(9);
    const PRICE: i64 = 1_000;

    fn belief_with_peak(peak_cents: Option<i64>) -> crate::strategy::BeliefBook {
        let profile = crate::strategy::StrategyProfile::Institution(
            crate::strategy::InstitutionStyle::DeepValue,
        );
        let mut rng = crate::session::SplitMix64::new(42);
        let analysis = crate::strategy::derive_analysis_profile(&profile, ACCOUNT, &mut rng)
            .expect("分析档案");
        let mut book = crate::strategy::BeliefBook::new(ACCOUNT, profile, analysis, &mut rng);
        book.experience_mut().peak_equity = peak_cents.map(crate::money::Money::from_cents);
        book
    }

    fn market_at(prices: &[(u32, i64)]) -> crate::strategy::MarketView {
        let stocks = prices
            .iter()
            .map(|&(stock, cents)| {
                let last_price = crate::money::Money::from_cents(cents);
                (
                    crate::StockId(stock),
                    crate::strategy::StockView {
                        best_bid: None,
                        best_ask: None,
                        last_price,
                        max_buy_price: last_price,
                        daily_upper_limit: last_price,
                        daily_lower_limit: crate::money::Money::ZERO,
                        min_sell_price: last_price,
                        recent_prices: Vec::new(),
                        recent_market_minute_prices: Vec::new(),
                        relative_volume: 1.0,
                        order_book_imbalance: 0.0,
                        limit_seal_ratio: 0.0,
                    },
                )
            })
            .collect();
        crate::strategy::MarketView {
            stocks,
            tick: 1,
            market_minute: 0,
        }
    }

    /// `group_urgency_at_view` 内部的生产风险观察组装（同一函数、同组权威
    /// 账户与在途票）。
    fn observe(
        state: &GroupState,
        belief: &crate::strategy::BeliefBook,
        market: &crate::strategy::MarketView,
    ) -> crate::observation::AccountRiskObservation {
        account_risk_observation_at_view(
            state.accounts[0].as_ref(),
            market,
            belief.experience(),
            belief
                .experience()
                .peak_equity
                .expect("口径测试需要个人峰值"),
        )
    }

    /// 生产调用点级复评（`run_chain_decision` / 宿主复审的同一函数）。
    fn risk_at_view(
        state: &GroupState,
        belief: &crate::strategy::BeliefBook,
        market: &crate::strategy::MarketView,
    ) -> crate::plans::urgency::risk::RiskUrgencyAssessment {
        let accounts: Vec<&GroupAccount> =
            state.accounts.iter().map(std::sync::Arc::as_ref).collect();
        let plan_id = state
            .plan_book
            .active_plan_ids_for_account(ACCOUNT)
            .into_iter()
            .next()
            .expect("红证前置：计划在簿");
        let plan = state.plan_book.plan(plan_id).expect("计划可读").clone();
        let moment = crate::experience::ExperienceMoment {
            civil_date: crate::CivilDate::from_iso("2026-01-05").expect("日期合法"),
            market_minute: 0,
            trading_day: 0,
        };
        let (_, risk) = group_urgency_at_view(
            &accounts,
            belief,
            state.root_projection.as_ref().expect("根部投影在"),
            0,
            market,
            &moment,
            0,
            &plan,
            None,
            None,
        );
        risk
    }

    fn assessed(
        risk: &crate::plans::urgency::risk::RiskUrgencyAssessment,
    ) -> (bool, Option<u32>, crate::plans::Urgency) {
        match risk {
            crate::plans::urgency::risk::RiskUrgencyAssessment::Assessed {
                risk_reduction_active,
                account_drawdown_bp,
                urgency,
                ..
            } => (*risk_reduction_active, *account_drawdown_bp, *urgency),
            crate::plans::urgency::risk::RiskUrgencyAssessment::Unavailable { reason } => {
                panic!("风险观察须可评估：{reason}")
            }
        }
    }

    /// 观察值不含 qty 字段：由市值 / 最新价反推。
    fn qty(
        observed: &crate::observation::AccountRiskObservation,
        stock: u32,
        price_cents: i64,
    ) -> u64 {
        let value = observed
            .positions
            .get(&crate::StockId(stock))
            .unwrap_or_else(|| panic!("风险观察缺股 {stock}"));
        u64::try_from(value.market_value.cents() / price_cents).expect("qty 必为正")
    }

    /// 生产状态同时维护在途票余量与账户级 `pending_sell_qty` 镜像。
    fn set_sell_remaining(state: &mut GroupState, remaining: u64) {
        state
            .child_in_flight
            .get_mut(&(ACCOUNT, crate::StockId(0)))
            .expect("在途票在")
            .remaining = remaining;
        std::sync::Arc::make_mut(&mut state.accounts[0]).pending_sell_qty[0] = remaining;
    }

    fn drawdown_close(value: Option<f64>, expected: f64) {
        let value = value.expect("回撤须可计算");
        assert!(
            (value - expected).abs() < 1e-12,
            "回撤应为 {expected}，实际 {value}"
        );
    }

    /// 卖单三态（全未成交、部分成交、在手+在途并存）共用同一权益/权重/
    /// drawdown/urgency 口径：
    /// - 全未成交：现金 100_000 + 200×1000 = 300_000 = 峰值 ⇒ 0bp/Normal；
    ///   旧口径只算现金 ⇒ 6667bp/Urgent，`reducing` 也因 shares==0 归零。
    /// - 部分成交（挂 200 成 140）：现金 140_000 + 60×1000 = 200_000，
    ///   峰值 400_000 ⇒ 5000bp；旧口径 6500bp，按原挂出量重算则 1500bp。
    /// - 并存：在手 60 + 在途 140 = 200 股、现金 0 ⇒ 同一权益/回撤。
    fn assert_sell_case(
        shares: u64,
        remaining: u64,
        cash: i64,
        peak: i64,
        expected: (i64, u64, f64, u32, crate::plans::Urgency),
    ) {
        let (equity, held, dd, bp, urgency) = expected;
        let mut state = chain_harness(Side::Sell);
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.cash = cash;
            acct.shares[0] = shares;
        }
        set_sell_remaining(&mut state, remaining);
        let belief = belief_with_peak(Some(peak));
        let market = market_at(&[(0, PRICE)]);

        let observed = observe(&state, &belief, &market);
        assert_eq!(observed.equity, crate::money::Money::from_cents(equity));
        assert_eq!(qty(&observed, 0, PRICE), held, "在手 + 在途余量");
        let weight = observed.positions[&crate::StockId(0)]
            .equity_weight
            .unwrap();
        let expected_weight = (held as f64 * PRICE as f64) / equity as f64;
        assert!(
            (weight - expected_weight).abs() < 1e-12,
            "仓位权重应为 {expected_weight}，实际 {weight}"
        );
        drawdown_close(observed.drawdown_from_peak, dd);

        let (active, actual_bp, actual_urgency) = assessed(&risk_at_view(&state, &belief, &market));
        assert_eq!(actual_bp, Some(bp));
        assert_eq!(actual_urgency, urgency);
        assert!(active, "在途卖余量仍是可减仓位");
    }

    #[test]
    fn sell_pending_states_share_one_equity_and_drawdown_basis() {
        // 全未成交：现金 100_000 + 200×1000 = 峰值 300_000 ⇒ 0bp/Normal；
        // 旧口径只算现金 ⇒ 6667bp/Urgent 且 reducing 归零。
        assert_sell_case(
            0,
            200,
            100_000,
            300_000,
            (300_000, 200, 0.0, 0, crate::plans::Urgency::Normal),
        );
        // 部分成交（挂 200 成 140）：140_000 + 60×1000 = 200_000，峰值
        // 400_000 ⇒ 5000bp；旧口径 6500bp，按原挂出量重算则 1500bp。
        assert_sell_case(
            0,
            60,
            140_000,
            400_000,
            (200_000, 60, -0.5, 5_000, crate::plans::Urgency::Urgent),
        );
        // 在手 60 + 在途 140 = 200 股、现金 0 ⇒ 同一权益/回撤。
        assert_sell_case(
            60,
            140,
            0,
            400_000,
            (200_000, 200, -0.5, 5_000, crate::plans::Urgency::Urgent),
        );
    }

    /// 复审目标差额与当前权益必须分别证明含在途：本用例若同时漏算
    /// pending（shares=700/权益1_700_000），Buy 差额仍会碰巧得到1_000，
    /// 因而须直接断言当前权益与风险观察持仓各为2_000_000/1_000。
    #[test]
    fn review_equity_and_held_basis_independently_include_pending_sell() {
        let mut state = chain_harness(Side::Sell);
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.cash = 1_000_000;
            acct.shares[0] = 700;
            acct.pending_sell_qty[0] = 300;
        }
        let market = market_at(&[(0, PRICE)]);
        assert_eq!(
            equity_cents_with_pending(&state.accounts[0], &market),
            crate::money::Money::from_cents(2_000_000),
            "当前权益须含在途300股；漏算只剩1_700_000"
        );
        assert_eq!(
            account_held_qty(&state.accounts[0], 0),
            1_000,
            "经济持仓须为在手700+在途300；漏算只剩700"
        );
        let belief = belief_with_peak(Some(2_000_000));
        let observed = observe(&state, &belief, &market);
        assert_eq!(
            observed.equity,
            crate::money::Money::from_cents(2_000_000),
            "当前风险观察权益须含在途300股"
        );
        assert_eq!(qty(&observed, 0, PRICE), 1_000, "风险观察持仓含在途");
    }

    /// 多股：股 0 在途 200×1000、股 1 在手 100×2000、现金 100_000。
    /// 权益=500_000，两股权重各 0.4。旧口径股 0 缺失 ⇒ 权益 300_000、
    /// 股 1 权重 2/3、回撤 4000bp。
    #[test]
    fn multi_stock_weights_include_in_flight_sell_positions() {
        let mut state = chain_harness_stocks(Side::Sell, 200, 2);
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.cash = 100_000;
            acct.shares[1] = 100;
            acct.pending_sell_qty[0] = 200;
        }
        let belief = belief_with_peak(Some(500_000));
        let market = market_at(&[(0, PRICE), (1, 2_000)]);

        let observed = observe(&state, &belief, &market);
        assert_eq!(observed.equity, crate::money::Money::from_cents(500_000));
        assert_eq!(qty(&observed, 0, PRICE), 200);
        assert_eq!(qty(&observed, 1, 2_000), 100);
        for stock in [0u32, 1] {
            let weight = observed.positions[&crate::StockId(stock)]
                .equity_weight
                .unwrap();
            assert!(
                (weight - 0.4).abs() < 1e-12,
                "股 {stock} 权重应为 0.4：{weight}"
            );
        }
        drawdown_close(observed.drawdown_from_peak, 0.0);
        assert_eq!(assessed(&risk_at_view(&state, &belief, &market)).1, Some(0));
    }

    /// 非持仓面边界：买单 purse 是现金占用（权益=现金+占用），全成
    /// （remaining=0）不造零量持仓。
    #[test]
    fn buy_purse_is_cash_and_zero_remaining_is_no_position() {
        let mut buy = chain_harness(Side::Buy);
        {
            let acct = std::sync::Arc::make_mut(&mut buy.accounts[0]);
            acct.cash = 100_000;
            acct.buy_purse_held_cents = 200_000;
        }
        let belief = belief_with_peak(Some(300_000));
        let market = market_at(&[(0, PRICE)]);
        let observed = observe(&buy, &belief, &market);
        assert_eq!(observed.equity, crate::money::Money::from_cents(300_000));
        assert!(observed.positions.is_empty(), "买单 purse 不得变成持仓");

        let mut sold = chain_harness(Side::Sell);
        std::sync::Arc::make_mut(&mut sold.accounts[0]).cash = 100_000;
        set_sell_remaining(&mut sold, 0);
        let belief = belief_with_peak(Some(100_000));
        let observed = observe(&sold, &belief, &market);
        assert_eq!(observed.equity, crate::money::Money::from_cents(100_000));
        assert!(observed.positions.is_empty(), "remaining=0 不得造零量条目");
        let (active, drawdown_bp, _) = assessed(&risk_at_view(&sold, &belief, &market));
        assert_eq!(drawdown_bp, Some(0));
        assert!(!active, "已全成的卖单不再提供可减仓位");
    }

    /// 账户级镜像不受他账户 `ChildTicket` 影响（无票/外票均不漏、不混）。
    #[test]
    fn account_mirror_ignores_foreign_child_tickets() {
        let mut state =
            chain_harness_roster(Side::Sell, 200, 1, vec![crate::AccountId(8), ACCOUNT]);
        std::sync::Arc::make_mut(&mut state.accounts[0]).cash = 100_000;
        state.child_in_flight.insert(
            (crate::AccountId(8), crate::StockId(0)),
            ChildTicket {
                qty: 500,
                side: Side::Sell,
                price: PRICE,
                order_id: Some(order_id_of(&(0, 7))),
                remaining: 500,
                charged_cents: 0,
                repurchase: None,
            },
        );
        let belief = belief_with_peak(Some(300_000));
        let market = market_at(&[(0, PRICE)]);

        set_sell_remaining(&mut state, 200);
        let own = observe(&state, &belief, &market);
        assert_eq!(qty(&own, 0, PRICE), 200);
        assert_eq!(own.equity, crate::money::Money::from_cents(300_000));
        // 持仓 qty 改读账户级 `pending_sell_qty` 后，风险观察不再经过
        // 名册切片；他账户票 500 股不得混入本账户。
        assert_eq!(qty(&own, 0, PRICE), 200, "他账户在途 500 不得混入");
    }

    /// 无 `ChildTicket` 的卖单（外部/注入路径）：账户级
    /// `pending_sell_qty` 仍须计入持仓与权益。全未成交与部分成交都覆盖。
    #[test]
    fn mirror_covers_sells_without_child_ticket() {
        for (pending, cash, equity, held) in
            [(200, 100_000, 300_000, 200), (60, 140_000, 200_000, 60)]
        {
            let mut state = chain_harness(Side::Sell);
            state.child_in_flight.clear();
            {
                let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
                acct.cash = cash;
                acct.shares[0] = 0;
                acct.pending_sell_qty[0] = pending;
            }
            let belief = belief_with_peak(Some(equity));
            let market = market_at(&[(0, PRICE)]);
            let observed = observe(&state, &belief, &market);
            assert_eq!(observed.equity, crate::money::Money::from_cents(equity));
            assert_eq!(qty(&observed, 0, PRICE), held, "无票卖单按镜像计入");
            let (active, _, _) = assessed(&risk_at_view(&state, &belief, &market));
            assert!(active, "无票卖单仍提供减仓紧迫度");
            assert_eq!(
                account_held_qty(&state.accounts[0], 0),
                pending,
                "复审资源 held_qty 同源"
            );
        }
    }

    /// 含在途持仓的成本价与浮动收益：净成本为正时按含在途 qty 摊薄，
    /// 回收超过投入时显式不可用（ADR-0011 非正净成本合法）。
    #[test]
    fn pending_cost_basis_matches_full_position() {
        let mut state = chain_harness(Side::Sell);
        set_sell_remaining(&mut state, 140);
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.cash = 0;
            acct.shares[0] = 60;
            acct.invested_cents[0] = 300_000;
            acct.recovered_cents[0] = 100_000;
        }
        let belief = belief_with_peak(Some(400_000));
        let market = market_at(&[(0, PRICE)]);
        let observed = observe(&state, &belief, &market);
        let position = &observed.positions[&crate::StockId(0)];
        assert_eq!(
            position.unrealized_return,
            Some(0.0),
            "净成本 200_000/200=1000=现价"
        );

        let mut loss = chain_harness(Side::Sell);
        set_sell_remaining(&mut loss, 140);
        {
            let acct = std::sync::Arc::make_mut(&mut loss.accounts[0]);
            acct.cash = 0;
            acct.shares[0] = 60;
            acct.invested_cents[0] = 50_000;
            acct.recovered_cents[0] = 100_000;
        }
        let observed = observe(&loss, &belief, &market);
        assert_eq!(
            observed.positions[&crate::StockId(0)].unrealized_return,
            None,
            "回收超过投入 ⇒ 净成本非正，收益率不可用"
        );
    }

    /// 外部（无 ChildTicket）在途卖单必须进入持仓投影（`build_root_read_context`
    /// 消费的同一函数）。本人观察链另由 external_pending_sell_reaches_root_personal_observation 覆盖。
    #[test]
    fn external_pending_without_ticket_survives_projected_positions() {
        let mut state = chain_harness(Side::Sell);
        state.child_in_flight.clear();
        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.shares[0] = 60;
            acct.pending_sell_qty[0] = 140;
            acct.ever_held[0] = true;
        }
        let positions = projected_positions(&state.accounts[0]);
        assert_eq!(
            positions[&crate::StockId(0)].qty(),
            200,
            "在手 60 + 外部在途 140"
        );
        assert_eq!(positions[&crate::StockId(0)].sellable(), 200);

        {
            let acct = std::sync::Arc::make_mut(&mut state.accounts[0]);
            acct.shares[0] = 0;
            acct.pending_sell_qty[0] = 200;
            acct.invested_cents[0] = 300_000;
        }
        let positions = projected_positions(&state.accounts[0]);
        assert_eq!(
            positions[&crate::StockId(0)].qty(),
            200,
            "纯外部在途不得漏记"
        );
        assert_eq!(
            positions[&crate::StockId(0)].cost_price(),
            Some(crate::money::Money::from_cents(1_500)),
            "成本分母=总持仓（300_000/200），不是 shares=0"
        );
    }

    /// 无个人峰值：显式 Unavailable，不 panic、不伪造回撤。
    #[test]
    fn missing_personal_peak_keeps_risk_unavailable() {
        let state = chain_harness(Side::Sell);
        let belief = belief_with_peak(None);
        let market = market_at(&[(0, PRICE)]);
        match risk_at_view(&state, &belief, &market) {
            crate::plans::urgency::risk::RiskUrgencyAssessment::Unavailable { reason } => {
                assert!(reason.contains("no own-observed institution equity peak"));
            }
            other => panic!("无峰值须显式 Unavailable：{other:?}"),
        }
    }

    /// 缺行情：在途持仓估值不得回退到 1 分默认价，必须显式失败。
    #[test]
    #[should_panic(expected = "组内权益计算缺股")]
    fn missing_market_view_fails_explicitly() {
        let mut state = chain_harness(Side::Sell);
        set_sell_remaining(&mut state, 200);
        let belief = belief_with_peak(Some(300_000));
        observe(&state, &belief, &market_at(&[]));
    }

    /// 估值溢出：价格×数量超出 i64 分域必须显式失败（不得饱和/回退）。
    #[test]
    #[should_panic(expected = "组内权益持仓估值失败")]
    fn valuation_overflow_fails_explicitly() {
        let mut state = chain_harness(Side::Sell);
        set_sell_remaining(&mut state, 200);
        let belief = belief_with_peak(Some(300_000));
        observe(&state, &belief, &market_at(&[(0, i64::MAX / 2)]));
    }
}
