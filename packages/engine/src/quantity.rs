//! 64 位数量类型（`Shares`）与共享中文量级格式化（`CompactZhQuantity`，ADR-0049）。
//!
//! 设计原则：
//! - 强类型分离：`Shares(u64)`（股/份，无符号）与 `Money(i64)`（分，有符号）禁止隐式混算；
//! - 统一 64 位宽整数：彻底消除 `u32::MAX`（42.94 亿）天花板，wire 层受 `js_safe_u64::MAX`（9,007 万亿）保护；
//! - 统一中文量级展示：所有金额、股数、份数、手数均通过 [`CompactZhQuantity`] 以定点整数运算格式化为
//!   `万` / `亿` / `万亿`，无浮点误差，供 Web/Tauri 与原生游戏端（`stock_tycoon`）共用。

use crate::money::Money;
use crate::orderbook::js_safe_u64;
use thiserror::Error;

/// A 股标准 1 手 = 100 股/份。
pub const A_SHARE_LOT_SIZE: u64 = 100;

/// 数量运算错误（防御式：显式暴露溢出与非法输入，绝不静默截断）。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum QuantityError {
    #[error("数量加法溢出：{lhs} + {rhs}")]
    AddOverflow { lhs: u64, rhs: u64 },
    #[error("数量减法下溢：{lhs} - {rhs}")]
    SubUnderflow { lhs: u64, rhs: u64 },
    #[error("数量乘法溢出：{lhs} * {rhs}")]
    MulOverflow { lhs: u64, rhs: u64 },
    #[error("数量超出 JS 安全整数上限（{}）：{value}", js_safe_u64::MAX)]
    ExceedsJsSafeMax { value: u64 },
}

/// 64 位无符号股数/份数新类型（ADR-0049）。
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default, ts_rs::TS)]
#[ts(type = "number")]
pub struct Shares(u64);

impl serde::Serialize for Shares {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        js_safe_u64::serialize(&self.0, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Shares {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        js_safe_u64::deserialize(deserializer).map(Self)
    }
}

impl Shares {
    pub const ZERO: Self = Self(0);

    /// 从 `u64` 构造股数并校验不超过 JS 安全整数上限（9,007 万亿股）。
    pub fn new(raw: u64) -> Result<Self, QuantityError> {
        if raw > js_safe_u64::MAX {
            return Err(QuantityError::ExceedsJsSafeMax { value: raw });
        }
        Ok(Self(raw))
    }

    /// 从任意 `u32` 无损构造（所有 `u32` 均严格小于 `js_safe_u64::MAX`）。
    pub const fn from_u32(raw: u32) -> Self {
        Self(raw as u64)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }

    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// 折算为整手数（A 股 1 手 = 100 股，向下取整）。
    pub const fn whole_lots(self) -> u64 {
        self.0 / A_SHARE_LOT_SIZE
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self, QuantityError> {
        let sum = self
            .0
            .checked_add(rhs.0)
            .ok_or(QuantityError::AddOverflow {
                lhs: self.0,
                rhs: rhs.0,
            })?;
        Self::new(sum)
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self, QuantityError> {
        let diff = self
            .0
            .checked_sub(rhs.0)
            .ok_or(QuantityError::SubUnderflow {
                lhs: self.0,
                rhs: rhs.0,
            })?;
        Ok(Self(diff))
    }

    pub fn checked_mul(self, factor: u64) -> Result<Self, QuantityError> {
        let prod = self
            .0
            .checked_mul(factor)
            .ok_or(QuantityError::MulOverflow {
                lhs: self.0,
                rhs: factor,
            })?;
        Self::new(prod)
    }

    /// 按 A 股"手"（100 股 = 1 手）格式化为带中文量级的紧凑文本（如 `18.53万手`、`465手`）。
    pub fn format_zh_lots(self) -> String {
        format_scaled_cents_zh(false, u128::from(self.0), "手", false)
    }
}

impl From<u32> for Shares {
    fn from(value: u32) -> Self {
        Self::from_u32(value)
    }
}

/// 统一中文金融量级格式化 trait（`万` / `亿` / `万亿`，定点整数运算，零浮点误差）。
pub trait CompactZhQuantity {
    /// 按给定单位后缀输出紧凑中文量级字符串（例如 `format_compact_zh("股")` → `"43.90亿股"`）。
    fn format_compact_zh(&self, unit: &str) -> String;
}

impl CompactZhQuantity for u64 {
    fn format_compact_zh(&self, unit: &str) -> String {
        format_unsigned_integer_zh(u128::from(*self), unit)
    }
}

impl CompactZhQuantity for i64 {
    fn format_compact_zh(&self, unit: &str) -> String {
        let negative = *self < 0;
        let abs = self.unsigned_abs();
        let body = format_unsigned_integer_zh(u128::from(abs), unit);
        if negative {
            format!("-{body}")
        } else {
            body
        }
    }
}

impl CompactZhQuantity for Shares {
    fn format_compact_zh(&self, unit: &str) -> String {
        format_unsigned_integer_zh(u128::from(self.0), unit)
    }
}

impl CompactZhQuantity for Money {
    fn format_compact_zh(&self, unit: &str) -> String {
        let cents = self.cents();
        format_scaled_cents_zh(cents < 0, u128::from(cents.unsigned_abs()), unit, true)
    }
}

const WAN: u128 = 10_000;
const YI: u128 = 100_000_000;
const WAN_YI: u128 = 1_000_000_000_000;

/// 将无符号整数按 `<1万` / `万` / `亿` / `万亿` 定点格式化（四舍五入到 2 位小数）。
fn format_unsigned_integer_zh(abs: u128, unit: &str) -> String {
    if abs < WAN {
        return format!("{abs}{unit}");
    }
    let (divisor, scale) = if abs >= WAN_YI {
        (WAN_YI, "万亿")
    } else if abs >= YI {
        (YI, "亿")
    } else {
        (WAN, "万")
    };
    let hundredths = (abs.saturating_mul(100) + divisor / 2) / divisor;
    format!("{}.{:02}{scale}{unit}", hundredths / 100, hundredths % 100)
}

/// 将 1/100 精度的定点值（如分 `cents` 或按 100 股=1 手换算的股数）格式化为中文量级文本。
/// - `always_two_decimals_small`: 为 `true` 时 `<1万` 始终保留 2 位小数（用于金额如 `12.34元`）；
///   为 `false` 时 `<1万` 若为整手则不带 `.00`（如 `465手`），碎手保留 2 位小数（如 `470.13手`）。
fn format_scaled_cents_zh(
    negative: bool,
    abs_hundredths: u128,
    unit: &str,
    always_two_decimals_small: bool,
) -> String {
    let sign = if negative && abs_hundredths > 0 {
        "-"
    } else {
        ""
    };
    let whole = abs_hundredths / 100;
    let frac = abs_hundredths % 100;
    if whole < WAN {
        return if always_two_decimals_small || frac != 0 {
            format!("{sign}{whole}.{frac:02}{unit}")
        } else {
            format!("{sign}{whole}{unit}")
        };
    }
    let (divisor, scale) = if whole >= WAN_YI {
        (WAN_YI, "万亿")
    } else if whole >= YI {
        (YI, "亿")
    } else {
        (WAN, "万")
    };
    // abs_hundredths 已经自带 ×100 精度，直接除以 divisor（半入）即得保留 2 位小数的缩放值。
    let scaled_hundredths = (abs_hundredths + divisor / 2) / divisor;
    format!(
        "{sign}{}.{:02}{scale}{unit}",
        scaled_hundredths / 100,
        scaled_hundredths % 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_supports_values_above_u32_max_and_enforces_js_safe_bound() {
        let s = Shares::new(4_390_000_000).expect("43.90 亿股应合法");
        assert!(s.raw() > u64::from(u32::MAX));
        assert_eq!(s.whole_lots(), 43_900_000);
        assert_eq!(s.format_compact_zh("份"), "43.90亿份");
        assert_eq!(s.format_zh_lots(), "4390.00万手");

        let sum = s.checked_add(Shares::new(100_000_000).unwrap()).unwrap();
        assert_eq!(sum.raw(), 4_490_000_000);
        assert_eq!(sum.format_compact_zh("份"), "44.90亿份");

        assert_eq!(
            Shares::new(js_safe_u64::MAX + 1),
            Err(QuantityError::ExceedsJsSafeMax {
                value: js_safe_u64::MAX + 1
            })
        );
    }

    #[test]
    fn compact_zh_quantity_formats_money_and_shares_consistently() {
        assert_eq!(Money::from_cents(0).format_compact_zh("元"), "0.00元");
        assert_eq!(
            Money::from_cents(123_456).format_compact_zh("元"),
            "1234.56元"
        );
        assert_eq!(
            Money::from_cents(-525_000_000_000_000).format_compact_zh("元"),
            "-5.25万亿元"
        );
        assert_eq!(
            Money::from_cents(625_000_000_000_000).format_compact_zh("元"),
            "6.25万亿元"
        );
        assert_eq!(
            Money::from_cents(73_700_000_000).format_compact_zh("元"),
            "7.37亿元"
        );
        assert_eq!(
            Money::from_cents(1_234_500).format_compact_zh("元"),
            "1.23万元"
        );

        assert_eq!(Shares::from_u32(46_500).format_zh_lots(), "465手");
        assert_eq!(Shares::from_u32(47_013).format_zh_lots(), "470.13手");
        assert_eq!(Shares::from_u32(18_530_000).format_zh_lots(), "18.53万手");
        assert_eq!(4_294_967_295u64.format_compact_zh("份"), "42.95亿份");
        assert_eq!((-150_000i64).format_compact_zh("股"), "-15.00万股");
    }

    #[test]
    fn shares_serde_roundtrip_preserves_64bit_values() {
        let original = Shares::new(5_000_000_000).unwrap();
        let json = serde_json::to_string(&original).unwrap();
        assert_eq!(json, "5000000000");
        let decoded: Shares = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, original);
    }
}
