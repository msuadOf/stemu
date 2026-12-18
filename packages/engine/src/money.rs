//! 定点货币表示：金额与股价统一存「分」(元×100) 的 i64。
//!
//! 定点计算设计见 docs/superpowers/specs/2026-06-29-money-fixed-point-design.md；
//! 当前分字符串传输契约以 docs/decisions/0031-money-decimal-cents-wire.md 为准。
//! 铁律：内部永不存 f64；f64 仅作为 apply_rate 的比率入参，立即银行家舍入回整数分。

use thiserror::Error;

/// money 操作失败。绝不静默吞掉（铁律二）。
/// Money 解析失败原因（数值枚举，ADR 0041）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum ParseFailReason {
    /// 超过 2 位小数。
    TooManyDecimals,
    /// 非数字。
    NotANumber,
    /// 空串。
    Empty,
    /// 多个小数点。
    MultipleDots,
}

/// Money 整数运算位置（数值枚举，ADR 0041）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum MoneyOp {
    PositionQtyAdd,
    T1LockedAdd,
    InvestedCentsAdd,
    RecoveredCentsAdd,
    CashAdd,
    CashSub,
    MulShares,
    ApplyRate,
    Cents,
    PositiveHalfUpBound,
    TradeBatchQtyAdd,
    Other,
}

#[derive(Debug, Error)]
pub enum MoneyError {
    /// 字符串解析失败（数值原因枚举；原输入文本由边界日志保留，ADR 0041）。
    #[error("parse failed: {reason:?}")]
    ParseFailed { reason: ParseFailReason },

    /// 整数运算溢出（i64 分，理论上游戏不会触达，但按防御式原则显式暴露）。
    #[error("overflow in {op:?} near {operand}")]
    Overflow { op: MoneyOp, operand: i64 },

    /// apply_rate 收到非有限比率（NaN / +Inf / -Inf）。
    #[error("invalid rate: {rate}")]
    InvalidRate { rate: f64 },
}

/// 金额/股价的定点表示。内部恒为「分」(元×100) 的 i64，无 f64、无误差。
/// 有符号：盈亏/浮亏可为负。价格 = 每股元值，2 位小数，与资金同尺度。
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default, ts_rs::TS)]
#[ts(type = "string")]
pub struct Money(i64);

impl serde::Serialize for Money {
    fn serialize<Serializer: serde::Serializer>(
        &self,
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> serde::Deserialize<'de> for Money {
    fn deserialize<Deserializer: serde::Deserializer<'de>>(
        deserializer: Deserializer,
    ) -> Result<Self, Deserializer::Error> {
        let text = <String as serde::Deserialize>::deserialize(deserializer)?;
        let digits = text.strip_prefix('-').unwrap_or(&text);
        if digits.is_empty()
            || !digits.bytes().all(|digit| digit.is_ascii_digit())
            || (digits.len() > 1 && digits.starts_with('0'))
            || text == "-0"
        {
            return Err(serde::de::Error::custom(format!(
                "Money must be a canonical decimal integer cents string: {text:?}"
            )));
        }
        text.parse::<i64>().map(Self).map_err(|error| {
            serde::de::Error::custom(format!(
                "Money cents string is outside i64 range: {text:?}: {error}"
            ))
        })
    }
}

pub(crate) mod cents_decimal {
    #[cfg(feature = "simulation-diagnostics")]
    use serde::ser::{SerializeMap, SerializeSeq};

    pub fn serialize<Serializer: serde::Serializer>(
        cents: &i64,
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        serde::Serialize::serialize(&super::Money::from_cents(*cents), serializer)
    }

    pub fn deserialize<'de, Deserializer: serde::Deserializer<'de>>(
        deserializer: Deserializer,
    ) -> Result<i64, Deserializer::Error> {
        <super::Money as serde::Deserialize>::deserialize(deserializer).map(|money| money.cents())
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub fn optional<Serializer: serde::Serializer>(
        cents: &Option<i64>,
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        serde::Serialize::serialize(&cents.map(super::Money::from_cents), serializer)
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub fn list<Serializer: serde::Serializer>(
        cents: &[i64],
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        let mut sequence = serializer.serialize_seq(Some(cents.len()))?;
        for value in cents {
            sequence.serialize_element(&super::Money::from_cents(*value))?;
        }
        sequence.end()
    }

    #[cfg(feature = "simulation-diagnostics")]
    pub fn map<Key: serde::Serialize, Serializer: serde::Serializer>(
        cents: &std::collections::BTreeMap<Key, i64>,
        serializer: Serializer,
    ) -> Result<Serializer::Ok, Serializer::Error> {
        let mut map = serializer.serialize_map(Some(cents.len()))?;
        for (order, value) in cents {
            map.serialize_entry(order, &super::Money::from_cents(*value))?;
        }
        map.end()
    }
}

impl Money {
    /// 零金额。
    pub const ZERO: Money = Money(0);

    /// 规范构造：直接由「分」构造，零舍入。
    pub fn from_cents(cents: i64) -> Money {
        Money(cents)
    }

    /// 只读访问内部「分」值。
    pub fn cents(&self) -> i64 {
        self.0
    }

    /// 定点加法（checked，溢出 → Err）。
    ///
    /// 刻意返回 `Result` 而非实现 `std::ops::Add`：Add 的关联类型无法表达「溢出」，
    /// 实现它要么 panic（违反铁律二）要么静默饱和（同样违反）。故用具名方法 + 显式错误。
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, other: Money) -> Result<Money, MoneyError> {
        self.0
            .checked_add(other.0)
            .map(Money)
            .ok_or(MoneyError::Overflow {
                op: MoneyOp::CashAdd,
                operand: self.0,
            })
    }

    /// 定点减法（checked，溢出 → Err）。理由同 `add`：返回 `Result` 而非 `Sub` trait。
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, other: Money) -> Result<Money, MoneyError> {
        self.0
            .checked_sub(other.0)
            .map(Money)
            .ok_or(MoneyError::Overflow {
                op: MoneyOp::CashSub,
                operand: self.0,
            })
    }

    /// 乘以整数股数（checked，溢出 → Err）。纯整数，无 f64。
    pub fn mul_shares(self, shares: u64) -> Result<Money, MoneyError> {
        let shares_i64 = i64::try_from(shares).map_err(|_| MoneyError::Overflow {
            op: MoneyOp::MulShares,
            operand: self.0,
        })?;
        self.0
            .checked_mul(shares_i64)
            .map(Money)
            .ok_or(MoneyError::Overflow {
                op: MoneyOp::MulShares,
                operand: self.0,
            })
    }

    /// 由「元」字符串解析为分（元×100）。精确到 2 位小数。
    ///
    /// 防御式：超过 2 位小数 / 空串 / 非数字 / 多个小数点 → Err，绝不静默截断。
    pub fn from_yuan_str(s: &str) -> Result<Money, MoneyError> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::Empty,
            });
        }

        // 拆符号
        let (neg, digits) = match trimmed.as_bytes()[0] {
            b'-' => (true, &trimmed[1..]),
            b'+' => (false, &trimmed[1..]),
            _ => (false, trimmed),
        };
        if digits.is_empty() {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::NotANumber,
            });
        }

        // 拆小数点：最多一个
        let (int_part, frac_part) = match digits.split_once('.') {
            Some((i, f)) => {
                if f.contains('.') {
                    return Err(MoneyError::ParseFailed {
                        reason: ParseFailReason::MultipleDots,
                    });
                }
                (i, f)
            }
            None => (digits, ""),
        };

        if int_part.is_empty() && frac_part.is_empty() {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::NotANumber,
            });
        }

        // 小数部分最多 2 位
        if frac_part.len() > 2 {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::TooManyDecimals,
            });
        }

        // 整数部分必须全数字（允许空，如 ".5"）
        if !int_part.is_empty() && !int_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::NotANumber,
            });
        }
        // 小数部分必须全数字
        if !frac_part.is_empty() && !frac_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(MoneyError::ParseFailed {
                reason: ParseFailReason::NotANumber,
            });
        }

        // 拼成「分」：整数部分 ×100 + 小数部分补零到 2 位
        let int_cents: i128 = if int_part.is_empty() {
            0
        } else {
            int_part
                .parse::<i128>()
                .map_err(|_| MoneyError::ParseFailed {
                    reason: ParseFailReason::NotANumber,
                })?
        };
        let frac_padded = match frac_part.len() {
            0 => 0i128,
            1 => {
                frac_part
                    .parse::<i128>()
                    .expect("fraction already validated")
                    * 10
            }
            2 => frac_part
                .parse::<i128>()
                .expect("fraction already validated"),
            _ => unreachable!("guarded above"),
        };

        let absolute_total = int_cents
            .checked_mul(100)
            .and_then(|c| c.checked_add(frac_padded))
            .ok_or(MoneyError::Overflow {
                op: MoneyOp::Other,
                operand: 0,
            })?;
        let signed_total = if neg {
            absolute_total.checked_neg()
        } else {
            Some(absolute_total)
        }
        .ok_or(MoneyError::Overflow {
            op: MoneyOp::Cents,
            operand: 0,
        })?;
        let total = i64::try_from(signed_total).map_err(|_| MoneyError::Overflow {
            op: MoneyOp::Cents,
            operand: 0,
        })?;
        Ok(Money(total))
    }

    /// f64 唯一合法入口：按比率(佣金率/印花税率/涨跌幅 limit)缩放金额，
    /// 银行家舍入(round-half-to-even)到最近整数分。比率必须有限。
    ///
    /// 这是 money 路径里 f64 唯一允许出现处；结果立即落回整数 Money。
    pub fn apply_rate(self, rate: f64) -> Result<Money, MoneyError> {
        if !rate.is_finite() {
            return Err(MoneyError::InvalidRate { rate });
        }
        if rate == 1.0 {
            return Ok(self);
        }
        let scaled = (self.0 as f64) * rate;
        if !scaled.is_finite() || scaled >= i64::MAX as f64 || scaled < i64::MIN as f64 {
            return Err(MoneyError::Overflow {
                op: MoneyOp::ApplyRate,
                operand: self.0,
            });
        }
        Ok(Money(round_half_to_even(scaled)))
    }
}

/// 银行家舍入（round-half-to-even）：0.5 向最近偶数；其余正常四舍五入。
/// 负数对称：-0.5 → 0，-1.5 → -2。
fn round_half_to_even(x: f64) -> i64 {
    // 利用 libc::rint? 不引入依赖。手写：
    // 取 floor 与 0.5 比较
    let floor = x.floor();
    let diff = x - floor;
    match diff {
        d if d < 0.5 => floor as i64,
        d if d > 0.5 => (floor + 1.0) as i64,
        // 恰为 0.5：看 floor 奇偶。floor 为偶 → 取 floor；奇 → 取 floor+1。
        _ => {
            if (floor as i64) % 2 == 0 {
                floor as i64
            } else {
                (floor + 1.0) as i64
            }
        }
    }
}
