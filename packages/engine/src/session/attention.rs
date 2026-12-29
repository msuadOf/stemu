//! 管理 NPC 个体注意力与观察节奏。
//! 候选接受概率由市场、个人观察节奏与最近关注共同决定，候选调度和个股发现分别保存进度。
//! 公共信号形成发现权重，个人状态决定是否观察；发现机会不等于自动获知。

use super::*;
use crate::experience::PersonalWatchlist;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// 单个 NPC 的随机注意力状态。市场越活跃，下一次观察的有效概率越高。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct NpcAttentionState {
    pub information_cadence: super::NpcInformationCadence,
    pub next_information_check: crate::calendar::CivilInstant,
    /// 平静市场下每 tick 至少观察一次的基础概率，∈(0,1]。
    pub base_probability: f64,
    /// 下一次评估实时观察概率的候选绝对游戏 tick。
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub next_attention_candidate_tick: u64,
    /// 该 NPC 独立注意力随机流的状态。
    #[serde(with = "u64_decimal")]
    #[ts(type = "string")]
    pub rng_state: u64,
    /// 个股发现随机流独立于候选调度。旧档缺此项时，沿用该档恢复时的调度起点。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::experience::optional_u64_decimal::serialize",
        deserialize_with = "deserialize_discovery"
    )]
    #[ts(optional, type = "string")]
    pub discovery_rng_state: Option<u64>,
}

fn deserialize_discovery<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    crate::orderbook::canonical_u64_decimal::deserialize(d).map(Some)
}

fn stock_attention_signal(stock: &StockView) -> f64 {
    let price_move = stock
        .recent_prices
        .first()
        .filter(|price| price.cents() > 0)
        .map_or(0.0, |first| {
            ((stock.last_price.cents() - first.cents()).unsigned_abs() as f64
                / first.cents() as f64
                / 0.02)
                .min(3.0)
        });
    let volume = if stock.relative_volume.is_finite() {
        (stock.relative_volume - 1.0).clamp(0.0, 3.0)
    } else {
        0.0
    };
    let imbalance = if stock.order_book_imbalance.is_finite() {
        stock.order_book_imbalance.abs().min(1.0)
    } else {
        0.0
    };
    price_move.max(volume).max(imbalance)
}

/// 连续竞价的日内 U 型观察节律，以交易所观察时刻计算。
fn intraday_u_curve_multiplier(second_of_day: u32) -> f64 {
    // 09:30 = 34200s, 10:15 = 36900s, 14:25 = 51900s, 15:00 = 54000s
    if (34_200..36_900).contains(&second_of_day) {
        let progress = f64::from(second_of_day - 34_200) / 2700.0;
        1.45 - 0.40 * progress
    } else if (36_900..51_900).contains(&second_of_day) {
        0.85
    } else if (51_900..=54_000).contains(&second_of_day) {
        let progress = f64::from(second_of_day - 51_900) / 2100.0;
        1.05 + 0.35 * progress
    } else {
        1.0
    }
}

/// 一轮只计算一次公开异动。持仓按市值加权，自选与全市场分别等权。
/// 三种信息来源的相对权重为 2、1、1（游戏假设），只纳入本人已有的渠道。
pub(crate) struct AttentionSignals {
    stocks: BTreeMap<StockId, (i64, f64)>,
    public: f64,
    uniform: bool,
    rhythm: Option<f64>,
    market_minute: u64,
    continuous: bool,
}

impl AttentionSignals {
    pub(crate) fn new(market: &MarketView) -> Self {
        let mut public = 0.0;
        let mut uniform = true;
        let mut stocks = BTreeMap::new();
        for (code, stock) in &market.stocks {
            let signal = stock_attention_signal(stock);
            uniform &= stocks.is_empty() || signal == public;
            stocks.insert(*code, (stock.last_price.cents(), signal));
            public += (signal - public) / stocks.len() as f64;
        }
        Self {
            stocks,
            public,
            uniform,
            rhythm: None,
            market_minute: market.market_minute,
            continuous: false,
        }
    }

    pub(crate) fn with_rhythm(
        mut self,
        enabled: bool,
        phase: crate::TradingPhase,
        second_of_day: u32,
    ) -> Self {
        self.continuous = phase == crate::TradingPhase::Continuous;
        self.rhythm = (enabled && self.continuous)
            .then(|| intraday_u_curve_multiplier(second_of_day));
        self
    }

    fn adjusted(&self, signal: f64) -> f64 {
        self.rhythm.map_or(signal, |factor| (signal * factor).clamp(0.0, 1.0))
    }

    pub(crate) fn personal(
        &self,
        positions: impl Iterator<Item = (StockId, u64)>,
        watchlist: Option<&PersonalWatchlist>,
    ) -> f64 {
        if self.uniform {
            return self.adjusted(self.public);
        }
        let mut weighted = self.public;
        let mut weight = 1.0;
        let mut capital = 0.0;
        let mut pressure = 0.0;
        for (code, qty) in positions.filter(|(_, qty)| *qty > 0) {
            let (price, signal) = self.stocks[&code];
            let value = price as f64 * qty as f64;
            capital += value;
            pressure += value * signal;
        }
        if capital > 0.0 {
            weighted += 2.0 * pressure / capital;
            weight += 2.0;
        }
        if let Some(list) = watchlist.filter(|list| list.stock_count() > 0) {
            weighted += list.stocks.keys().map(|code| self.stocks[code].1).sum::<f64>()
                / list.stock_count() as f64;
            weight += 1.0;
        }
        self.adjusted((weighted / weight).clamp(0.0, 3.0))
    }

    /// 连续竞价中，不盯盘时对异动反应较慢，刚查看过行情时会短暂地继续留意。
    /// 调整的是下一次实际观察的等待分布，不提前到期，不增加独立 RNG 抽样。
    pub(crate) fn reaction(
        &self,
        signal: f64,
        watchlist: Option<&PersonalWatchlist>,
        base_probability: f64,
        ticks_per_day: u64,
    ) -> f64 {
        if !self.continuous || base_probability == 1.0 {
            return signal;
        }
        // 按个人基础节奏，四分之一个交易日至少观察一次的概率。
        // 与工厂的逐 tick 换算互逆，避免同一个人因秒档与分钟档切换而改变性格。
        let readiness = -((-base_probability).ln_1p() * (ticks_per_day as f64 / 4.0)).exp_m1();
        let idle = signal * (0.5 + 0.5 * readiness);
        let Some(list) = watchlist.filter(|list| !list.stocks.is_empty()) else {
            return idle;
        };
        // 上日收盘与今日开盘共用分钟边界，无法确认是本日观察时，不延续隔夜注意力。
        let minute = self.market_minute;
        let day_start = minute - minute % u64::from(crate::GAME_INTRADAY_MINUTES_PER_DAY);
        if list.latest_attention_minute <= day_start {
            return idle;
        }
        let elapsed = minute
            .checked_sub(list.latest_attention_minute)
            .expect("个人关注时间不能晚于当前市场分钟");
        // 2 至 10 个交易分钟的短时关注为游戏假设，按真实观察刷新，随时间线性减弱。
        let focus = (1.0 - elapsed as f64 / (2.0 + 8.0 * readiness)).max(0.0);
        let attentive = signal + 0.5 * (1.0 - signal).max(0.0);
        idle + (attentive - idle) * focus
    }

    pub(super) fn for_session(
        market: &MarketView,
        view: &super::pipeline::npc_split::SessionReadView<'_>,
    ) -> Self {
        Self::new(market).with_rhythm(
            view.setup.config.intraday_u_curve_enabled,
            view.phase(),
            view.observation_civil_instant().second_of_day(),
        )
    }

    pub(super) fn for_account(
        &self,
        account: &crate::account::Account,
        watchlist: Option<&PersonalWatchlist>,
        base_probability: f64,
        ticks_per_day: u64,
    ) -> f64 {
        let signal = self.personal(
            account.positions().iter().map(|(code, position)| (*code, position.qty())),
            watchlist,
        );
        self.reaction(signal, watchlist, base_probability, ticks_per_day)
    }
}

#[cfg(test)]
pub(crate) fn market_attention_signal(market: &MarketView) -> f64 {
    AttentionSignals::new(market).public
}

fn effective_observation_probability(kind: AccountKind, base_probability: f64, signal: f64) -> f64 {
    let sensitivity = match kind {
        AccountKind::Retail => 0.75,
        AccountKind::Inst => 0.40,
        AccountKind::Hot => 1.25,
        // 回购专户无策略（委托由执行器产生，B4d），不参与注意力观察——
        // 与玩家同形：零信号放大。
        AccountKind::Player
        | AccountKind::IssuerRepurchase
        | AccountKind::EtfMarketMaker
        | AccountKind::StabilizationFund => 0.0,
    };
    (base_probability * (1.0 + sensitivity * signal)).min(1.0)
}

pub(crate) fn maximum_observation_probability(kind: AccountKind, base_probability: f64) -> f64 {
    let sensitivity = match kind {
        AccountKind::Retail => 0.75,
        AccountKind::Inst => 0.40,
        AccountKind::Hot => 1.25,
        AccountKind::Player
        | AccountKind::IssuerRepurchase
        | AccountKind::EtfMarketMaker
        | AccountKind::StabilizationFund => 0.0,
    };
    (base_probability * (1.0 + sensitivity * 3.0)).min(1.0)
}

pub(crate) fn attention_candidate_is_observation(
    kind: AccountKind,
    base_probability: f64,
    signal: f64,
    rng: &mut dyn Rng,
) -> bool {
    let maximum = maximum_observation_probability(kind, base_probability);
    let current = effective_observation_probability(kind, base_probability, signal);
    rng.next_f64() < current / maximum
}

pub(crate) fn sample_attention_wait(probability: f64, rng: &mut dyn Rng) -> u64 {
    debug_assert!(probability.is_finite() && probability > 0.0 && probability <= 1.0);
    if probability >= 1.0 {
        return 1;
    }
    let draw = rng.next_f64();
    let wait = ((1.0 - draw).ln() / (-probability).ln_1p()).floor() + 1.0;
    wait.clamp(1.0, u64::MAX as f64) as u64
}

// ---- 公共发现权重与个人发现抽样；GameSession 负责接线 ----
//
// 发现面输入只有两类**公共**数据：市场视图（行情/量能）与公告曝光集合
// （由 information::discovery_candidates 公开接口派生）。私有经营
// 事实（未披露总账/CompanyState 内部）结构性不可达；新曝光只提高发现
// 机会，不产生自动获知；只有 record_acquisition 才登记个人获知。

/// 30 分钟窗口 |涨跌| 达到该比例视为异常（版本化待校准游戏假设）。
const DISCOVERY_ANOMALY_MOVE_RATIO: f64 = 0.02;
/// 相对量能达到该倍率视为异常。
const DISCOVERY_ANOMALY_RELATIVE_VOLUME: f64 = 2.0;
/// 三类公共信号的发现权重加成；基础权重恒为 1.0（全市场发现机会保留）。
const DISCOVERY_MOVE_BOOST: f64 = 1.0;
const DISCOVERY_VOLUME_BOOST: f64 = 1.0;
const DISCOVERY_ANNOUNCEMENT_BOOST: f64 = 2.0;
/// 继承 behavior 选股的持仓优先基础概率：60% 持仓优先、40% 全市场发现。
const HELD_PRIORITY_PROBABILITY: f64 = 0.60;
/// 继承 behavior 选股的关注列表偏好概率：发现分支先看关注列表。
const WATCHLIST_BIAS_PROBABILITY: f64 = 0.70;
/// 「30 分钟涨跌」信号最多回看的标准交易分钟数。
const DISCOVERY_MOVE_WINDOW_MINUTES: usize = 30;

/// 最近 ≤30 个已完成交易分钟内 |涨跌| 是否达到异常阈值。
///
/// 不足两个完整分钟或窗口首价非正时无信号——缺样本不伪装异常。
fn abnormal_thirty_minute_move(view: &StockView) -> bool {
    let closes = &view.recent_market_minute_prices;
    if closes.len() < 2 {
        return false;
    }
    let start = closes.len().saturating_sub(DISCOVERY_MOVE_WINDOW_MINUTES);
    let first = closes[start].cents();
    if first <= 0 {
        return false;
    }
    let last = closes[closes.len() - 1].cents();
    let change = (last - first).unsigned_abs() as f64 / first as f64;
    change >= DISCOVERY_ANOMALY_MOVE_RATIO
}

/// 相对量能是否达到异常阈值（非有限值 = 无同期预期量基准，无信号）。
fn abnormal_relative_volume(view: &StockView) -> bool {
    view.relative_volume.is_finite() && view.relative_volume >= DISCOVERY_ANOMALY_RELATIVE_VOLUME
}

/// 单股公共信号发现权重：1.0 基础 + 异常涨跌/异常量能/公告曝光加成。
fn stock_discovery_weight(view: &StockView, announcement_exposed: bool) -> f64 {
    let mut weight = 1.0;
    if abnormal_thirty_minute_move(view) {
        weight += DISCOVERY_MOVE_BOOST;
    }
    if abnormal_relative_volume(view) {
        weight += DISCOVERY_VOLUME_BOOST;
    }
    if announcement_exposed {
        weight += DISCOVERY_ANNOUNCEMENT_BOOST;
    }
    weight
}

/// 按权重从候选池抽样（BTreeMap 确定性顺序；恰好一次 `next_f64` 抽样）。
fn pick_weighted(
    market: &MarketView,
    candidates: &[&StockId],
    announcement_exposed: &BTreeSet<StockId>,
    rng: &mut dyn Rng,
) -> Option<StockId> {
    if candidates.is_empty() {
        return None;
    }
    let total: f64 = candidates
        .iter()
        .map(|code| {
            stock_discovery_weight(&market.stocks[*code], announcement_exposed.contains(*code))
        })
        .sum();
    let draw = rng.next_f64() * total;
    let mut cumulative = 0.0;
    for code in candidates {
        cumulative +=
            stock_discovery_weight(&market.stocks[*code], announcement_exposed.contains(*code));
        if draw < cumulative {
            return Some(*(*code));
        }
    }
    // 末位候选拥有 [Σ前缀, total) 区间；next_f64 < 1 使 draw < total，
    // 浮点边缘也必须落在末位区间内，绝不静默丢弃。
    Some(*candidates[candidates.len() - 1])
}

/// 个体发现选股内核：继承原候选结构（60% 持仓优先 → 70% 关注列表 →
/// 全市场），关注列表池与全市场池按公共信号发现权重加权。RNG 消费顺序
/// 与原 `behavior::select_observed_stock` 同构：各分支恰好一次门抽样 +
/// 一次选择抽样，仅选择抽样由 `next_range_u32` 换成一次加权 `next_f64`。
fn select_discovery_stock(
    market: &MarketView,
    held: &BTreeSet<StockId>,
    watchlist: &PersonalWatchlist,
    announcement_exposed: &BTreeSet<StockId>,
    rng: &mut dyn Rng,
) -> Option<StockId> {
    let held_in_market: Vec<&StockId> = held
        .iter()
        .filter(|code| market.stocks.contains_key(*code))
        .collect();
    if !held_in_market.is_empty() && rng.next_f64() < HELD_PRIORITY_PROBABILITY {
        let index = rng.next_range_u32(0, held_in_market.len() as u32) as usize;
        return Some(*held_in_market[index]);
    }
    let watched_in_market: Vec<&StockId> = watchlist
        .stocks
        .keys()
        .filter(|code| market.stocks.contains_key(*code))
        .collect();
    if !watched_in_market.is_empty() && rng.next_f64() < WATCHLIST_BIAS_PROBABILITY {
        return pick_weighted(market, &watched_in_market, announcement_exposed, rng);
    }
    if market.stocks.is_empty() {
        return None;
    }
    let all: Vec<&StockId> = market.stocks.keys().collect();
    pick_weighted(market, &all, announcement_exposed, rng)
}

impl NpcAttentionState {
    /// 公共信号发现权重表（经营与信息披露）：1.0 基础 + 异常30分钟涨跌/相对量能/公告
    /// 曝光加成。纯函数 of (公共市场视图, 公开曝光集合)——私有经营事实
    /// 结构性不可达；公告曝光集合由调用方从 discovery_candidates
    /// 接口派生；公司与股票映射、曝光新鲜度窗口由 GameSession 负责。
    pub fn discovery_weights(
        market: &MarketView,
        announcement_exposed: &BTreeSet<StockId>,
    ) -> BTreeMap<StockId, f64> {
        market
            .stocks
            .iter()
            .map(|(code, view)| {
                (
                    *code,
                    stock_discovery_weight(view, announcement_exposed.contains(code)),
                )
            })
            .collect()
    }

    /// 个体发现抽样（经营与信息披露/个人计划生命周期）：继承原候选结构——60% 持仓优先（均匀，异常
    /// 权重不进入持仓分支）→ 70% 关注列表（加权）→ 全市场（加权）。
    ///
    /// 消费本 NPC 的个体注意力 RNG 流（继承原候选个体 RNG；推进
    /// `rng_state`）。`held` 来自权威账户持仓；选中的候选由接线在观察被
    /// 接受时写入关注列表（`PersonalWatchlist::record_attention`），获知
    /// 内容只能另行经 `record_acquisition`——新曝光不等于已读。
    pub fn sample_discovery_stock(
        &mut self,
        market: &MarketView,
        held: &BTreeSet<StockId>,
        watchlist: &PersonalWatchlist,
        announcement_exposed: &BTreeSet<StockId>,
    ) -> Option<StockId> {
        let mut rng = SplitMix64::new(self.discovery_rng_state.unwrap_or(self.rng_state));
        let picked =
            select_discovery_stock(market, held, watchlist, announcement_exposed, &mut rng);
        self.discovery_rng_state = Some(rng.state);
        self.rng_state = rng.state;
        picked
    }
}

/// 只拥有候选堆；权威 NpcAttentionState 及独立 RNG 仍由 Session 保存。
#[derive(Clone, Debug, Default)]
pub(super) struct NpcAttentionScheduler {
    candidates: BinaryHeap<Reverse<(u64, AccountId)>>,
}

impl NpcAttentionScheduler {
    pub(super) fn enqueue(&mut self, tick: u64, id: AccountId) {
        self.candidates.push(Reverse((tick, id)));
    }

    pub(super) fn next_scheduled_tick(&self) -> Option<u64> {
        self.candidates.peek().map(|Reverse((tick, _))| *tick)
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.candidates.clear();
    }

    #[cfg(test)]
    pub(super) fn iter(&self) -> impl Iterator<Item = &(u64, AccountId)> {
        self.candidates.iter().map(|Reverse(entry)| entry)
    }
}

impl FromIterator<(u64, AccountId)> for NpcAttentionScheduler {
    fn from_iter<T: IntoIterator<Item = (u64, AccountId)>>(entries: T) -> Self {
        Self {
            candidates: entries.into_iter().map(Reverse).collect(),
        }
    }
}

impl NpcAttentionScheduler {
    pub(super) fn pop_due(
        &mut self,
        tick: u64,
        current_candidate_tick: impl Fn(AccountId) -> Option<u64>,
    ) -> (Vec<AccountId>, Vec<(u64, AccountId)>) {
        let mut due = Vec::new();
        let mut popped = Vec::new();
        while let Some(Reverse((scheduled_tick, _))) = self.candidates.peek() {
            if *scheduled_tick > tick {
                break;
            }
            let Reverse((scheduled_tick, id)) = self
                .candidates
                .pop()
                .expect("peeked attention entry must still exist");
            popped.push((scheduled_tick, id));
            if current_candidate_tick(id) == Some(scheduled_tick) {
                due.push(id);
            }
        }
        // 用户已授权放宽：到期 NPC 不要求按 ID 排序，只要求每账户恰一次。
        // HashSet 去重替代 sort+dedup，保留"每账户恰一次"性质。
        let mut seen = std::collections::HashSet::new();
        due.retain(|id| seen.insert(*id));
        (due, popped)
    }
}

impl NpcAttentionState {
    pub(super) fn evaluate_candidate_with_signal(
        &mut self,
        kind: AccountKind,
        signal: f64,
        tick: u64,
    ) -> bool {
        let mut rng = SplitMix64::new(self.rng_state);
        let observes =
            attention_candidate_is_observation(kind, self.base_probability, signal, &mut rng);
        let wait = sample_attention_wait(
            maximum_observation_probability(kind, self.base_probability),
            &mut rng,
        );
        self.rng_state = rng.state;
        self.next_attention_candidate_tick = tick.saturating_add(wait);
        observes
    }
}

#[cfg(test)]
mod attention_tests {
    use super::*;

    struct SequenceRng {
        values: Vec<f64>,
        index: usize,
    }

    impl Rng for SequenceRng {
        fn next_f64(&mut self) -> f64 {
            let value = self.values[self.index.min(self.values.len() - 1)];
            self.index += 1;
            value
        }

        fn next_range_u32(&mut self, lo: u32, _hi: u32) -> u32 {
            lo
        }
    }

    fn attention_view(last: i64, first: i64, relative_volume: f64, imbalance: f64) -> MarketView {
        MarketView {
            tick: 7,
            market_minute: 0,
            stocks: [(
                StockId(0),
                StockView {
                    best_bid: Some(Money::from_cents(last - 1)),
                    best_ask: Some(Money::from_cents(last + 1)),
                    last_price: Money::from_cents(last),
                    daily_upper_limit: Money::from_cents(last * 11 / 10),
                    daily_lower_limit: crate::Money::ZERO,
                    max_buy_price: Money::from_cents(last * 11 / 10),
                    min_sell_price: Money::from_cents(last * 9 / 10),
                    recent_prices: vec![Money::from_cents(first), Money::from_cents(last)],
                    recent_market_minute_prices: vec![
                        Money::from_cents(first),
                        Money::from_cents(last),
                    ],
                    relative_volume,
                    order_book_imbalance: imbalance,
                    limit_seal_ratio: 0.0,
                },
            )]
            .into(),
        }
    }

    fn visibility_game(opening: u64, closing: u64) -> GameSession {
        let mut setup = crate::session::npc_working_quote_tests::quote_setup(opening);
        setup.npcs.inst_count = 0;
        setup.ticks_per_day = 8;
        setup.closing_auction_ticks = closing;
        GameSession::new(setup, 800).unwrap()
    }

    fn enqueue(game: &mut GameSession, side: Side, cents: i64, qty: u64) {
        game.enqueue_player_intent(
            AccountId(0),
            Intent::PlaceLimit {
                code: StockId(0),
                side,
                price: LimitPrice::Fixed(Money::from_cents(cents)),
                qty,
            },
        )
        .unwrap();
    }

    #[test]
    fn opening_hidden_book_does_not_change_public_depth_imbalance_or_attention_probability() {
        let mut game = visibility_game(6, 0);
        let public_before = game.build_market_view();
        let signal_before = market_attention_signal(&public_before);
        let probability_before =
            effective_observation_probability(AccountKind::Retail, 0.10, signal_before);
        enqueue(&mut game, Side::Buy, 1_000, 100);
        let events = game.step().unwrap();
        assert!(!events
            .iter()
            .any(|event| matches!(event, Event::Trade { .. })));
        if crate::runtime::step_runtime_enabled() {
            // D5 读面适配：私有真簿权威=desk（session markets 恒空）——
            // 镜像承载唯一 book 断言。
            assert_eq!(
                game.state.desk_book_mirror[&StockId(0)].orders.len(),
                1,
                "真实活动单仍由唯一 book 拥有（desk 镜像）"
            );
        } else {
            assert_eq!(
                game.state.markets[&StockId(0)].resting_order_count(),
                1,
                "真实活动单仍由唯一 book 拥有"
            );
        }
        let public = game.snapshot();
        assert_eq!(public.markets[&StockId(0)].best_bid, None);
        assert_eq!(public.markets[&StockId(0)].best_ask, None);
        assert!(
            public.markets[&StockId(0)].bids.is_empty()
                && public.markets[&StockId(0)].asks.is_empty()
        );
        let npc_view = game.build_market_view();
        assert_eq!(npc_view.stocks[&StockId(0)].order_book_imbalance, 0.0);
        assert_eq!(market_attention_signal(&npc_view), signal_before);
        assert_eq!(
            effective_observation_probability(
                AccountKind::Retail,
                0.10,
                market_attention_signal(&npc_view)
            ),
            probability_before
        );
        assert_eq!(
            game.player_working_orders().len(),
            1,
            "自身订单不能跟随公开门禁被隐藏"
        );
        assert!(public.accounts[&AccountId(0)].reserved_cash > Money::ZERO);
    }

    #[test]
    fn closing_keeps_continuous_orders_public_but_hides_new_auction_orders_and_preserves_self_view()
    {
        let mut game = visibility_game(0, 3);
        game.fixture_account_mut(&AccountId(0))
            .unwrap()
            .grant_position(StockId(0), 1_000, Money::from_cents(1_000))
            .unwrap();
        enqueue(&mut game, Side::Buy, 900, 100);
        game.step().unwrap();
        while game.tick() < 5 {
            game.step().unwrap();
        }
        assert_eq!(game.phase(), TradingPhase::ClosingAuction);
        let old_seq = if crate::runtime::step_runtime_enabled() {
            // D5 读面适配：镜像首单的 desk 序号（身份跨档锚）。
            game.state.desk_book_mirror[&StockId(0)].orders[0].4
        } else {
            game.state.markets[&StockId(0)].resting_orders()[0].seq
        };
        let old_public = game.snapshot().markets[&StockId(0)].clone();
        let old_view = game.build_market_view();
        let old_probability = effective_observation_probability(
            AccountKind::Retail,
            0.10,
            market_attention_signal(&old_view),
        );
        enqueue(&mut game, Side::Sell, 1_100, 300);
        game.step().unwrap();
        if crate::runtime::step_runtime_enabled() {
            assert_eq!(game.state.desk_book_mirror[&StockId(0)].orders.len(), 2);
            assert!(
                game.state.desk_book_mirror[&StockId(0)]
                    .orders
                    .iter()
                    .any(|(_, side, price, _, _, _, _)| *side == Side::Sell
                        && *price == Money::from_cents(1_100)),
                "私有真实 book 保留竞价新单（desk 镜像）"
            );
        } else {
            let market = &game.state.markets[&StockId(0)];
            assert_eq!(market.resting_order_count(), 2);
            assert_eq!(
                market.best_ask(),
                Some(Money::from_cents(1_100)),
                "私有真实 book 保留竞价新单"
            );
        }
        let public = game.snapshot();
        assert_eq!(public.markets[&StockId(0)].best_bid, old_public.best_bid);
        assert_eq!(public.markets[&StockId(0)].bids, old_public.bids);
        assert_eq!(public.markets[&StockId(0)].best_ask, None);
        assert!(public.markets[&StockId(0)].asks.is_empty());
        let new_view = game.build_market_view();
        assert_eq!(
            new_view.stocks[&StockId(0)].order_book_imbalance,
            old_view.stocks[&StockId(0)].order_book_imbalance
        );
        assert_eq!(
            effective_observation_probability(
                AccountKind::Retail,
                0.10,
                market_attention_signal(&new_view)
            ),
            old_probability
        );
        assert_eq!(game.player_working_orders().len(), 2);
        assert_eq!(
            public.accounts[&AccountId(0)].reserved_sell_qty[&StockId(0)],
            300
        );
        let mut restored = GameSession::restore(&game.save().unwrap()).unwrap();
        if crate::runtime::step_runtime_enabled() {
            // D5 断言面适配：镜像随首拍 desk 权威刷新（截点自档恢复——
            // 可见性截点跨档语义不变；恢复时点从静默读面变为一拍后）。
            restored.step().unwrap();
            assert_eq!(
                restored.state.desk_book_mirror[&StockId(0)].orders[0].4,
                old_seq
            );
            assert_eq!(
                restored.snapshot().markets[&StockId(0)].bids,
                old_public.bids
            );
            assert!(
                restored.snapshot().markets[&StockId(0)].asks.is_empty(),
                "恢复必须保留原可见性截点"
            );
        } else {
            assert_eq!(
                restored.state.markets[&StockId(0)].resting_orders()[0].seq,
                old_seq
            );
            assert_eq!(
                restored.snapshot().markets[&StockId(0)].bids,
                old_public.bids
            );
            assert!(
                restored.snapshot().markets[&StockId(0)].asks.is_empty(),
                "恢复必须保留原可见性截点"
            );
        }
        while restored.tick() < 8 {
            restored.step().unwrap();
        }
        // D5 runtime 分支：恢复首拍 step 后 mirror 才重建（desk 权威
        // 在线）——日终清簿断言在末拍后成立。
        assert!(restored.snapshot().markets[&StockId(0)].bids.is_empty());
        assert!(restored.player_working_orders().is_empty());
    }

    #[test]
    fn opening_clearing_makes_original_sequence_remainders_public_without_repricing() {
        let mut game = visibility_game(6, 0);
        enqueue(&mut game, Side::Buy, 990, 100);
        game.step().unwrap();
        let runtime_mode = crate::runtime::step_runtime_enabled();
        let (original, original_serial) = if runtime_mode {
            let order = game.state.desk_book_mirror[&StockId(0)].orders[0];
            ((order.2, order.3), order.4)
        } else {
            let order = game.state.markets[&StockId(0)].resting_orders()[0].clone();
            ((order.price, order.qty), order.seq)
        };
        assert!(game.snapshot().markets[&StockId(0)].bids.is_empty());
        let mut completed = 0;
        while game.tick() < 4 {
            completed += game
                .step()
                .unwrap()
                .iter()
                .filter(|event| matches!(event, Event::AuctionCompleted { .. }))
                .count();
        }
        assert_eq!(completed, 1);
        assert_eq!(game.phase(), TradingPhase::PreOpen);
        if runtime_mode {
            // D5 读面适配：镜像单序/价/量承载揭示后余单锚（desk 权威——
            // 原序不变、不重报价）。
            let order = &game.state.desk_book_mirror[&StockId(0)].orders[0];
            assert_eq!((order.2, order.3), (Money::from_cents(990), 100));
            assert_eq!(order.4, original_serial);
        } else {
            let order = &game.state.markets[&StockId(0)].resting_orders()[0];
            assert_eq!(
                (order.price, order.qty, order.seq),
                (original.0, original.1, original_serial)
            );
        }
        assert_eq!(
            game.snapshot().markets[&StockId(0)].bids,
            vec![(Money::from_cents(990), 100)]
        );
        let view = game.build_market_view();
        assert_eq!(view.stocks[&StockId(0)].order_book_imbalance, 1.0);
        assert_eq!(
            effective_observation_probability(
                AccountKind::Retail,
                0.10,
                market_attention_signal(&view)
            ),
            0.10 * (1.0 + 0.75)
        );
    }

    #[test]
    fn isolated_move_still_reaches_the_public_without_waking_everyone_at_peak_strength() {
        let mut market = attention_view(1000, 1000, 1.0, 0.0);
        let active = attention_view(1000, 1000, 3.0, 0.0);
        market.stocks.insert(StockId(1), active.stocks[&StockId(0)].clone());
        assert_eq!(market_attention_signal(&market), 1.0);
    }

    #[test]
    fn personal_attention_distinguishes_market_value_and_watched_stock() {
        let mut market = attention_view(1000, 1000, 1.0, 0.0);
        let active = attention_view(2000, 2000, 3.0, 0.0);
        market.stocks.insert(StockId(1), active.stocks[&StockId(0)].clone());
        let signals = AttentionSignals::new(&market);
        let mut watched = PersonalWatchlist::new();
        watched.record_attention(&StockId(1), 0, 0).unwrap();
        let public = signals.personal(std::iter::empty(), None);
        let interested = signals.personal(std::iter::empty(), Some(&watched));
        let invested = signals.personal([(StockId(1), 100)].into_iter(), None);
        assert!(public < interested && interested < invested);
        assert_eq!(signals.personal([(StockId(1), 0)].into_iter(), None), public);
        assert_eq!(
            signals.personal([(StockId(0), 200), (StockId(1), 100)].into_iter(), None),
            public,
        );
        assert!(signals.personal([(StockId(0), 100), (StockId(1), 100)].into_iter(), None) > public);
        let mut same = attention_view(1000, 1000, 3.0, 0.0);
        same.stocks.insert(StockId(1), active.stocks[&StockId(0)].clone());
        let all = AttentionSignals::new(&same);
        assert_eq!(all.personal(std::iter::empty(), None), 2.0);
        assert_eq!(all.personal([(StockId(0), 100)].into_iter(), Some(&watched)), 2.0);
    }

    #[test]
    fn session_attention_matches_runtime_intraday_rhythm_only_in_continuous_trading() {
        let signal = |opening, enabled, imbalance| {
            let mut setup = crate::session::npc_working_quote_tests::quote_setup(opening);
            setup.config.intraday_u_curve_enabled = enabled;
            let game = GameSession::new(setup, 12).unwrap();
            let market = attention_view(1000, 1000, 1.0, imbalance);
            AttentionSignals::for_session(&market, &game.read_view())
                .personal(std::iter::empty(), None)
        };
        assert_eq!(signal(0, false, 0.5), 0.5);
        assert_eq!(signal(6, true, 0.5), 0.5);
        assert_eq!(signal(0, true, 0.5), 0.725);
        assert_eq!(signal(0, true, 1.0), 1.0);
    }

    fn reaction_at(
        minute: u64,
        last: Option<u64>,
        observations: f64,
        ticks_per_day: u64,
        signal: f64,
    ) -> f64 {
        let mut market = attention_view(1000, 1000, 1.0, 0.0);
        market.market_minute = minute;
        let mut list = PersonalWatchlist::new();
        if let Some(last) = last {
            list.record_attention(&StockId(0), last, minute).unwrap();
        }
        let base = -(-observations / ticks_per_day as f64).exp_m1();
        AttentionSignals::new(&market)
            .with_rhythm(false, TradingPhase::Continuous, 36_000)
            .reaction(signal, Some(&list), base, ticks_per_day)
    }

    #[test]
    fn reaction_time_distinguishes_frequency_without_extra_rng_or_tick_bias() {
        let slow = reaction_at(30, None, 0.2, 255, 1.0);
        let fast = reaction_at(30, None, 20.0, 255, 1.0);
        assert!(0.0 < slow && slow < fast && fast <= 1.0);
        for last in [None, Some(28)] {
            let minute = reaction_at(30, last, 4.0, 255, 1.0);
            let second = reaction_at(30, last, 4.0, 15_300, 1.0);
            assert!((minute - second).abs() < 1e-12);
        }
        let mut quiet = SplitMix64::new(8);
        let mut watching = quiet.clone();
        let mut faster = false;
        for _ in 0..64 {
            let a = attention_candidate_is_observation(AccountKind::Retail, 0.01, slow, &mut quiet);
            let b = attention_candidate_is_observation(AccountKind::Retail, 0.01, fast, &mut watching);
            assert!(!a || b);
            faster |= b && !a;
            assert_eq!(quiet.state, watching.state);
        }
        assert!(faster);
    }

    #[test]
    fn reaction_focus_decays_from_a_real_observation_and_stops_at_day_boundary() {
        let focused = |minute| reaction_at(minute, Some(30), 4.0, 255, 0.0);
        assert!(focused(30) > focused(31) && focused(31) > focused(32));
        assert_eq!(focused(45), 0.0);
        assert_eq!(reaction_at(30, None, 4.0, 255, 0.0), 0.0);
        assert_eq!(reaction_at(241, Some(239), 4.0, 255, 0.0), 0.0);
        assert_eq!(reaction_at(241, Some(240), 4.0, 255, 0.0), 0.0);
        assert!((0.0..=3.0).contains(&reaction_at(31, Some(30), 0.1, 255, 3.0)));
    }

    #[test]
    fn reaction_keeps_auction_and_forced_attention_independent_of_focus() {
        let mut market = attention_view(1000, 1000, 1.0, 0.0);
        market.market_minute = 5;
        let mut watched = PersonalWatchlist::new();
        watched.record_attention(&StockId(0), 4, 5).unwrap();
        for phase in [TradingPhase::CallAuction, TradingPhase::ClosingAuction] {
            let signals = AttentionSignals::new(&market).with_rhythm(true, phase, 34_200);
            assert_eq!(signals.reaction(0.2, Some(&watched), 0.1, 255), 0.2);
        }
        let signals = AttentionSignals::new(&market)
            .with_rhythm(false, TradingPhase::Continuous, 36_000);
        assert_eq!(signals.reaction(0.2, Some(&watched), 1.0, 255), 0.2);
    }

    #[test]
    fn market_activity_monotonically_increases_attention_probability() {
        let quiet = attention_view(1_000, 1_000, 1.0, 0.0);
        let active = attention_view(940, 1_000, 2.5, -0.8);

        for kind in [AccountKind::Retail, AccountKind::Inst, AccountKind::Hot] {
            let quiet_probability =
                effective_observation_probability(kind, 0.10, market_attention_signal(&quiet));
            let active_probability =
                effective_observation_probability(kind, 0.10, market_attention_signal(&active));
            assert_eq!(quiet_probability, 0.10);
            assert!(active_probability > quiet_probability, "{kind:?}");
            assert!(active_probability <= 1.0, "{kind:?}");
        }
    }

    #[test]
    fn thinning_uses_market_state_at_the_candidate_tick() {
        let quiet = attention_view(1_000, 1_000, 1.0, 0.0);
        let active = attention_view(940, 1_000, 2.5, -0.8);
        let mut quiet_rng = SequenceRng {
            values: vec![0.5],
            index: 0,
        };
        let mut active_rng = SequenceRng {
            values: vec![0.5],
            index: 0,
        };

        assert!(!attention_candidate_is_observation(
            AccountKind::Retail,
            0.10,
            market_attention_signal(&quiet),
            &mut quiet_rng,
        ));
        assert!(attention_candidate_is_observation(
            AccountKind::Retail,
            0.10,
            market_attention_signal(&active),
            &mut active_rng,
        ));
    }

    #[test]
    fn attention_wait_samples_the_exact_geometric_distribution_without_a_short_tail_cap() {
        let mut succeeds_on_third = SequenceRng {
            values: vec![0.75],
            index: 0,
        };
        assert_eq!(sample_attention_wait(0.5, &mut succeeds_on_third), 3);

        let mut long_wait = SequenceRng {
            values: vec![0.999_999],
            index: 0,
        };
        assert!(sample_attention_wait(0.000_001, &mut long_wait) > 10_000);
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;

    #[test]
    fn insertion_order_does_not_change_due_ids_or_popped_entries() {
        let entries = [
            (2, AccountId(2)),
            (1, AccountId(1)),
            (2, AccountId(2)),
            (3, AccountId(3)),
        ];
        let mut forward: NpcAttentionScheduler = entries.into_iter().collect();
        let mut reverse: NpcAttentionScheduler = entries.into_iter().rev().collect();
        let current = |id| Some(if id == AccountId(1) { 4 } else { 2 });
        assert_eq!(forward.pop_due(3, current), reverse.pop_due(3, current));
        assert_eq!(forward.next_scheduled_tick(), None);
    }

    #[test]
    fn stale_due_entries_are_returned_but_only_current_ids_wake_once() {
        let mut scheduler: NpcAttentionScheduler = [
            (2, AccountId(2)),
            (1, AccountId(1)),
            (2, AccountId(2)),
            (3, AccountId(3)),
            (5, AccountId(4)),
        ]
        .into_iter()
        .collect();
        let current = [(AccountId(1), 7), (AccountId(2), 2)]
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let (due, popped) = scheduler.pop_due(3, |id| current.get(&id).copied());
        assert_eq!(due, vec![AccountId(2)]);
        assert_eq!(
            popped,
            vec![
                (1, AccountId(1)),
                (2, AccountId(2)),
                (2, AccountId(2)),
                (3, AccountId(3))
            ]
        );
        assert_eq!(
            scheduler.iter().copied().collect::<Vec<_>>(),
            vec![(5, AccountId(4))]
        );
        scheduler.enqueue(4, AccountId(3));
        let candidate = scheduler.clone();
        scheduler.clear();
        assert_eq!(scheduler.iter().count(), 0);
        assert_eq!(candidate.iter().count(), 2);
    }
}
