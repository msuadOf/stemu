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
fn ladder(m: Market, key: u64) -> Vec<Quote> {
    let mut quotes = Vec::with_capacity(22);
    for d in [1, 2, 3, 4, 5, 6, 8, 11, 15, 21, 30] {
        for (side, offset) in [(Side::Buy, -d), (Side::Sell, d)] {
            if let Some(price) = m.price.checked_add(offset).filter(|&p| m.legal(side, p)) {
                quotes.push(Quote {
                    side,
                    price,
                    // 以分价和方向固定这一档的扰动。保留重叠价位时不丢队列位置。
                    qty: {
                        let mut rng = SplitMix64::new(
                            key ^ (price as u64).rotate_left(19)
                                ^ if side == Side::Buy {
                                    0x193C_714E
                                } else {
                                    0x576B_2EDA
                                },
                        );
                        let lots = if d <= 6 {
                            110 + rng.next_u64() % 41
                        } else {
                            30 + rng.next_u64() % 20
                        };
                        lots * 100
                    },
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
    passive_only: bool,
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

    pub(crate) fn passive_only(mut self, passive: bool) -> Self {
        self.passive_only = passive;
        self
    }

    pub(crate) fn targets(
        &self,
        m: Market,
        seed: u64,
        tick: u64,
        stock: u16,
        local_sellable: impl Fn(usize) -> Option<u64>,
        can_buy: impl Fn(usize, i64) -> bool,
    ) -> Vec<(usize, Quote)> {
        if m.phase == TradingPhase::PreOpen {
            return Vec::new();
        }
        let mut result = Vec::new();
        let key = seed ^ u64::from(stock).wrapping_mul(0x94D0_49BB_1331_11EB);
        let i = usize::from(stock);
        if let Some(&owner) = self.institutions.get(i) {
            if let Some(available) = local_sellable(owner) {
                let quotes =
                    institution(m, key, tick, self.passive_only, |side, price| match side {
                        Side::Buy => can_buy(owner, price),
                        Side::Sell => available > 0,
                    });
                result.extend(quotes.into_iter().map(|q| (owner, q)));
            }
        }
        if let Some(&owner) = self.retail.get(i) {
            if let Some(sellable) = local_sellable(owner) {
                result.extend(
                    noise(m, key, tick, sellable)
                        .into_iter()
                        .map(|q| (owner, q)),
                );
            }
        }
        result
    }
}

fn direction(rng: &mut SplitMix64) -> Side {
    if rng.next_u64() & 1 == 0 {
        Side::Buy
    } else {
        Side::Sell
    }
}

fn crosses(side: Side, price: i64, other: Side, limit: i64) -> bool {
    side != other
        && match side {
            Side::Buy => price >= limit,
            Side::Sell => price <= limit,
        }
}

/// 每个时间段有独立的方向偏好。正常执行间歇下单，偶发较大订单愿意多付几档。
/// 下一拍是否想交易只依赖本人的计划，不使用未来行情。
fn execution(key: u64, tick: u64) -> Option<(Side, u64, i64)> {
    let mut plan = SplitMix64::new(key ^ (tick / 32).wrapping_mul(0xA24B_AED4_963E_E407));
    let side = direction(&mut plan);
    let mut rng = SplitMix64::new(key ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    if rng.next_u64() % 96 == 0 {
        Some((side, 100 * (50 + rng.next_u64() % 51), 6))
    } else if plan.next_u64() % 3 != 0 && rng.next_u64() % 4 == 0 {
        Some((side, 100 * (3 + rng.next_u64() % 8), 1))
    } else {
        None
    }
}

fn limit(m: Market, side: Side, reach: i64) -> i64 {
    match side {
        Side::Buy => m.price.saturating_add(reach).min(m.upper).min(m.max_buy),
        Side::Sell => m.price.saturating_sub(reach).max(m.lower).max(m.min_sell),
    }
}

fn institution(
    m: Market,
    key: u64,
    tick: u64,
    passive: bool,
    funded: impl Fn(Side, i64) -> bool,
) -> Vec<Quote> {
    let mut quotes = ladder(m, key);
    if passive || m.phase != TradingPhase::Continuous {
        return quotes;
    }
    // 先为计划腾出有冲突的价位。旧委托撤销未确认时仍由 diff 拦截。
    // 只有当前可支配资源足够时才为主动计划撤单，不预支仍在冻结中的资产。
    let feasible = |at| {
        // 机构只愿为立即成交多付约 30 bp，上下至少留一档。预撤与报单共用预算。
        let budget = (m.price.saturating_mul(30) / 10_000).max(1);
        execution(key, at)
            .map(|(side, qty, reach)| (side, qty, reach.min(budget)))
            .filter(|&(side, _, reach)| {
                let price = limit(m, side, reach);
                m.legal(side, price) && funded(side, price)
            })
    };
    let now = feasible(tick);
    let next = feasible(tick.wrapping_add(1));
    for (side, _, reach) in now.into_iter().chain(next) {
        let price = limit(m, side, reach);
        quotes.retain(|q| !crosses(side, price, q.side, q.price));
    }
    if let Some((side, qty, reach)) = now {
        let price = limit(m, side, reach);
        let best = match side {
            Side::Buy => m.ask,
            Side::Sell => m.bid,
        };
        if m.legal(side, price)
            && best.is_some_and(|p| match side {
                Side::Buy => p <= price,
                Side::Sell => p >= price,
            })
        {
            quotes.insert(0, Quote { side, price, qty });
        }
    }
    quotes
}

/// 散户每两拍独立抽取一次方向，把同一短期需求分给主动小单和被动小单。
fn noise(m: Market, key: u64, tick: u64, sellable: u64) -> Vec<Quote> {
    let mut rng = SplitMix64::new(key ^ tick.wrapping_mul(0xD1B5_4A32_D192_ED03));
    let side = if m.phase == TradingPhase::Continuous {
        direction(&mut SplitMix64::new(
            key ^ 0x9C21_0551 ^ (tick / 2).rotate_left(23),
        ))
    } else {
        direction(&mut rng)
    };
    let qty = 100 * (1 + rng.next_u64() % 8);
    let mut out = Vec::new();
    if m.phase != TradingPhase::Continuous || rng.next_u64() % 4 != 0 {
        if let Some(mut q) = retail_order(m, side, qty, sellable) {
            if m.phase != TradingPhase::Continuous && sellable > 0 {
                q.price = limit(m, side, 1);
            }
            out.push(q);
        }
    }
    if m.phase == TradingPhase::Continuous && sellable > 0 {
        let mut rest = SplitMix64::new(key ^ 0xE50D_B728 ^ (tick / 7).rotate_left(27));
        let passive = side;
        let sign = if passive == Side::Buy { -1 } else { 1 };
        // 在现价附近真实排队，形成可供其他账户吃到的小额流动性。
        for d in 1..=7 {
            let Some(price) = m.price.checked_add(d * sign) else {
                continue;
            };
            if m.legal(passive, price) && !out.iter().any(|q| q.price == price) {
                out.push(Quote {
                    side: passive,
                    price,
                    qty: 100 * (1 + rest.next_u64() % 8),
                });
            }
        }
    }
    out
}

/// 没有可卖底仓的散户只愿排队试仓。持有底仓时可按原意向主动增减仓。
/// 集合期没有连续盘口，以观察价低一档出价，触及下限时放弃。
fn retail_order(m: Market, side: Side, qty: u64, sellable: u64) -> Option<Quote> {
    if side == Side::Sell && sellable == 0 {
        return None;
    }
    let price = match m.phase {
        TradingPhase::Continuous => match side {
            Side::Buy if sellable > 0 => m.ask?,
            Side::Buy | Side::Sell => m.bid?,
        },
        TradingPhase::CallAuction | TradingPhase::ClosingAuction if sellable == 0 => {
            m.price.checked_sub(1)?
        }
        TradingPhase::CallAuction | TradingPhase::ClosingAuction => m.price,
        TradingPhase::PreOpen => return None,
    };
    m.legal(side, price).then_some(Quote { side, price, qty })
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
    let mut safe: Vec<Quote> = Vec::with_capacity(add.len());
    for q in add {
        if !live
            .iter()
            .any(|&(_, side, p)| crosses(q.side, q.price, side, p))
            && !safe
                .iter()
                .any(|other| crosses(q.side, q.price, other.side, other.price))
        {
            safe.push(q);
        }
    }
    (cancel, safe)
}
