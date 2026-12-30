//! 有底仓的机构按已收束的开盘虚拟量价，评估下一拍的自利限价。

use super::{buy_purse_limit, GameConfig, Money, RuntimeError, Side};

/// 游戏假设：个人不利变动阈值是最低安全垫。试单约为底仓的 1%，
/// 至少一手，最多 4 万股，且不超过前拍匹配量。无交叉时不猜测隐藏委托。
pub(super) fn offer(
    indicative: i64,
    matched: u64,
    anchor: i64,
    risk_bp: u32,
    held: u64,
    lot: u64,
) -> Option<(Side, i64, u64)> {
    let margin = (i128::from(anchor) * i128::from(risk_bp) + 9999) / 10000;
    let margin = i64::try_from(margin).expect("个人阈值不超过一万基点");
    let (side, price) = if indicative < anchor {
        let bid = anchor.checked_sub(margin)?;
        if bid < indicative {
            return None;
        }
        (Side::Buy, bid)
    } else {
        let ask = anchor.checked_add(margin)?;
        if ask > indicative {
            return None;
        }
        (Side::Sell, ask)
    };
    let qty = (held / 100).max(lot).min(40_000).min(matched) / lot * lot;
    (qty >= lot).then_some((side, price, qty))
}

/// 底仓试单最多使用剩余现金的 1/25。沿用日内报价的个人估算，
/// 再核对交易费用（特别是最低佣金）。实际扣款仍由组内统一预留。
pub(super) fn buy_qty(
    config: &GameConfig,
    price: i64,
    proposed: u64,
    lot: u64,
    cash: &mut i64,
) -> Result<u64, RuntimeError> {
    let budget = *cash / 25;
    let unit = i128::from(price) * 1005 / 1000 + 1;
    let mut high = proposed.min((i128::from(budget) / unit) as u64) / lot;
    let mut low = 0;
    let mut reserved = 0;
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let qty = mid * lot;
        let cost = buy_purse_limit(config, Money::from_cents(price), qty, Money::ZERO)
            .map_err(|e| RuntimeError::ProtocolInvariant {
                detail: format!("机构开盘买单费用计算失败：{e:?}"),
            })?
            .cents();
        if cost <= budget {
            low = mid;
            reserved = cost.max((unit * i128::from(qty)) as i64);
        } else {
            high = mid - 1;
        }
    }
    *cash -= reserved;
    Ok(low * lot)
}
