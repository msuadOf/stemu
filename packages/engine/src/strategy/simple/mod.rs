//! Simple 的决策只读个人角色、公共行情和已经确认的本人挂单。
//! 返回的数量是意向，账户可用资源和交易所受理仍由 runtime 核实。
use crate::{AccountKind, Side, SplitMix64, TradingPhase};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) struct Market {
    pub price: i64,
    pub lower: i64,
    pub upper: i64,
    pub max_buy: i64,
    pub min_sell: i64,
    pub bid: Option<i64>,
    pub ask: Option<i64>,
    pub phase: TradingPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Quote {
    pub side: Side,
    pub price: i64,
    pub qty: u64,
}

impl Market {
    fn legal(self, side: Side, price: i64) -> bool {
        (self.lower..=self.upper).contains(&price)
            && match side {
                Side::Buy => price <= self.max_buy,
                Side::Sell => price >= self.min_sell,
            }
    }
}

/// 该原型仅接收一分一档的股票。第六档承接一次跳动，外圈按递增间距报价。
fn ladder(m: Market) -> Vec<Quote> {
    let mut quotes = Vec::with_capacity(22);
    for d in [1, 2, 3, 4, 5, 6, 8, 11, 15, 21, 30] {
        for (side, offset) in [(Side::Buy, -d), (Side::Sell, d)] {
            if let Some(price) = m.price.checked_add(offset).filter(|&p| m.legal(side, p)) {
                quotes.push(Quote {
                    side,
                    price,
                    qty: 100 * ((18 - d / 2) as u64),
                });
            }
        }
    }
    quotes
}

/// 全局账户序号在分组前确定，线程数不会使同一档多出报价者。
#[derive(Debug, Default)]
pub(crate) struct Roster {
    institutions: Vec<usize>,
    retail: Vec<usize>,
}

impl Roster {
    pub(crate) fn new(kinds: impl IntoIterator<Item = AccountKind>) -> Self {
        let mut roster = Self::default();
        for (index, kind) in kinds.into_iter().enumerate() {
            match kind {
                AccountKind::Inst => roster.institutions.push(index),
                AccountKind::Retail => roster.retail.push(index),
                _ => {}
            }
        }
        roster
    }

    pub(crate) fn targets(
        &self,
        m: Market,
        seed: u64,
        tick: u64,
        stock: u16,
    ) -> Vec<(usize, Quote)> {
        if m.phase == TradingPhase::PreOpen {
            return Vec::new();
        }
        let mut result = Vec::new();
        let key = seed ^ u64::from(stock).wrapping_mul(0x94D0_49BB_1331_11EB);
        if !self.institutions.is_empty() {
            for q in ladder(m) {
                // 按绝对分价分工。锚点移动时仍在范围内的旧单不丢队列位置。
                let index = key.wrapping_add(q.price as u64) % self.institutions.len() as u64;
                result.push((self.institutions[index as usize], q));
            }
        }
        if self.retail.is_empty() {
            return result;
        }
        // 从散户中抽取少量本拍有需求的人。随机流无可变游标，Abort 重试仍是同一决定。
        let mut rng = SplitMix64::new(key ^ tick.wrapping_mul(0xD1B5_4A32_D192_ED03));
        for _ in 0..(rng.next_u64() % 4) {
            let index = self.retail[(rng.next_u64() % self.retail.len() as u64) as usize];
            if result.iter().any(|(owner, _)| *owner == index) {
                continue;
            }
            let side = if rng.next_u64() & 1 == 0 {
                Side::Buy
            } else {
                Side::Sell
            };
            let price = match m.phase {
                TradingPhase::Continuous => match side {
                    Side::Buy => m.ask,
                    Side::Sell => m.bid,
                },
                TradingPhase::CallAuction | TradingPhase::ClosingAuction => Some(m.price),
                TradingPhase::PreOpen => None,
            };
            if let Some(price) = price.filter(|&p| m.legal(side, p)) {
                result.push((
                    index,
                    Quote {
                        side,
                        price,
                        qty: 100 * (1 + rng.next_u64() % 8),
                    },
                ));
            }
        }
        result
    }
}

/// 没有可卖底仓的散户只愿排队试仓。持有底仓时可按原意向主动增减仓。
/// 集合期没有连续盘口，以观察价低一档出价，触及下限时放弃。
pub(crate) fn retail_order(m: Market, mut q: Quote, sellable: u64) -> Option<Quote> {
    if sellable == 0 {
        if q.side == Side::Sell {
            return None;
        }
        q.price = match m.phase {
            TradingPhase::Continuous => m.bid?,
            TradingPhase::CallAuction | TradingPhase::ClosingAuction => m.price.checked_sub(1)?,
            TradingPhase::PreOpen => return None,
        };
    }
    m.legal(q.side, q.price).then_some(q)
}

/// 单户单股差集。已成交部分不补量，剩余委托继续排队。撤单尚未确认时不跨过本人挂单。
pub(crate) fn diff(
    wanted: &[Quote],
    live: &[(u64, Side, i64)],
    phase: TradingPhase,
) -> (Vec<u64>, Vec<Quote>) {
    if phase == TradingPhase::PreOpen {
        return (vec![], vec![]);
    }
    let mut cancel = Vec::new();
    let mut add = wanted.to_vec();
    for &(serial, side, price) in live {
        if let Some(i) = add.iter().position(|q| q.side == side && q.price == price) {
            add.remove(i);
        } else if phase == TradingPhase::Continuous {
            cancel.push(serial);
        }
    }
    add.retain(|q| {
        !live.iter().any(|&(_, side, p)| {
            side != q.side
                && match q.side {
                    Side::Buy => q.price >= p,
                    Side::Sell => q.price <= p,
                }
        })
    });
    (cancel, add)
}
