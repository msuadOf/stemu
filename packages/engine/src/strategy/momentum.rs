//! 游资 MomentumStrategy。

use super::*;

/// 游资根据完整交易分钟的趋势、量能与盘口，按 HotStyle 顺势或反转交易。
/// 账户接口和 runtime 共享个体参数投影及决策入口。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MomentumStrategy {
    pub(super) style: HotStyle,
    /// 回看完整交易分钟数，≥2。
    #[serde(with = "super::state::js_safe_usize")]
    lookback: usize,
    /// 触发动作的相对变化阈值（绝对值），≥0。
    #[serde(with = "super::state::exact_float")]
    trend_threshold: f64,
    /// 个体每单股数，>0；工厂以配置值为群体中心采样。
    order_size: u32,
    /// 追涨所需的最低相对成交量。
    #[serde(with = "super::state::exact_float")]
    pub(super) volume_confirmation: f64,
    #[serde(with = "super::state::exact_float")]
    pub(super) base_observation_probability: f64,
}

impl MomentumStrategy {
    /// 个体参数全集投影（runtime 决策对等用——D3 台账收口）。
    pub(crate) fn strategy_data(&self) -> StrategyData {
        let mut data = StrategyData::hot(self.lookback, self.trend_threshold, self.order_size);
        data.hot_style = self.style;
        data.volume_confirmation = self.volume_confirmation;
        data.base_observation_probability = self.base_observation_probability;
        data
    }

    pub(super) fn validate_state(&self) -> Result<(), StrategyStateError> {
        Self::new(self.lookback, self.trend_threshold, self.order_size)
            .map_err(|error| StrategyStateError::InvalidParameters(error.to_string()))?;
        if u64::try_from(self.lookback).map_or(true, |value| {
            value > super::state::MAX_JAVASCRIPT_SAFE_INTEGER
        }) {
            return Err(StrategyStateError::InvalidParameters(
                "lookback exceeds the JavaScript safe integer range".to_owned(),
            ));
        }
        if !self.trend_threshold.is_finite()
            || !self.volume_confirmation.is_finite()
            || self.volume_confirmation < 0.0
            || !(0.0..=1.0).contains(&self.base_observation_probability)
        {
            return Err(StrategyStateError::InvalidParameters(
                "invalid momentum risk or observation parameters".to_owned(),
            ));
        }
        Ok(())
    }

    /// 构造并校验参数。lookback<2 / threshold非有限或<0 / order_size=0 → `StrategyError::InvalidParam`（防御式：不静默用默认值）。
    pub fn new(
        lookback: usize,
        trend_threshold: f64,
        order_size: u32,
    ) -> Result<Self, StrategyError> {
        if lookback < 2 {
            return Err(StrategyError::InvalidParam {
                param: "lookback",
                reason: "must be >= 2".to_string(),
            });
        }
        if !trend_threshold.is_finite() || trend_threshold < 0.0 {
            return Err(StrategyError::InvalidParam {
                param: "trend_threshold",
                reason: "must be finite and >= 0".to_string(),
            });
        }
        if order_size == 0 {
            return Err(StrategyError::InvalidParam {
                param: "order_size",
                reason: "must be > 0".to_string(),
            });
        }
        Ok(MomentumStrategy {
            style: HotStyle::Momentum,
            lookback,
            trend_threshold,
            order_size,
            volume_confirmation: 0.60,
            base_observation_probability: 1.0,
        })
    }
}

impl ProductionStrategy for MomentumStrategy {
    fn state(&self) -> Result<StrategyState, StrategyStateError> {
        Ok(StrategyState::Momentum(self.clone()))
    }
}

impl Strategy for MomentumStrategy {
    fn profile(&self) -> StrategyProfile {
        StrategyProfile::Hot(self.style)
    }
    fn strategy_family(&self) -> StrategyFamily {
        StrategyFamily::Momentum
    }

    fn hot_style(&self) -> Option<HotStyle> {
        Some(self.style)
    }

    fn base_observation_probability(&self) -> f64 {
        self.base_observation_probability
    }

    fn decide(
        &mut self,
        market: &MarketView,
        own: &SelfView,
        rng: &mut dyn Rng,
        config: &GameConfig,
    ) -> Vec<Intent> {
        decide_data(&self.strategy_data(), market, own, rng, config)
    }
}
