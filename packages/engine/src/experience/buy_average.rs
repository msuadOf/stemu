//! 跨日个人买价使用十亿分之一分。只在对外决策时落分，存档为规范十进制字符串。
use super::{ExperienceError, Money};
use serde::{Deserialize, Deserializer, Serializer};

pub(crate) const SCALE: i128 = 1_000_000_000;

pub(crate) fn round_even(n: i128, d: i128) -> i128 {
    let q = n / d;
    let twice = 2 * (n % d);
    q + i128::from(twice > d || (twice == d && q % 2 != 0))
}

pub(crate) fn valid(value: i128) -> bool {
    value > SCALE / 2 && value <= i128::from(i64::MAX) * SCALE
}

pub(crate) fn reanchor(
    value: i128,
    numerator: u64,
    denominator: u64,
) -> Result<i128, ExperienceError> {
    let invalid = || ExperienceError::InvalidPriceUnitChange {
        price_cents: round_even(value, SCALE) as i64,
        numerator,
        denominator,
    };
    if !valid(value) || numerator == 0 || denominator == 0 {
        return Err(invalid());
    }
    let (n, d) = (i128::from(numerator), i128::from(denominator));
    // 整商与余数分别乘，避免合法的大额均价在中间乘法溢出。
    let base = (value / d).checked_mul(n).ok_or_else(invalid)?;
    let rest = (value % d).checked_mul(n).ok_or_else(invalid)?;
    let whole = base.checked_add(rest / d).ok_or_else(invalid)?;
    let twice = 2 * (rest % d);
    whole
        .checked_add(i128::from(twice > d || (twice == d && whole % 2 == 1)))
        .filter(|&v| valid(v))
        .ok_or_else(invalid)
}

pub fn serialize<S: Serializer>(value: &Option<i128>, s: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(n) if valid(*n) => s.collect_str(n),
        _ => Err(serde::ser::Error::custom("个人买入均价无效")),
    }
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i128>, D::Error> {
    let raw = String::deserialize(d)?;
    let value = raw
        .parse::<i128>()
        .ok()
        .filter(|&v| valid(v) && v.to_string() == raw)
        .ok_or_else(|| {
            serde::de::Error::custom("个人买入均价必须是可落到正分的规范十进制字符串")
        })?;
    Ok(Some(value))
}

impl super::RetailStockExperience {
    pub(crate) fn buy_basis(&self) -> Option<i128> {
        // 旧档无法从差额反推成交历史，采用本人已有的入场参照作为前瞻起点。
        self.average_buy_nano_cents.or_else(|| {
            self.entry_reference_price
                .map(|p: Money| i128::from(p.cents()) * SCALE)
        })
    }
}

/// 先除后乘，余项之和严格小于总股数的平方，完整 u64 持仓也可精确落入 u128。
pub(crate) fn weighted(old: i128, held: u64, price: i64, qty: u64) -> i128 {
    let total = u128::from(held.checked_add(qty).expect("买入后持股超出 u64"));
    let a = u128::try_from(old).expect("旧仓均价必须非负");
    let b = u128::try_from(i128::from(price) * SCALE).expect("买入成交价格必须非负");
    let (h, q) = (u128::from(held), u128::from(qty));
    let residual = (a % total) * h + (b % total) * q;
    let base = (a / total) * h + (b / total) * q + residual / total;
    let twice = 2 * (residual % total);
    i128::try_from(base + u128::from(twice > total || (twice == total && base % 2 == 1)))
        .expect("个人均价不超过最高买入价")
}
