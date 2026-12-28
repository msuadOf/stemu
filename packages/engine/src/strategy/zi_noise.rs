//! 散户 ZiNoiseStrategy：trait 封壳，委托数据驱动内核并叠加个体行为判断。

mod wait_cost;

use super::*;

use super::retail::decide_retail;
use crate::behavior::{decide_retail_position, decide_retail_position_with_experience};

/// 散户：噪音到达 + 追涨、下跌抄底与亏损止损。
///
/// 在个体观察 tick 上以 arrival_rate 概率「到达」；若到达，按 chase_prob 概率
/// 顺近期趋势。下跌时，未触发止损者可尝试抄底，达到动态止损线且可卖者主动止损；
/// 当日买入仓位遵守 T+1。非趋势分支仍随机选择方向，但无资产支持时不产生无效意图。
/// 纯逻辑：所有随机经注入 `&mut dyn Rng`（可重放、可单测）；价格用 Money，禁止 f64 存储权威状态。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZiNoiseStrategy {
    pub(super) retail_style: RetailStyle,
    /// 每次观察时的到达概率，∈[0,1]。0 → 永不动作。
    #[serde(with = "super::state::exact_float")]
    pub(super) arrival_rate: f64,
    /// 个体每单股数；工厂以配置值为群体中心采样。
    order_size_mean: u32,
    /// 追势概率，∈[0,1]。
    #[serde(with = "super::state::exact_float")]
    pub(super) chase_prob: f64,
    #[serde(with = "super::state::exact_float")]
    pub(super) dip_threshold: f64,
    #[serde(with = "super::state::exact_float")]
    pub(super) stop_loss_threshold: f64,
    #[serde(with = "super::state::exact_float")]
    pub(super) take_profit_threshold: f64,
    #[serde(with = "super::state::exact_float")]
    pub(super) volume_confirmation: f64,
    /// 一次加仓的目标调整步幅（100 bp = 1 个百分点），不是持仓上限。
    pub(super) position_step_bp: u32,
    #[serde(with = "super::state::exact_float")]
    pub(super) base_observation_probability: f64,
}

impl ZiNoiseStrategy {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_personal_analysis(
        &self,
        decision: &mut StrategyDecision,
        assessments: &BTreeMap<StockId, crate::plans::CandidateAssessment>,
        market: &MarketView,
        own: &SelfView,
        risk: &AccountRiskObservation,
        experience: &RetailExperienceState,
        market_minute: u64,
        rng: &mut dyn Rng,
        config: &GameConfig,
    ) {
        let data = self.strategy_data();
        if data.arrival_rate == 0.0 {
            return;
        }
        let original = decision
            .position_decision
            .take()
            .expect("retail analysis requires a position decision");
        let position = crate::behavior::apply_personal_analysis(
            original.clone(),
            assessments,
            own,
            market,
            risk,
            experience,
            market_minute,
            f64::from(data.position_step_bp) / 10_000.0,
            rng,
        );
        if position == original {
            decision.position_decision = Some(original);
            return;
        }
        decision.intents =
            retail_position_decision_to_intents(&data, &position, market, own, config, None);
        decision.reviewed_stocks = position.code.iter().cloned().collect();
        decision.position_decision = Some(position);
    }
    /// 把本实例的全部散户参数投影到临时 StrategyData，不增加持久化状态。
    pub(crate) fn strategy_data(&self) -> StrategyData {
        let mut data =
            StrategyData::retail(self.arrival_rate, self.order_size_mean, self.chase_prob);
        data.dip_threshold = self.dip_threshold;
        data.stop_loss_threshold = self.stop_loss_threshold;
        data.take_profit_threshold = self.take_profit_threshold;
        data.volume_confirmation = self.volume_confirmation;
        data.position_step_bp = self.position_step_bp;
        data.base_observation_probability = self.base_observation_probability;
        data
    }

    pub(super) fn validate_state(&self) -> Result<(), StrategyStateError> {
        Self::new(self.arrival_rate, self.order_size_mean, self.chase_prob)
            .map_err(|error| StrategyStateError::InvalidParameters(error.to_string()))?;
        if [
            self.dip_threshold,
            self.stop_loss_threshold,
            self.take_profit_threshold,
            self.volume_confirmation,
        ]
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
            || self.position_step_bp > 10_000
            || !(0.0..=1.0).contains(&self.base_observation_probability)
        {
            return Err(StrategyStateError::InvalidParameters(
                "invalid retail risk or observation parameters".to_owned(),
            ));
        }
        Ok(())
    }

    /// 构造并校验参数。任一非法 → `StrategyError::InvalidParam`（防御式：不静默用默认值）。
    pub fn new(
        arrival_rate: f64,
        order_size_mean: u32,
        chase_prob: f64,
    ) -> Result<Self, StrategyError> {
        if !(0.0..=1.0).contains(&arrival_rate) {
            return Err(StrategyError::InvalidParam {
                param: "arrival_rate",
                reason: format!("{arrival_rate} not in [0,1]"),
            });
        }
        if order_size_mean == 0 {
            return Err(StrategyError::InvalidParam {
                param: "order_size_mean",
                reason: "must be > 0".to_string(),
            });
        }
        if !(0.0..=1.0).contains(&chase_prob) {
            return Err(StrategyError::InvalidParam {
                param: "chase_prob",
                reason: format!("{chase_prob} not in [0,1]"),
            });
        }
        Ok(ZiNoiseStrategy {
            retail_style: RetailStyle::Noise,
            arrival_rate,
            order_size_mean,
            chase_prob,
            dip_threshold: 0.02,
            stop_loss_threshold: 0.05,
            take_profit_threshold: 0.08,
            volume_confirmation: 0.60,
            position_step_bp: 875,
            base_observation_probability: 1.0,
        })
    }
}

impl ProductionStrategy for ZiNoiseStrategy {
    fn state(&self) -> Result<StrategyState, StrategyStateError> {
        Ok(StrategyState::ZiNoise(self.clone()))
    }
}

impl Strategy for ZiNoiseStrategy {
    fn profile(&self) -> StrategyProfile {
        StrategyProfile::Retail(self.retail_style)
    }
    fn strategy_family(&self) -> StrategyFamily {
        StrategyFamily::RetailBehavior
    }

    fn retail_style(&self) -> Option<RetailStyle> {
        Some(self.retail_style)
    }

    fn base_observation_probability(&self) -> f64 {
        self.base_observation_probability
    }

    fn updates_working_quotes_on_empty_decision(&self) -> bool {
        false
    }

    fn decide_with_behavior(
        &mut self,
        market: &MarketView,
        own: &SelfView,
        behavior_market: Option<&BehaviorMarketObservation>,
        account_risk: Option<&AccountRiskObservation>,
        rng: &mut dyn Rng,
        config: &GameConfig,
    ) -> StrategyDecision {
        match (behavior_market, account_risk) {
            (Some(behavior_market), Some(account_risk)) => {
                let data = self.strategy_data();
                let decision = decide_retail_position(
                    &data,
                    self.retail_style,
                    market,
                    own,
                    behavior_market,
                    account_risk,
                    rng,
                );
                StrategyDecision {
                    intents: retail_position_decision_to_intents(
                        &data, &decision, market, own, config, None,
                    ),
                    reviewed_stocks: decision.code.into_iter().collect(),
                    position_decision: Some(decision),
                }
            }
            (None, None) => StrategyDecision {
                intents: self.decide(market, own, rng, config),
                reviewed_stocks: BTreeSet::new(),
                position_decision: None,
            },
            _ => panic!("behavior market and account-risk observations must be supplied together"),
        }
    }

    fn decide_with_experience(
        &mut self,
        market: &MarketView,
        own: &SelfView,
        behavior_market: Option<&BehaviorMarketObservation>,
        account_risk: Option<&AccountRiskObservation>,
        experience: Option<&RetailExperienceState>,
        market_minute: u64,
        rng: &mut dyn Rng,
        config: &GameConfig,
    ) -> StrategyDecision {
        match (behavior_market, account_risk, experience) {
            (Some(behavior_market), Some(account_risk), Some(experience)) => {
                let data = self.strategy_data();
                let decision = decide_retail_position_with_experience(
                    &data,
                    self.retail_style,
                    market,
                    own,
                    behavior_market,
                    account_risk,
                    experience,
                    market_minute,
                    rng,
                );
                StrategyDecision {
                    intents: retail_position_decision_to_intents(
                        &data, &decision, market, own, config, None,
                    ),
                    reviewed_stocks: decision.code.into_iter().collect(),
                    position_decision: Some(decision),
                }
            }
            (Some(_), Some(_), None) => {
                panic!("retail behavior observations require retail experience state")
            }
            (None, None, None) => StrategyDecision {
                intents: self.decide(market, own, rng, config),
                reviewed_stocks: BTreeSet::new(),
                position_decision: None,
            },
            _ => panic!(
                "behavior market, account-risk, and retail experience must be supplied together"
            ),
        }
    }

    fn decide(
        &mut self,
        market: &MarketView,
        own: &SelfView,
        rng: &mut dyn Rng,
        config: &GameConfig,
    ) -> Vec<Intent> {
        // 委托给数据驱动内核（ADR-0006 数据化改造）：struct 字段映射成 StrategyData，
        // 调统一纯函数 decide_retail，保证「同种子同输出」不漂移。
        let data = self.strategy_data();
        decide_retail(&data, market, own, rng, config)
    }
}

/// 连续竞价散户报价上下文：提供个体心理价位离散种子与当前盘口前五档深度，
/// 用于生成覆盖涨跌停全区间的多层次挂单、打破一分钱价差僵持，并限制大卖单不超过盘口承接深度。
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetailQuoteContext {
    /// 首笔成交前，个人分析沿用本人当日的估价分歧。
    pub pre_trade_reference: Option<Money>,
    pub dispersion_seed: u64,
    pub bid_depth_shares: u64,
    pub continuous: bool,
}

/// 追势倾向越强，个人参考价越快跟随最新成交。首个完整分钟之前只用现价。
fn personal_reference(strategy: &StrategyData, stock: &StockView) -> i64 {
    let last = stock.last_price.cents();
    let Some(close) = stock.recent_market_minute_prices.last() else {
        return last;
    };
    let movement = Money::from_cents(last - close.cents());
    close.cents()
        + movement
            .apply_rate(strategy.chase_prob)
            .expect("合法价格之差按追势概率缩放不会溢出")
            .cents()
}

pub(crate) fn retail_position_decision_to_intents(
    strategy: &StrategyData,
    decision: &PositionDecision,
    market: &MarketView,
    own: &SelfView,
    config: &GameConfig,
    opening: Option<OpeningEstimate>,
) -> Vec<Intent> {
    retail_position_decision_to_intents_with_context(
        strategy, decision, market, own, config, opening, None,
    )
}

/// 心理报价在分配可用现金、可卖股数之前形成，复核原单无需模拟退款。
struct RetailPriceChoice {
    limit: Money,
    patient: bool,
    is_urgent_sell: bool,
    is_momentum_buy: bool,
}

fn retail_price_choice(
    strategy: &StrategyData,
    decision: &PositionDecision,
    stock: &StockView,
    own: &SelfView,
    opening: Option<OpeningEstimate>,
    quote_ctx: Option<RetailQuoteContext>,
) -> Option<RetailPriceChoice> {
    let code = decision.code.as_ref()?;
    if decision.desired_delta_shares == 0 {
        return None;
    }
    // 耐心调仓与止盈保留个人参考价，风险退出和追势按可见对手一档报价。
    use crate::behavior::DecisionReason;
    let patient = matches!(
        decision.reason,
        DecisionReason::PersonalAnalysis
            | DecisionReason::TakeProfit
            | DecisionReason::BreakEvenRelief
            | DecisionReason::Pullback
    );
    let is_urgent_sell = decision.desired_delta_shares < 0
        && matches!(
            decision.reason,
            DecisionReason::PositionRisk
                | DecisionReason::AccountDrawdown
                | DecisionReason::BroadMarketRisk
                | DecisionReason::Momentum
                | DecisionReason::RangeBreakdown
                | DecisionReason::ProfitGiveback
        );
    let is_momentum_buy = decision.desired_delta_shares > 0
        && matches!(
            decision.reason,
            DecisionReason::Momentum | DecisionReason::RangeBreakout
        );
    let limit = if let Some(estimate) = opening {
        estimate.quote(
            stock,
            decision.desired_delta_shares.signum(),
            patient,
            strategy.chase_prob,
        )
    } else if let Some(ctx) = quote_ctx {
        // 连续竞价有符号情绪（恐慌 ↔ 贪婪）驱动的通用报价模型（无硬阈值特判）：
        // - sentiment ∈ [-1.0, 1.0]：[-1, 0) 表示恐慌程度，0 表示中性，(0, 1] 表示贪婪程度；
        // - 由带符号短周期涨跌幅、盘口失衡度（买重为正/卖重为负）与个体倾向平滑合成；
        // - 贪婪区（sentiment > 0）：买方 FOMO 追价意愿上升，卖方逢高主动砸买一兑现意愿亦上升，
        //   双方在同一拉升价位自然碰撞放量；
        // - 恐慌区（sentiment < 0）：卖方恐慌主动砸买一逃离，买方更为谨慎仅温和低吸。
        let reference = || match (decision.reason, ctx.pre_trade_reference) {
            (DecisionReason::PersonalAnalysis, Some(price)) => price.cents(),
            _ => personal_reference(strategy, stock),
        };
        let mut qrng = crate::session::SplitMix64::new(ctx.dispersion_seed);
        let tier = qrng.next_f64();
        let spread_u = qrng.next_f64();
        let last = stock.last_price.cents();
        let signed_move = stock
            .recent_market_minute_prices
            .last()
            .filter(|prev| prev.cents() > 0)
            .map(|prev| (last - prev.cents()) as f64 / prev.cents() as f64)
            .unwrap_or(0.0);
        let signed_momentum = (signed_move / 0.025).clamp(-1.0, 1.0);
        let signed_imbalance = stock.order_book_imbalance.clamp(-1.0, 1.0);
        let personal_sentiment = if is_momentum_buy {
            0.80
        } else if is_urgent_sell {
            -0.80
        } else if patient {
            0.0
        } else if decision.desired_delta_shares > 0 {
            0.15
        } else {
            -0.15
        };
        let sentiment = (0.55 * signed_momentum
            + 0.25 * signed_imbalance
            + 0.20 * personal_sentiment)
            .clamp(-1.0, 1.0);
        let greed = sentiment.max(0.0);
        let fear = (-sentiment).max(0.0);
        let intensity = sentiment.abs();
        let near_span = (9.0 - 5.0 * intensity).max(3.0);
        // 远端挂单按本方一档至当日边界的剩余空间分层，仍偏向近端。
        // 空间不足时保留最小等待距离，交给下方的个人限价检查决定是否放弃。
        let far_ticks = |room: i64| {
            let start = near_span as i64;
            start + (spread_u * spread_u * (room - start).max(0) as f64).round() as i64
        };
        let quote = if decision.desired_delta_shares > 0 {
            // 仅实际跌停卖队列影响主动意愿。封单撤走后，最新成交价仍可能停在跌停价。
            let sealed_down =
                stock.best_bid.is_none() && stock.best_ask == Some(stock.effective_lower_limit());
            let buy_taker_prob = if sealed_down {
                (0.15 * (1.0 - 0.80 * stock.effective_limit_seal_ratio().sqrt())).clamp(0.02, 0.15)
            } else {
                let base = (0.28 + 0.36 * greed + 0.16 * fear).clamp(0.15, 0.72);
                match (stock.best_bid, stock.best_ask) {
                    (Some(bid), Some(ask))
                        if ctx.continuous
                            && ask <= stock.max_buy_price
                            && (!patient || ask.cents() <= reference().saturating_add(1)) =>
                    {
                        wait_cost::buy_probability(
                            base,
                            strategy.chase_prob,
                            signed_imbalance,
                            ask.cents() - bid.cents(),
                        )
                    }
                    _ => base,
                }
            };
            if tier < buy_taker_prob {
                stock
                    .best_ask
                    .unwrap_or_else(|| Money::from_cents(last.saturating_add(1)))
                    .min(stock.max_buy_price)
                    .max(Money::from_cents(1))
            } else {
                let anchor = stock.best_bid.map_or(last, |b| b.cents());
                let ticks = if tier < 0.90 {
                    (spread_u * (near_span + 2.0 * fear)).floor() as i64
                } else {
                    far_ticks(anchor - stock.effective_lower_limit().cents())
                };
                // 不抬高个人最高买价。价格笼子只约束买入上限，卖出下限不约束买入。
                let price =
                    Money::from_cents(anchor.saturating_sub(ticks)).min(stock.max_buy_price);
                if price < stock.effective_lower_limit()
                    || stock.best_ask.is_some_and(|ask| price >= ask)
                {
                    return None;
                }
                price
            }
        } else {
            let sealed_up =
                stock.best_ask.is_none() && stock.best_bid == Some(stock.daily_upper_limit);
            let sell_taker_prob = if sealed_up {
                (0.18 * (1.0 - 0.80 * stock.effective_limit_seal_ratio().sqrt())).clamp(0.02, 0.18)
            } else {
                (0.28 + 0.38 * fear + 0.30 * greed).clamp(0.15, 0.72)
            };
            if tier < sell_taker_prob {
                if ctx.bid_depth_shares == 0 {
                    let ticks = 1 + (spread_u * 4.0).floor() as i64;
                    Money::from_cents(last.saturating_add(ticks))
                        .clamp(stock.min_sell_price, stock.daily_upper_limit)
                        .max(Money::from_cents(1))
                } else {
                    stock
                        .best_bid
                        .unwrap_or_else(|| Money::from_cents(last.saturating_sub(1)))
                        .clamp(stock.min_sell_price, stock.daily_upper_limit)
                        .max(Money::from_cents(1))
                }
            } else {
                let anchor = stock.best_ask.map_or(last, |a| a.cents());
                let ticks = if tier < 0.90 {
                    (spread_u * near_span).floor() as i64
                } else {
                    far_ticks(stock.daily_upper_limit.cents() - anchor)
                };
                // 不压低个人最低卖价，也不让单边盘口中的旧成交价把等待变为主动成交。
                let price =
                    Money::from_cents(anchor.saturating_add(ticks)).max(stock.min_sell_price);
                if price > stock.daily_upper_limit || stock.best_bid.is_some_and(|bid| price <= bid)
                {
                    return None;
                }
                price
            }
        };
        // 连续竞价的耐心调仓即使选中主动成交，也只愿在个人参考价上让一分。
        // 在此收紧限价不会把被动单改成主动单。无合法交集时保留筹码或现金。
        if patient && ctx.continuous {
            let reference = reference();
            if decision.desired_delta_shares > 0 {
                let ceiling = Money::from_cents(reference.saturating_add(1));
                if ceiling < stock.effective_lower_limit() {
                    return None;
                }
                quote.min(ceiling)
            } else {
                let mut floor = Money::from_cents(reference.saturating_sub(1));
                if matches!(
                    decision.reason,
                    DecisionReason::TakeProfit | DecisionReason::BreakEvenRelief
                ) {
                    if let Some(cost) = own.positions.get(code).and_then(|pos| pos.cost_price) {
                        floor = floor.max(cost);
                    }
                }
                if floor > stock.daily_upper_limit {
                    return None;
                }
                quote.max(floor)
            }
        } else {
            quote
        }
    } else if is_urgent_sell {
        stock
            .best_bid
            .unwrap_or_else(|| Money::from_cents(stock.last_price.cents() - 1))
            .max(stock.min_sell_price)
    } else if is_momentum_buy {
        stock
            .best_ask
            .unwrap_or_else(|| Money::from_cents(stock.last_price.cents().saturating_add(1)))
            .min(stock.max_buy_price)
    } else {
        let reference = personal_reference(strategy, stock);
        let concession = i64::from(!patient);
        if decision.desired_delta_shares > 0 {
            let candidate = Money::from_cents(reference + concession);
            // 耐心收集筹码时优先贴买一或个人参考价的较低者排队等待，避免主动推高股价。
            if patient {
                stock
                    .best_bid
                    .map_or(candidate, |bid| candidate.min(bid))
                    .max(Money::from_cents(1))
                    .min(stock.max_buy_price)
            } else {
                candidate.min(stock.max_buy_price)
            }
        } else {
            let candidate = Money::from_cents(reference - concession);
            // 耐心派发/止盈时优先贴卖一或个人参考价的较高者排队出货，避免主动砸低股价。
            if patient {
                stock
                    .best_ask
                    .map_or(candidate, |ask| candidate.max(ask))
                    .min(stock.daily_upper_limit)
                    .max(stock.min_sell_price)
            } else {
                candidate.max(stock.min_sell_price)
            }
        }
    };
    Some(RetailPriceChoice {
        limit,
        patient,
        is_urgent_sell,
        is_momentum_buy,
    })
}

/// 仅在连续竞价复核已挂出的订单。使用个人限价和真实对手盘，不要求再有一笔可用资产。
pub(crate) fn retail_wants_immediate_trade(
    strategy: &StrategyData,
    decision: &PositionDecision,
    market: &MarketView,
    own: &SelfView,
    quote_ctx: Option<RetailQuoteContext>,
) -> bool {
    let Some(code) = decision.code else {
        return false;
    };
    let stock = &market.stocks[&code];
    let Some(choice) = retail_price_choice(strategy, decision, stock, own, None, quote_ctx) else {
        return false;
    };
    if decision.desired_delta_shares > 0 {
        stock.best_ask.is_some_and(|ask| choice.limit >= ask)
    } else {
        stock.best_bid.is_some_and(|bid| choice.limit <= bid)
    }
}

pub(crate) fn retail_position_decision_to_intents_with_context(
    strategy: &StrategyData,
    decision: &PositionDecision,
    market: &MarketView,
    own: &SelfView,
    config: &GameConfig,
    opening: Option<OpeningEstimate>,
    quote_ctx: Option<RetailQuoteContext>,
) -> Vec<Intent> {
    let Some(code) = decision.code.as_ref() else {
        return Vec::new();
    };
    let Some(stock) = market.stocks.get(code) else {
        panic!(
            "position decision references unknown market stock {}",
            code.0
        );
    };
    let Some(RetailPriceChoice {
        limit,
        patient,
        is_urgent_sell,
        is_momentum_buy,
    }) = retail_price_choice(strategy, decision, stock, own, opening, quote_ctx)
    else {
        return Vec::new();
    };
    let order_size_mean = u64::from(strategy.order_size_mean);
    let lot = u64::from(config.lot_size);
    if decision.executable_delta_shares > 0 {
        let total_desired = decision.executable_delta_shares as u64;
        // 收集筹码拆成 1/4 小单慢慢买；追涨突破脉冲放宽至 2 倍基准规模；开盘集合竞价沿用个人规模。
        let slice_cap = if opening.is_some() {
            order_size_mean
        } else if patient {
            super::sizing::a_share_scaled_buy_qty(order_size_mean, 1, 4, config.lot_size)
                .unwrap_or(order_size_mean)
        } else if is_momentum_buy {
            super::sizing::a_share_scaled_buy_qty(order_size_mean, 2, 1, config.lot_size)
                .unwrap_or(order_size_mean)
        } else {
            order_size_mean
        };
        let desired = total_desired.min(slice_cap);
        let Some(qty) = affordable_buy_qty(desired, limit, own.cash, config) else {
            return Vec::new();
        };
        let mut intents = vec![Intent::PlaceLimit {
            code: *code,
            side: Side::Buy,
            price: LimitPrice::Fixed(limit),
            qty,
        }];
        // 连续竞价追涨突破且仍有剩余目标仓位时，在脉冲价下方垫一笔小买单托盘，防止空簿快速回落。
        let remaining_target = total_desired.saturating_sub(qty);
        if opening.is_none() && is_momentum_buy && remaining_target >= lot {
            let remaining_cash =
                super::sizing::remaining_cash_after_buy(own.cash, limit, qty, config);
            // 买入垫单受跌停价约束。若主单已在跌停价，板内没有更低的可挂价。
            let cushion_price = Money::from_cents(limit.cents().saturating_sub(2))
                .max(stock.best_bid.unwrap_or(Money::from_cents(1)))
                .min(Money::from_cents(limit.cents().saturating_sub(1)))
                .max(stock.effective_lower_limit());
            if cushion_price < limit {
                if let Some(cushion_cap) = super::sizing::a_share_scaled_buy_qty(
                    order_size_mean,
                    1,
                    2,
                    config.lot_size,
                ) {
                    let cushion_desired = remaining_target.min(cushion_cap);
                    if let Some(cushion_qty) =
                        affordable_buy_qty(cushion_desired, cushion_price, remaining_cash, config)
                    {
                        intents.push(Intent::PlaceLimit {
                            code: *code,
                            side: Side::Buy,
                            price: LimitPrice::Fixed(cushion_price),
                            qty: cushion_qty,
                        });
                    }
                }
            }
        }
        return intents;
    }
    if decision.executable_delta_shares < 0 {
        let total_desired = decision.executable_delta_shares.unsigned_abs();
        // 耐心派发拆成 1/4 小单慢慢出货；当存在盘口深度上下文时，大资金卖出严格受盘口买方深度约束，
        // 拆成连续小单温和出货，避免单笔大单猛砸造成股价大幅脉冲；开盘集合竞价沿用个人规模。
        let mut slice_cap = if opening.is_some() {
            order_size_mean
        } else if patient {
            super::sizing::a_share_scaled_buy_qty(order_size_mean, 1, 4, config.lot_size)
                .unwrap_or(order_size_mean)
        } else if is_urgent_sell && quote_ctx.is_none() {
            super::sizing::a_share_scaled_buy_qty(order_size_mean, 2, 1, config.lot_size)
                .unwrap_or(order_size_mean)
        } else if quote_ctx.is_some() {
            super::sizing::a_share_scaled_buy_qty(order_size_mean, 1, 2, config.lot_size)
                .unwrap_or(order_size_mean)
        } else {
            order_size_mean
        };
        if let Some(ctx) = quote_ctx {
            if opening.is_none() {
                // 单笔出货不超过买方前五档总挂单量的 12.5%（买盘为空时收缩为 1 手），拆成连续小单防止砸穿盘口。
                let depth_cap = if ctx.bid_depth_shares > 0 {
                    (ctx.bid_depth_shares / 8).max(lot)
                } else {
                    lot
                };
                slice_cap = slice_cap.min(depth_cap);
            }
        }
        let desired = total_desired.min(slice_cap);
        let sellable = own
            .positions
            .get(code)
            .map_or(0, |value| value.sellable_qty);
        let primary_qty = if sellable > desired && desired >= lot {
            let lots_only = desired - desired % lot;
            (lots_only > 0).then_some(lots_only)
        } else {
            a_share_sell_qty(desired, sellable)
        };
        let Some(qty) = primary_qty else {
            return Vec::new();
        };
        let mut intents = vec![Intent::PlaceLimit {
            code: *code,
            side: Side::Sell,
            price: LimitPrice::Fixed(limit),
            qty,
        }];
        // 连续竞价（仅在无分层上下文的旧路径下）急迫砸盘时挂压单；真实盘口分层模式下不再额外叠加压单，
        // 避免数百散户同时触发止损时在跌停+1分堆出万手封单铁墙。
        let remaining_target = total_desired.saturating_sub(qty);
        let remaining_sellable = sellable.saturating_sub(qty);
        if opening.is_none()
            && quote_ctx.is_none()
            && is_urgent_sell
            && remaining_target > 0
            && remaining_sellable > 0
        {
            let cap_price = Money::from_cents(limit.cents().saturating_add(2))
                .min(stock.best_ask.unwrap_or(stock.daily_upper_limit))
                .min(stock.daily_upper_limit)
                .max(Money::from_cents(limit.cents().saturating_add(1)))
                .max(stock.min_sell_price);
            if cap_price > limit && cap_price <= stock.daily_upper_limit {
                if let Some(cap_limit) = super::sizing::a_share_scaled_buy_qty(
                    order_size_mean,
                    1,
                    2,
                    config.lot_size,
                ) {
                    let cap_desired = remaining_target.min(cap_limit);
                    if let Some(cap_qty) = a_share_sell_qty(cap_desired, remaining_sellable) {
                        intents.push(Intent::PlaceLimit {
                            code: *code,
                            side: Side::Sell,
                            price: LimitPrice::Fixed(cap_price),
                            qty: cap_qty,
                        });
                    }
                }
            }
        }
        return intents;
    }
    Vec::new()
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    #[test]
    fn strategy_data_projects_all_individual_retail_parameters() {
        let mut strategy = ZiNoiseStrategy::new(0.27, 300, 0.61).unwrap();
        strategy.retail_style = RetailStyle::DipBuyer;
        strategy.dip_threshold = 0.037;
        strategy.stop_loss_threshold = 0.094;
        strategy.take_profit_threshold = 0.123;
        strategy.volume_confirmation = 0.91;
        strategy.position_step_bp = 1387;
        strategy.base_observation_probability = 0.043;
        strategy.validate_state().unwrap();

        let data = strategy.strategy_data();

        assert_eq!(data.kind, crate::account::AccountKind::Retail);
        assert_eq!(data.order_size_mean, 300);
        assert_eq!(data.position_step_bp, 1387);
        for (actual, expected) in [
            (data.arrival_rate, 0.27_f64),
            (data.chase_prob, 0.61),
            (data.dip_threshold, 0.037),
            (data.stop_loss_threshold, 0.094),
            (data.take_profit_threshold, 0.123),
            (data.volume_confirmation, 0.91),
            (data.base_observation_probability, 0.043),
        ] {
            assert_eq!(actual.to_bits(), expected.to_bits());
        }
        assert_eq!(
            strategy.profile(),
            StrategyProfile::Retail(RetailStyle::DipBuyer)
        );
    }
}

#[cfg(test)]
#[test]
fn retail_orders_distinguish_waiting_from_urgent_sales_with_and_without_quotes() {
    use crate::behavior::{DecisionReason, PositionAction};
    let code = StockId(0);
    let last = Money::from_cents(1000);
    let mut market = MarketView {
        tick: 0,
        market_minute: 0,
        stocks: [(
            code,
            StockView {
                last_price: last,
                best_bid: None,
                best_ask: None,
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![],
                recent_market_minute_prices: vec![],
                relative_volume: 0.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(101_000),
        positions: [(
            code,
            PositionView {
                qty: 100,
                sellable_qty: 100,
                cost_price: Some(last),
            },
        )]
        .into(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 100, 0.4);
    for (action, reason, delta, expected) in [
        (
            PositionAction::Add,
            DecisionReason::PersonalAnalysis,
            100,
            LimitPrice::Fixed(last),
        ),
        (
            PositionAction::Reduce,
            DecisionReason::TakeProfit,
            -100,
            LimitPrice::Fixed(last),
        ),
        (
            PositionAction::Exit,
            DecisionReason::PositionRisk,
            -100,
            LimitPrice::Fixed(Money::from_cents(999)),
        ),
    ] {
        let decision = PositionDecision {
            code: Some(code),
            action,
            reason,
            target_position_fraction: 0.0,
            desired_delta_shares: delta,
            executable_delta_shares: delta,
        };
        let orders =
            retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
        assert!(
            matches!(orders.as_slice(), [Intent::PlaceLimit { price, qty: 100, .. }] if *price == expected),
            "{orders:?}"
        );
    }

    let stock = market.stocks.get_mut(&code).unwrap();
    stock
        .recent_market_minute_prices
        .push(Money::from_cents(1050));
    stock.best_bid = Some(Money::from_cents(990));
    stock.best_ask = Some(Money::from_cents(1002));
    for (action, reason, delta, expected) in [
        (
            PositionAction::Exit,
            DecisionReason::PositionRisk,
            -100,
            990,
        ),
        (
            PositionAction::Reduce,
            DecisionReason::AccountDrawdown,
            -100,
            990,
        ),
        (PositionAction::Add, DecisionReason::Momentum, 100, 1002),
        (PositionAction::Reduce, DecisionReason::Momentum, -100, 990),
        (
            PositionAction::Reduce,
            DecisionReason::TakeProfit,
            -100,
            1030,
        ),
    ] {
        let decision = PositionDecision {
            code: Some(code),
            action,
            reason,
            target_position_fraction: 0.0,
            desired_delta_shares: delta,
            executable_delta_shares: delta,
        };
        let orders =
            retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
        assert!(
            matches!(orders.as_slice(), [Intent::PlaceLimit { price: LimitPrice::Fixed(price), .. }] if price.cents() == expected),
            "{reason:?} {orders:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn retail_patient_accumulation_uses_small_slices_and_joins_bid() {
    use crate::behavior::{DecisionReason, PositionAction};
    let code = StockId(0);
    let market = MarketView {
        tick: 5,
        market_minute: 2,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(995)),
                best_ask: Some(Money::from_cents(1005)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(5_000_000),
        positions: BTreeMap::new(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 800, 0.4);
    for reason in [DecisionReason::PersonalAnalysis, DecisionReason::Pullback] {
        let decision = PositionDecision {
            code: Some(code),
            action: PositionAction::Add,
            reason,
            target_position_fraction: 0.4,
            desired_delta_shares: 1_200,
            executable_delta_shares: 1_200,
        };
        let orders =
            retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
        assert!(
            matches!(
                orders.as_slice(),
                [Intent::PlaceLimit {
                    side: Side::Buy,
                    price: LimitPrice::Fixed(price),
                    qty: 200,
                    ..
                }] if price.cents() == 995
            ),
            "散户耐心收集筹码（{reason:?}）应拆小单（800/4=200）并贴买一（995）等待：{orders:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn retail_momentum_breakout_pulses_larger_and_pads_cushion_bid() {
    use crate::behavior::{DecisionReason, PositionAction};
    let code = StockId(0);
    let market = MarketView {
        tick: 5,
        market_minute: 2,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(998)),
                best_ask: Some(Money::from_cents(1005)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.5,
                order_book_imbalance: 0.2,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(5_000_000),
        positions: BTreeMap::new(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 400, 0.8);
    let decision = PositionDecision {
        code: Some(code),
        action: PositionAction::Add,
        reason: DecisionReason::RangeBreakout,
        target_position_fraction: 0.5,
        desired_delta_shares: 2_000,
        executable_delta_shares: 2_000,
    };
    let orders =
        retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
    assert_eq!(
        orders.len(),
        2,
        "散户大目标追势突破应发主脉冲买单 + 下方垫单：{orders:?}"
    );
    match (&orders[0], &orders[1]) {
        (
            Intent::PlaceLimit {
                side: Side::Buy,
                price: LimitPrice::Fixed(pulse_price),
                qty: pulse_qty,
                ..
            },
            Intent::PlaceLimit {
                side: Side::Buy,
                price: LimitPrice::Fixed(cushion_price),
                qty: cushion_qty,
                ..
            },
        ) => {
            assert_eq!(pulse_price.cents(), 1005, "主单吃卖一");
            assert_eq!(*pulse_qty, 800, "追势脉冲主单应放大至 2 倍基准规模");
            assert!(
                cushion_price.cents() < pulse_price.cents() && cushion_price.cents() >= 998,
                "垫单应挂在脉冲价下方且不低于原买一：{cushion_price:?}"
            );
            assert_eq!(*cushion_qty, 200, "垫单应为整手小单托底");
        }
        _ => panic!("预期主脉冲限价买单 + 下方垫单：{orders:?}"),
    }
}

#[cfg(test)]
#[test]
fn retail_patient_distribution_uses_small_slices_and_joins_ask() {
    use crate::behavior::{DecisionReason, PositionAction};
    let code = StockId(0);
    let market = MarketView {
        tick: 5,
        market_minute: 2,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(995)),
                best_ask: Some(Money::from_cents(1005)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(1_000_000),
        positions: [(
            code,
            PositionView {
                qty: 2_000,
                sellable_qty: 2_000,
                cost_price: Some(Money::from_cents(900)),
            },
        )]
        .into(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 800, 0.4);
    for reason in [DecisionReason::TakeProfit, DecisionReason::PersonalAnalysis] {
        let decision = PositionDecision {
            code: Some(code),
            action: PositionAction::Reduce,
            reason,
            target_position_fraction: 0.1,
            desired_delta_shares: -1_200,
            executable_delta_shares: -1_200,
        };
        let orders =
            retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
        assert!(
            matches!(
                orders.as_slice(),
                [Intent::PlaceLimit {
                    side: Side::Sell,
                    price: LimitPrice::Fixed(price),
                    qty: 200,
                    ..
                }] if price.cents() == 1005
            ),
            "散户耐心派发（{reason:?}）应拆小单（800/4=200）并贴卖一（1005）出货：{orders:?}"
        );
    }
}

#[cfg(test)]
#[test]
fn retail_urgent_dump_pulses_larger_and_places_overhead_cap_ask() {
    use crate::behavior::{DecisionReason, PositionAction};
    let code = StockId(0);
    let market = MarketView {
        tick: 5,
        market_minute: 2,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(995)),
                best_ask: Some(Money::from_cents(1002)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.5,
                order_book_imbalance: -0.2,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(1_000_000),
        positions: [(
            code,
            PositionView {
                qty: 2_000,
                sellable_qty: 2_000,
                cost_price: Some(Money::from_cents(1100)),
            },
        )]
        .into(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 400, 0.8);
    let decision = PositionDecision {
        code: Some(code),
        action: PositionAction::Exit,
        reason: DecisionReason::PositionRisk,
        target_position_fraction: 0.0,
        desired_delta_shares: -2_000,
        executable_delta_shares: -2_000,
    };
    let orders =
        retail_position_decision_to_intents(&data, &decision, &market, &own, &config, None);
    assert_eq!(
        orders.len(),
        2,
        "散户大目标急迫砸盘应发主砸盘卖单 + 上方压单：{orders:?}"
    );
    match (&orders[0], &orders[1]) {
        (
            Intent::PlaceLimit {
                side: Side::Sell,
                price: LimitPrice::Fixed(dump_price),
                qty: dump_qty,
                ..
            },
            Intent::PlaceLimit {
                side: Side::Sell,
                price: LimitPrice::Fixed(cap_price),
                qty: cap_qty,
                ..
            },
        ) => {
            assert_eq!(dump_price.cents(), 995, "主单砸买一");
            assert_eq!(*dump_qty, 800, "急迫砸盘主单应放大至 2 倍基准规模");
            assert!(
                cap_price.cents() > dump_price.cents() && cap_price.cents() <= 1002,
                "压单应挂在砸盘价上方且不高于原卖一：{cap_price:?}"
            );
            assert_eq!(*cap_qty, 200, "压单应为整手小单盖盘");
        }
        _ => panic!("预期主砸盘限价卖单 + 上方压单：{orders:?}"),
    }
}

#[cfg(test)]
#[test]
fn retail_layered_quotes_fill_sell5_and_cover_full_limit_range() {
    use crate::behavior::{DecisionReason, PositionAction};
    use std::collections::BTreeSet;

    let code = StockId(0);
    let market = MarketView {
        tick: 100,
        market_minute: 35,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(999)),
                best_ask: Some(Money::from_cents(1000)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(100_000_000),
        positions: [(
            code,
            PositionView {
                qty: 20_000,
                sellable_qty: 20_000,
                cost_price: Some(Money::from_cents(1000)),
            },
        )]
        .into(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 2_000, 0.4);

    let mut sell_prices = BTreeSet::new();
    let mut buy_prices = BTreeSet::new();
    let mut active_cross_buys = 0usize;
    let mut active_cross_sells = 0usize;

    for seed in 1_u64..=300 {
        let ctx = RetailQuoteContext {
            pre_trade_reference: None,
            continuous: true,
            dispersion_seed: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15),
            bid_depth_shares: 100_000,
        };
        let sell_decision = PositionDecision {
            code: Some(code),
            action: PositionAction::Reduce,
            reason: DecisionReason::PersonalAnalysis,
            target_position_fraction: 0.0,
            desired_delta_shares: -1_000,
            executable_delta_shares: -1_000,
        };
        for intent in retail_position_decision_to_intents_with_context(
            &data,
            &sell_decision,
            &market,
            &own,
            &config,
            None,
            Some(ctx),
        ) {
            if let Intent::PlaceLimit {
                side: Side::Sell,
                price: LimitPrice::Fixed(p),
                ..
            } = intent
            {
                if p.cents() <= 999 {
                    active_cross_sells += 1;
                } else {
                    sell_prices.insert(p.cents());
                }
            }
        }

        let buy_decision = PositionDecision {
            code: Some(code),
            action: PositionAction::Add,
            reason: DecisionReason::PersonalAnalysis,
            target_position_fraction: 0.5,
            desired_delta_shares: 1_000,
            executable_delta_shares: 1_000,
        };
        for intent in retail_position_decision_to_intents_with_context(
            &data,
            &buy_decision,
            &market,
            &own,
            &config,
            None,
            Some(ctx),
        ) {
            if let Intent::PlaceLimit {
                side: Side::Buy,
                price: LimitPrice::Fixed(p),
                ..
            } = intent
            {
                if p.cents() >= 1000 {
                    active_cross_buys += 1;
                } else {
                    buy_prices.insert(p.cents());
                }
            }
        }
    }

    assert!(
        sell_prices.len() >= 15,
        "卖盘应饱满覆盖卖1~卖5及更深价位，实际档位数={}",
        sell_prices.len()
    );
    assert!(
        *sell_prices.last().unwrap() >= 1085,
        "卖盘心理挂单应延伸接近 +10% 涨停(1100)，实际最高={:?}",
        sell_prices.last()
    );
    assert!(
        buy_prices.len() >= 15,
        "买盘应饱满覆盖买1~买5及更深价位，实际档位数={}",
        buy_prices.len()
    );
    assert!(
        *buy_prices.first().unwrap() <= 915,
        "买盘心理挂单应延伸接近 -10% 跌停(900)，实际最低={:?}",
        buy_prices.first()
    );
    assert!(
        active_cross_buys >= 50 && active_cross_sells >= 50,
        "应有足够比例的主动跨价差成交打破 1 分钱死锁：buys={active_cross_buys}, sells={active_cross_sells}"
    );
}

#[cfg(test)]
#[test]
fn retail_large_sell_is_capped_by_orderbook_bid_depth() {
    use crate::behavior::{DecisionReason, PositionAction};

    let code = StockId(0);
    let market = MarketView {
        tick: 100,
        market_minute: 35,
        stocks: [(
            code,
            StockView {
                last_price: Money::from_cents(1000),
                best_bid: Some(Money::from_cents(999)),
                best_ask: Some(Money::from_cents(1000)),
                min_sell_price: Money::from_cents(900),
                max_buy_price: Money::from_cents(1100),
                daily_upper_limit: Money::from_cents(1100),
                daily_lower_limit: crate::Money::ZERO,
                recent_prices: vec![Money::from_cents(1000)],
                recent_market_minute_prices: vec![Money::from_cents(1000)],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: 0.0,
            },
        )]
        .into(),
    };
    let own = SelfView {
        cash: Money::from_cents(100_000),
        positions: [(
            code,
            PositionView {
                qty: 50_000,
                sellable_qty: 50_000,
                cost_price: Some(Money::from_cents(1000)),
            },
        )]
        .into(),
    };
    let config = GameConfig::proposed_defaults();
    let data = StrategyData::retail(1.0, 5_000, 0.4);
    let decision = PositionDecision {
        code: Some(code),
        action: PositionAction::Exit,
        reason: DecisionReason::PositionRisk,
        target_position_fraction: 0.0,
        desired_delta_shares: -10_000,
        executable_delta_shares: -10_000,
    };
    let ctx = RetailQuoteContext {
        pre_trade_reference: None,
        continuous: true,
        dispersion_seed: 42,
        bid_depth_shares: 1_000,
    };
    let orders = retail_position_decision_to_intents_with_context(
        &data,
        &decision,
        &market,
        &own,
        &config,
        None,
        Some(ctx),
    );
    assert!(!orders.is_empty());
    if let Intent::PlaceLimit { qty, .. } = orders[0] {
        assert!(
            qty <= 200,
            "买方前五档深度仅 1000 股时，单笔卖出必须拆为 <= 200 股的连续小单，实际={qty}"
        );
    } else {
        panic!("expected PlaceLimit");
    }
}

#[cfg(test)]
mod passive_quote_tests {
    use super::*;
    use crate::behavior::{DecisionReason, PositionAction};

    fn quote(
        side: Side,
        bid: Option<i64>,
        ask: Option<i64>,
        last: i64,
        seal: f64,
        seed: u64,
    ) -> Option<i64> {
        quote_with(side, bid, ask, last, seal, seed, |_, _, _| {})
    }

    fn quote_with(
        side: Side,
        bid: Option<i64>,
        ask: Option<i64>,
        last: i64,
        seal: f64,
        seed: u64,
        adjust: impl FnOnce(&mut StrategyData, &mut StockView, &mut PositionDecision),
    ) -> Option<i64> {
        quote_with_reference(side, bid, ask, last, seal, seed, None, adjust)
    }

    #[allow(clippy::too_many_arguments)]
    fn quote_with_reference(
        side: Side,
        bid: Option<i64>,
        ask: Option<i64>,
        last: i64,
        seal: f64,
        seed: u64,
        reference: Option<i64>,
        adjust: impl FnOnce(&mut StrategyData, &mut StockView, &mut PositionDecision),
    ) -> Option<i64> {
        let code = StockId(0);
        let stock = StockView {
            best_bid: bid.map(Money::from_cents),
            best_ask: ask.map(Money::from_cents),
            last_price: Money::from_cents(last),
            min_sell_price: Money::from_cents(900),
            max_buy_price: Money::from_cents(1100),
            daily_lower_limit: Money::from_cents(900),
            daily_upper_limit: Money::from_cents(1100),
            recent_prices: vec![],
            recent_market_minute_prices: vec![],
            relative_volume: 1.0,
            order_book_imbalance: 0.0,
            limit_seal_ratio: seal,
        };
        let own = SelfView {
            cash: Money::from_cents(100_000_000),
            positions: [(
                code,
                PositionView {
                    qty: 1_000,
                    sellable_qty: 1_000,
                    cost_price: Some(Money::from_cents(1000)),
                },
            )]
            .into(),
        };
        let (action, delta) = match side {
            Side::Buy => (PositionAction::Add, 100),
            Side::Sell => (PositionAction::Reduce, -100),
        };
        let mut decision = PositionDecision {
            code: Some(code),
            action,
            reason: DecisionReason::PersonalAnalysis,
            target_position_fraction: 0.5,
            desired_delta_shares: delta,
            executable_delta_shares: delta,
        };
        let mut data = StrategyData::retail(1.0, 2_000, 0.4);
        let mut stock = stock;
        adjust(&mut data, &mut stock, &mut decision);
        let market = MarketView {
            tick: 100,
            market_minute: 35,
            stocks: [(code, stock)].into(),
        };
        let intents = retail_position_decision_to_intents_with_context(
            &data,
            &decision,
            &market,
            &own,
            &GameConfig::proposed_defaults(),
            None,
            Some(RetailQuoteContext {
                pre_trade_reference: reference.map(Money::from_cents),
                continuous: true,
                dispersion_seed: seed,
                bid_depth_shares: if bid.is_some() { 100_000 } else { 0 },
            }),
        );
        match intents.as_slice() {
            [] => None,
            [Intent::PlaceLimit {
                side: actual,
                price: LimitPrice::Fixed(price),
                qty: 100,
                ..
            }] if *actual == side => Some(price.cents()),
            _ => panic!("预期不申报或仅有一手同向限价单，实际为 {intents:?}"),
        }
    }

    #[test]
    fn before_first_fill_analysis_retains_personal_disagreement_without_forcing_a_trade() {
        let quote = |side, reference, seed, reason| {
            quote_with_reference(
                side,
                Some(996),
                Some(1004),
                1000,
                0.,
                seed,
                reference,
                |_, _, decision| decision.reason = reason,
            )
        };
        use DecisionReason::PersonalAnalysis;
        assert_eq!(
            quote(Side::Buy, Some(1003), 48, PersonalAnalysis),
            Some(1004)
        );
        assert_eq!(
            quote(Side::Sell, Some(997), 48, PersonalAnalysis),
            Some(996)
        );
        assert_eq!(quote(Side::Buy, Some(998), 48, PersonalAnalysis), Some(999));
        assert_eq!(
            quote(Side::Sell, Some(1002), 48, PersonalAnalysis),
            Some(1001)
        );
        assert_eq!(quote(Side::Buy, None, 48, PersonalAnalysis), Some(1001));
        assert_eq!(quote(Side::Sell, None, 48, PersonalAnalysis), Some(999));
        assert_eq!(
            quote(Side::Sell, Some(997), 48, DecisionReason::TakeProfit),
            Some(1000)
        );
        assert_eq!(
            quote(Side::Buy, Some(1003), 48, DecisionReason::Pullback),
            Some(1001)
        );
        assert!(quote(Side::Buy, Some(1003), 53, PersonalAnalysis).is_some_and(|p| p < 1004));
    }

    #[test]
    fn buyer_weighs_missed_quote_only_inside_personal_limit() {
        let buys = |ask, chase| {
            (1..=128)
                .filter(|&seed| {
                    quote_with(
                        Side::Buy,
                        Some(999),
                        Some(ask),
                        1000,
                        0.,
                        seed,
                        |data, _, _| data.chase_prob = chase,
                    ) == Some(ask)
                })
                .count()
        };
        assert!(buys(1000, 1.) > buys(1000, 0.));
        assert_eq!(buys(1002, 1.), 0);
    }

    #[test]
    fn patient_taker_waits_at_personal_limit_across_wide_spread() {
        // 48 选择立即成交，但对手报价超出本人的一档让价意愿，只挂限价等待。
        assert_eq!(
            quote(Side::Buy, Some(960), Some(1040), 1000, 0.0, 48),
            Some(1001)
        );
        assert_eq!(
            quote(Side::Sell, Some(960), Some(1040), 1000, 0.0, 48),
            Some(999)
        );
    }

    #[test]
    fn patient_buyer_follows_completed_minute_by_personal_chase_preference() {
        let buy = |chase, seed| {
            quote_with(
                Side::Buy,
                Some(999),
                Some(1001),
                1000,
                0.0,
                seed,
                |data, stock, _| {
                    data.chase_prob = chase;
                    stock
                        .recent_market_minute_prices
                        .push(Money::from_cents(980));
                },
            )
        };
        assert_eq!(buy(0., 48), Some(981));
        assert_eq!(buy(0.5, 48), Some(991));
        assert_eq!(buy(1., 48), Some(1001));
        assert_eq!(buy(0., 53), Some(981));
    }

    #[test]
    fn break_even_protects_own_cost_while_risk_exit_can_sell_below_it() {
        let sell = |reason| {
            quote_with(
                Side::Sell,
                Some(990),
                Some(992),
                991,
                0.,
                48,
                |_, _, decision| decision.reason = reason,
            )
        };
        assert_eq!(sell(DecisionReason::BreakEvenRelief), Some(1000));
        assert_eq!(sell(DecisionReason::TakeProfit), Some(1000));
        assert_eq!(sell(DecisionReason::PositionRisk), Some(990));
    }

    #[test]
    fn momentum_cushion_respects_daily_floor_and_ignores_sell_cage() {
        let code = StockId(0);
        let mut config = GameConfig::proposed_defaults();
        config.price_cage_enabled = true;
        let quotes = |bid: Option<i64>, ask, min_sell, max_buy, seed| {
            let stock = StockView {
                best_bid: bid.map(Money::from_cents),
                best_ask: Some(Money::from_cents(ask)),
                last_price: Money::from_cents(ask),
                min_sell_price: Money::from_cents(min_sell),
                max_buy_price: Money::from_cents(max_buy),
                daily_lower_limit: Money::from_cents(900),
                daily_upper_limit: Money::from_cents(1100),
                recent_prices: vec![],
                recent_market_minute_prices: vec![],
                relative_volume: 1.0,
                order_book_imbalance: 0.0,
                limit_seal_ratio: if bid.is_some() { 0.0 } else { 0.2 },
            };
            let intents = retail_position_decision_to_intents_with_context(
                &StrategyData::retail(1.0, 400, 0.8),
                &PositionDecision {
                    code: Some(code),
                    action: PositionAction::Add,
                    reason: DecisionReason::RangeBreakout,
                    target_position_fraction: 0.5,
                    desired_delta_shares: 2_000,
                    executable_delta_shares: 2_000,
                },
                &MarketView {
                    tick: 100,
                    market_minute: 35,
                    stocks: [(code, stock)].into(),
                },
                &SelfView {
                    cash: Money::from_cents(5_000_000),
                    positions: BTreeMap::new(),
                },
                &config,
                None,
                Some(RetailQuoteContext {
                    pre_trade_reference: None,
                    continuous: true,
                    dispersion_seed: seed,
                    bid_depth_shares: if bid.is_some() { 100_000 } else { 0 },
                }),
            );
            intents
                .into_iter()
                .map(|intent| match intent {
                    Intent::PlaceLimit {
                        side: Side::Buy,
                        price: LimitPrice::Fixed(p),
                        ..
                    } => p.cents(),
                    other => panic!("预期买入限价单，实际为 {other:?}"),
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(quotes(None, 900, 900, 918, 48), [900]);
        assert_eq!(quotes(None, 901, 900, 919, 48), [901, 900]);
        // 被动远端报价低于卖出笼子下限时，不能强行抬高买价。
        let prices = quotes(Some(1000), 1001, 980, 1021, 45);
        assert_eq!(prices.len(), 2);
        assert!(prices[0] < 980 && prices[1] < prices[0] && prices[1] >= 900);
    }

    #[test]
    fn thin_seal_does_not_turn_waiting_into_crossing() {
        // 20 落在常规主动概率与薄封单主动概率之间，53 在本方一档等待，22 和 45 向外分层。
        for strength in [0.0001, 0.1499, 0.15, 0.1501, 1.0] {
            for seed in [20, 53, 22, 45] {
                assert_eq!(
                    quote(Side::Sell, Some(1100), None, 1100, strength, seed),
                    None
                );
                assert_eq!(quote(Side::Buy, None, Some(900), 900, strength, seed), None);
            }
            // 48 明确选择主动成交，即使厚封单仍可成交。
            assert_eq!(
                quote(Side::Sell, Some(1100), None, 1100, strength, 48),
                Some(1100)
            );
            assert_eq!(
                quote(Side::Buy, None, Some(900), 900, strength, 48),
                Some(900)
            );
        }
    }

    #[test]
    fn reopened_book_respects_reservation_and_actual_opposite_quote() {
        // 最新成交价仍在板上，封单已撤走，允许在板价排队，但不替越界心理价让价。
        for bid in [Some(1099), None] {
            assert_eq!(quote(Side::Sell, bid, None, 1100, 0.0, 53), Some(1100));
            assert_eq!(quote(Side::Sell, bid, None, 1100, 0.0, 22), None);
        }
        for ask in [Some(901), None] {
            assert_eq!(quote(Side::Buy, None, ask, 900, 0.0, 53), Some(900));
            assert_eq!(quote(Side::Buy, None, ask, 900, 0.0, 22), None);
        }
        assert_eq!(
            quote(Side::Sell, Some(1099), None, 1100, 0.0, 20),
            Some(1099)
        );
        assert_eq!(quote(Side::Buy, None, Some(901), 900, 0.0, 20), Some(901));
    }

    #[test]
    fn passive_orders_do_not_cross_a_one_sided_book_at_a_stale_last_price() {
        assert_eq!(quote(Side::Sell, Some(1001), None, 1000, 0.0, 53), None);
        assert_eq!(quote(Side::Buy, None, Some(999), 1000, 0.0, 53), None);
    }
}
