//! 宽基 ETF 实时参考净值（IOPV）与折溢价率纯整数定点计算。
//!
//! 遵循铁律二：全部使用 `i128` 定点整数运算，输入异常（零/负价格、权重和不等于 10000 bp、
//! 算术溢出）显式返回 `IopvError`，绝不静默返回 0 或回退浮点近似。

use thiserror::Error;

use crate::money::Money;

use super::ETF_WEIGHT_TOTAL_BP;

/// IOPV 计算错误。
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum IopvError {
    /// 基准净值非正。
    #[error("ETF 基准净值必须为正，实际为 {0:?}")]
    NonPositiveBaseNav(Money),
    /// 成份股列表为空。
    #[error("ETF 成份股列表不能为空")]
    EmptyConstituents,
    /// 成份股基期价格或当前价格非正。
    #[error("成份股 #{index} 价格必须为正：base={base_price:?}, current={current_price:?}")]
    NonPositiveConstituentPrice {
        index: usize,
        base_price: Money,
        current_price: Money,
    },
    /// 权重之和不等于 10000 bp。
    #[error("ETF 成份股权重之和必须等于 {expected} bp，实际为 {actual} bp")]
    InvalidWeightSum { expected: u32, actual: u32 },
    /// 算术溢出。
    #[error("IOPV 定点计算溢出")]
    Overflow,
}

/// 单只成份股的 IOPV 计算输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IopvConstituentInput {
    /// 权重（基点，总和应为 10000）。
    pub weight_bp: u32,
    /// 基期价格（开局初始价，分）。
    pub base_price: Money,
    /// 当前价格（最新价，当日无成交时取前收盘价，分）。
    pub current_price: Money,
}

/// 定点整数计算实时参考净值（IOPV，四舍五入至分，下限为 1 分）。
///
/// 公式：`IOPV = round(base_nav * sum_i (weight_bp_i / 10000) * (current_price_i / base_price_i))`。
/// 为避免各项独立截断误差，采用高精度缩放因子 `10^9` 汇总后统一四舍五入。
pub fn calculate_iopv(
    base_nav: Money,
    constituents: &[IopvConstituentInput],
) -> Result<Money, IopvError> {
    if base_nav.cents() <= 0 {
        return Err(IopvError::NonPositiveBaseNav(base_nav));
    }
    if constituents.is_empty() {
        return Err(IopvError::EmptyConstituents);
    }

    let mut weight_sum: u64 = 0;
    for (index, item) in constituents.iter().enumerate() {
        if item.base_price.cents() <= 0 || item.current_price.cents() <= 0 {
            return Err(IopvError::NonPositiveConstituentPrice {
                index,
                base_price: item.base_price,
                current_price: item.current_price,
            });
        }
        weight_sum = weight_sum
            .checked_add(u64::from(item.weight_bp))
            .ok_or(IopvError::Overflow)?;
    }
    if weight_sum != u64::from(ETF_WEIGHT_TOTAL_BP) {
        return Err(IopvError::InvalidWeightSum {
            expected: ETF_WEIGHT_TOTAL_BP,
            actual: u32::try_from(weight_sum).unwrap_or(u32::MAX),
        });
    }

    // 每项相对收益率按 SCALE = 1_000_000_000 定点表示，汇总权重后再乘 base_nav。
    const SCALE: i128 = 1_000_000_000;
    let mut weighted_ratio_sum: i128 = 0;
    for item in constituents {
        if item.weight_bp == 0 {
            continue;
        }
        let cur = i128::from(item.current_price.cents());
        let base = i128::from(item.base_price.cents());
        let weight = i128::from(item.weight_bp);
        // term = round(weight * cur * SCALE / base)
        let numer = weight
            .checked_mul(cur)
            .and_then(|v| v.checked_mul(SCALE))
            .ok_or(IopvError::Overflow)?;
        let term = (numer + base / 2) / base;
        weighted_ratio_sum = weighted_ratio_sum
            .checked_add(term)
            .ok_or(IopvError::Overflow)?;
    }

    let denom = i128::from(ETF_WEIGHT_TOTAL_BP) * SCALE;
    let raw_numer = i128::from(base_nav.cents())
        .checked_mul(weighted_ratio_sum)
        .ok_or(IopvError::Overflow)?;
    let rounded = (raw_numer + denom / 2) / denom;
    let cents = i64::try_from(rounded.max(1)).map_err(|_| IopvError::Overflow)?;
    Ok(Money::from_cents(cents))
}

/// 计算 ETF 二级市场现价相对 IOPV 的折溢价率（基点：+100 = 溢价 1.00%，-100 = 折价 1.00%）。
pub fn calculate_premium_bp(market_price: Money, iopv: Money) -> Result<i32, IopvError> {
    if iopv.cents() <= 0 {
        return Err(IopvError::NonPositiveBaseNav(iopv));
    }
    let diff = i128::from(market_price.cents()) - i128::from(iopv.cents());
    let denom = i128::from(iopv.cents());
    let scaled = diff
        .checked_mul(i128::from(ETF_WEIGHT_TOTAL_BP))
        .ok_or(IopvError::Overflow)?;
    // 对称四舍五入
    let rounded = if scaled >= 0 {
        (scaled + denom / 2) / denom
    } else {
        (scaled - denom / 2) / denom
    };
    i32::try_from(rounded).map_err(|_| IopvError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iopv_equals_base_nav_when_constituents_unchanged() {
        let base_nav = Money::from_cents(400);
        let inputs = [
            IopvConstituentInput {
                weight_bp: 6000,
                base_price: Money::from_cents(1120),
                current_price: Money::from_cents(1120),
            },
            IopvConstituentInput {
                weight_bp: 4000,
                base_price: Money::from_cents(2735),
                current_price: Money::from_cents(2735),
            },
        ];
        assert_eq!(
            calculate_iopv(base_nav, &inputs),
            Ok(Money::from_cents(400))
        );
    }

    #[test]
    fn iopv_tracks_weighted_constituent_moves_precisely() {
        // 权重 60% 涨 10%，权重 40% 跌 5% -> 组合收益 = +6% - 2% = +4%
        // 基准 400 分 -> 期望 416 分
        let base_nav = Money::from_cents(400);
        let inputs = [
            IopvConstituentInput {
                weight_bp: 6000,
                base_price: Money::from_cents(1000),
                current_price: Money::from_cents(1100),
            },
            IopvConstituentInput {
                weight_bp: 4000,
                base_price: Money::from_cents(2000),
                current_price: Money::from_cents(1900),
            },
        ];
        assert_eq!(
            calculate_iopv(base_nav, &inputs),
            Ok(Money::from_cents(416))
        );
    }

    #[test]
    fn iopv_offsets_single_limit_up_stock_against_falling_peers() {
        // 模拟用户关注的场景：一只 20% 权重股涨停 (+10%)，其余 80% 权重下跌 -4%
        // 综合指数 = +2.0% - 3.2% = -1.2%，IOPV 应当略跌而非暴涨
        let base_nav = Money::from_cents(1000);
        let inputs = [
            IopvConstituentInput {
                weight_bp: 2000,
                base_price: Money::from_cents(1000),
                current_price: Money::from_cents(1100),
            },
            IopvConstituentInput {
                weight_bp: 8000,
                base_price: Money::from_cents(1000),
                current_price: Money::from_cents(960),
            },
        ];
        assert_eq!(
            calculate_iopv(base_nav, &inputs),
            Ok(Money::from_cents(988))
        );
    }

    #[test]
    fn iopv_rejects_invalid_weight_sum_and_non_positive_prices() {
        let base_nav = Money::from_cents(400);
        let bad_weights = [IopvConstituentInput {
            weight_bp: 9999,
            base_price: Money::from_cents(1000),
            current_price: Money::from_cents(1000),
        }];
        assert_eq!(
            calculate_iopv(base_nav, &bad_weights),
            Err(IopvError::InvalidWeightSum {
                expected: 10_000,
                actual: 9999,
            })
        );

        let zero_price = [IopvConstituentInput {
            weight_bp: 10_000,
            base_price: Money::from_cents(1000),
            current_price: Money::ZERO,
        }];
        assert!(matches!(
            calculate_iopv(base_nav, &zero_price),
            Err(IopvError::NonPositiveConstituentPrice { index: 0, .. })
        ));
    }

    #[test]
    fn premium_bp_computes_signed_deviation() {
        // 406 vs 400 -> +1.50% = +150 bp
        assert_eq!(
            calculate_premium_bp(Money::from_cents(406), Money::from_cents(400)),
            Ok(150)
        );
        // 392 vs 400 -> -2.00% = -200 bp
        assert_eq!(
            calculate_premium_bp(Money::from_cents(392), Money::from_cents(400)),
            Ok(-200)
        );
    }
}
