//! 可配置的游戏参数集合（GameConfig）—— 纯数据 + 边界校验。
//!
//! 设计见 docs/superpowers/specs/2026-06-29-gameconfig-design.md。
//! 铁律：config 是启动期外部输入，非法 → 显式 `Result` 报错，绝不静默 fallback。

use thiserror::Error;

use crate::money::{Money, MoneyError};
use crate::strategy::StrategyMode;

/// 中国结算 A 股交易过户费：成交金额 0.01‰，买卖双方收取。
pub const A_SHARE_TRANSFER_FEE_RATE: f64 = 0.000_01;

/// 沪深普通 A 股竞价买入申报单位：100 股。
pub const A_SHARE_BOARD_LOT: u32 = 100;

pub(crate) fn fee_delta(
    before: Money,
    after: Money,
    calculate: impl Fn(Money) -> Result<Money, MoneyError>,
) -> Result<Money, MoneyError> {
    let before_fee = if before == Money::ZERO {
        Money::ZERO
    } else {
        calculate(before)?
    };
    calculate(after)?.sub(before_fee)
}

/// 每个测试配置独立的真实费用 helper 探针；clone 共享同一作用域，Rayon 线程也计入。
/// 此字段仅 cfg(test)，不进入配置 serde/TS 契约，不参与业务配置相等比较。
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub(crate) struct FeeHelperProbe(Option<std::sync::Arc<FeeHelperCounts>>);

#[cfg(test)]
#[derive(Debug, Default)]
struct FeeHelperCounts {
    buy_reservation: std::sync::atomic::AtomicUsize,
    nominal: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl PartialEq for FeeHelperProbe {
    fn eq(&self, _other: &Self) -> bool {
        // 探针是观测配置，不是费用输入；不能让 serde 跳过的计数状态改变业务比较。
        true
    }
}

#[cfg(test)]
impl FeeHelperProbe {
    pub(crate) fn scoped() -> Self {
        Self(Some(std::sync::Arc::default()))
    }

    pub(crate) fn reset(&self) {
        if let Some(counts) = &self.0 {
            counts
                .buy_reservation
                .store(0, std::sync::atomic::Ordering::Relaxed);
            counts
                .nominal
                .store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub(crate) fn snapshot(&self) -> (usize, usize) {
        self.0.as_ref().map_or((0, 0), |counts| {
            (
                counts
                    .buy_reservation
                    .load(std::sync::atomic::Ordering::Relaxed),
                counts.nominal.load(std::sync::atomic::Ordering::Relaxed),
            )
        })
    }

    fn record_buy_reservation(&self) {
        if let Some(counts) = &self.0 {
            counts
                .buy_reservation
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub(crate) fn record_nominal(&self) {
        if let Some(counts) = &self.0 {
            counts
                .nominal
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// 买单剩余数量所需现金；策略估算和账户受理共用同一累计费用口径。
pub(crate) fn buy_order_reservation(
    config: &GameConfig,
    limit: Money,
    qty: u64,
    filled_value: Money,
) -> Result<Money, MoneyError> {
    #[cfg(test)]
    config.fee_probe.record_buy_reservation();
    let remaining_gross = limit.mul_shares(qty)?;
    let final_gross = filled_value.add(remaining_gross)?;
    let commission = fee_delta(filled_value, final_gross, |amount| {
        config.commission(amount)
    })?;
    let transfer_fee = fee_delta(filled_value, final_gross, |amount| {
        config.transfer_fee(amount)
    })?;
    remaining_gross.add(commission)?.add(transfer_fee)
}

/// config 校验失败。绝不静默吞掉（铁律二），错误携带字段名 / 实际值 / 原因。
#[derive(Debug, Error)]
pub enum ConfigError {
    /// 比率非有限（NaN/Inf）或为负：commission_rate / stamp_tax_rate。
    #[error("invalid rate field {field:?}: value {rate} ({reason})")]
    InvalidRate {
        field: &'static str,
        rate: f64,
        reason: String,
    },
    /// 涨跌幅非法：<= 0 或 >= 1（无意义）。default_limit / st_limit。
    #[error("invalid limit field {field:?}: value {limit} (must be in (0,1))")]
    InvalidLimit { field: &'static str, limit: f64 },
    /// lot_size 不是沪深普通 A 股的 100 股申报单位。
    #[error("invalid lot_size: {0} (A-share board lot must be 100 shares)")]
    InvalidLotSize(u32),
    /// starting_cash 为负。
    #[error("invalid starting_cash: {0:?} (must be >= 0)")]
    InvalidCash(Money),
    #[error("invalid commission_min: {0:?} (must be >= 0)")]
    InvalidCommissionMinimum(Money),
    #[error("simple_passive_only 仅在 strategy_mode 为 simple 时可启用")]
    PassiveOnlyOutsideSimple,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 可配置的游戏参数集合。纯数据 + 边界校验，可序列化。
///
/// 字段全部 `pub`，供在配置层（如启动期从设置文件构造）直接建立；
/// 构造期调用 [`GameConfig::validate`] 拒绝非法比率、涨跌幅、手数与初始资金。
///
/// 比率字段（`commission_rate` / `stamp_tax_rate` / `default_limit` / `st_limit`）为 `f64`，
/// 仅作为 [`Money::apply_rate`] 的比率入参使用，绝不参与存储为金额；
/// 金额类字段（`commission_min` / `starting_cash`）为定点 [`Money`]，遵循 money 模块铁律。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
pub struct GameConfig {
    /// 成交额佣金率（ref 提议: 0.00025）。
    pub commission_rate: f64,
    /// 佣金下限（ref 提议: 5.00 元 = 500 分）。
    pub commission_min: Money,
    /// 印花税率，仅卖（ref 提议: 0.0005）。
    pub stamp_tax_rate: f64,
    /// 默认涨跌幅（ref 提议: 0.10）。
    pub default_limit: f64,
    /// 主板风险警示股票涨跌幅；2026-07-06 起为 0.10。
    pub st_limit: f64,
    /// 兼容旧存档与独立模拟的价格笼子配置。游戏宿主在新局和读档时统一关闭。
    pub price_cage_enabled: bool,
    /// 一手股数（ref 提议: 100）。
    pub lot_size: u32,
    /// 初始资金（默认 100 亿元 = 1_000_000_000_000 分）。
    pub starting_cash: Money,
    /// 可选：日内 U 型活跃节律（09:30–10:15 开盘活跃、午间平稳、14:25–15:00 尾盘活跃；缺席默认 false）。
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub intraday_u_curve_enabled: bool,
    /// NPC 决策模式。省略时沿用 Real，保持既有配置与存档的字节表示。
    #[serde(default, skip_serializing_if = "StrategyMode::is_real")]
    #[ts(as = "Option<StrategyMode>", optional)]
    pub strategy_mode: StrategyMode,
    /// Simple 是否停用机构主动执行计划。被动阶梯与散户交易仍启用。
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub simple_passive_only: bool,
    #[cfg(test)]
    #[serde(skip)]
    #[ts(skip)]
    pub(crate) fee_probe: FeeHelperProbe,
}

impl GameConfig {
    /// 构造即校验：逐字段校验不变量，任一非法即 `Err`，绝不静默 fallback（铁律二）。
    ///
    /// 强制数学/逻辑底线与 A 股领域基线：比率有限且非负、涨跌幅 `0 < limit < 1`、`lot_size == 100`、
    /// `starting_cash >= 0`。不涉及玩法平衡（见 spec §2 / §5）。
    ///
    /// 字段按结构体声明顺序传入。
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        commission_rate: f64,
        commission_min: Money,
        stamp_tax_rate: f64,
        default_limit: f64,
        st_limit: f64,
        price_cage_enabled: bool,
        lot_size: u32,
        starting_cash: Money,
    ) -> Result<GameConfig, ConfigError> {
        let config = GameConfig {
            commission_rate,
            commission_min,
            stamp_tax_rate,
            default_limit,
            st_limit,
            price_cage_enabled,
            lot_size,
            starting_cash,
            intraday_u_curve_enabled: false,
            strategy_mode: StrategyMode::Real,
            simple_passive_only: false,
            #[cfg(test)]
            fee_probe: FeeHelperProbe::default(),
        };
        config.validate()?;
        Ok(config)
    }

    /// 重新校验一个可能来自 serde 的配置。
    /// 反序列化不会经过 [`Self::new`]，所有外部边界必须调用本方法。
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.simple_passive_only && self.strategy_mode != StrategyMode::Simple {
            return Err(ConfigError::PassiveOnlyOutsideSimple);
        }

        // 比率字段：必须有限（拒绝 NaN / ±Inf）且非负。
        if !self.commission_rate.is_finite() || self.commission_rate < 0.0 {
            return Err(ConfigError::InvalidRate {
                field: "commission_rate",
                rate: self.commission_rate,
                reason: rate_reason(self.commission_rate),
            });
        }
        if !self.stamp_tax_rate.is_finite() || self.stamp_tax_rate < 0.0 {
            return Err(ConfigError::InvalidRate {
                field: "stamp_tax_rate",
                rate: self.stamp_tax_rate,
                reason: rate_reason(self.stamp_tax_rate),
            });
        }

        // 涨跌幅限制：必须严格落在 (0, 1) 内（<=0 无意义、>=1 等同无限制）。
        if !(self.default_limit > 0.0 && self.default_limit < 1.0) {
            return Err(ConfigError::InvalidLimit {
                field: "default_limit",
                limit: self.default_limit,
            });
        }
        if !(self.st_limit > 0.0 && self.st_limit < 1.0) {
            return Err(ConfigError::InvalidLimit {
                field: "st_limit",
                limit: self.st_limit,
            });
        }

        // 当前引擎建模的是沪深普通 A 股；买入申报单位固定为 100 股。
        if self.lot_size != A_SHARE_BOARD_LOT {
            return Err(ConfigError::InvalidLotSize(self.lot_size));
        }

        if self.commission_min.cents() < 0 {
            return Err(ConfigError::InvalidCommissionMinimum(self.commission_min));
        }

        // 初始资金：不可为负（游戏允许 0，但绝不允许负债起步）。
        if self.starting_cash.cents() < 0 {
            return Err(ConfigError::InvalidCash(self.starting_cash));
        }

        Ok(())
    }

    /// 正式 A 股会话默认值。
    ///
    /// 佣金采用本游戏配置；印花税、一手股数和涨跌幅遵循当前沪深 A 股基线。
    /// 自 2026-07-06 起，主板风险警示股票涨跌幅由 5% 调整为 10%。
    /// 仅由此方法集中返回，**不作为硬编码常量散落代码**。
    ///
    /// 提议值本身恒合法（通过 `new()` 的全部校验），故此路径是受控构造、非业务吞错路径。
    /// 用 `expect`（带说明）而非裸 `unwrap`：若 panic，说明提议值与 `new()` 校验不一致，
    /// 即提议值需要重新校验或 `new()` 约束有误——这是开发者应立即修正的 bug（铁律三）。
    pub fn proposed_defaults() -> GameConfig {
        GameConfig::new(
            0.00025,
            Money::from_cents(500),
            0.0005,
            0.10,
            0.10,
            true,
            100,
            Money::from_cents(1_000_000_000_000),
        )
        .expect("proposed defaults are valid；若失败说明提议值需重新校验")
    }

    /// 计算成交额的佣金：按 `commission_rate` 缩放后与 `commission_min` 取 `max`。
    ///
    /// 即 `max(amount.apply_rate(commission_rate), commission_min)`：小额成交额的佣金
    /// 不足下限时，回落到 `commission_min`（参考游戏：佣金 5 元下限，spec §3）。
    ///
    /// 透传 [`Money::apply_rate`] 的 `MoneyError`：正常路径下比率已在 `new()` 校验为
    /// 有限非负，运行期不会触发；类型上仍返回 `Result` 以防配置绕过构造（spec §5）。
    ///
    /// `Money` 已 derive `Ord`，可直接比较取较大者。
    pub fn commission(&self, amount: Money) -> Result<Money, MoneyError> {
        let rated = amount.apply_rate(self.commission_rate)?;
        Ok(if rated >= self.commission_min {
            rated
        } else {
            self.commission_min
        })
    }

    /// 计算成交额的印花税：`amount.apply_rate(self.stamp_tax_rate)`，**无 floor**。
    ///
    /// 与 [`GameConfig::commission`] 的关键差异：印花税**没有下限**（参考游戏：佣金有 5 元
    /// 下限、印花税无下限，spec §3）。故这里直接透传 `apply_rate` 的银行家舍入结果，
    /// 不与任何下限取 `max`——小额成交额的印花税就是其真实比率乘积（可能很小但非 0）。
    ///
    /// 透传 [`Money::apply_rate`] 的 `MoneyError`：正常路径下比率已在 `new()` 校验为
    /// 有限非负，运行期不会触发；类型上仍返回 `Result` 以防配置绕过构造（spec §5）。
    pub fn stamp_tax(&self, amount: Money) -> Result<Money, MoneyError> {
        amount.apply_rate(self.stamp_tax_rate)
    }

    /// A 股交易过户费，买卖双方均按成交金额 0.01‰ 收取。
    pub fn transfer_fee(&self, amount: Money) -> Result<Money, MoneyError> {
        amount.apply_rate(A_SHARE_TRANSFER_FEE_RATE)
    }
}

/// 生成比率字段的失败原因描述：区分非有限与负值，便于错误信息可诊断。
fn rate_reason(rate: f64) -> String {
    if rate.is_nan() {
        "NaN".to_string()
    } else if rate.is_infinite() {
        if rate > 0.0 {
            "+Inf".to_string()
        } else {
            "-Inf".to_string()
        }
    } else {
        "negative".to_string()
    }
}
