//! 仅看本人受理回报。挂单价格在终结前保持有效，部分成交不重排。
use super::*;

pub(super) type QuoteKey = (LocalIdx, StockIdx, u64);
pub(super) type OwnLimits = std::collections::BTreeMap<QuoteKey, (Side, i64)>;

impl GroupState {
    fn tracks_own_quotes(&self, local: LocalIdx) -> bool {
        if self.config.strategy_mode == crate::StrategyMode::Simple {
            return self
                .decision
                .as_ref()
                .and_then(|(profiles, _)| profiles.get(local as usize))
                .is_some_and(|p| {
                    matches!(
                        p.strategy.kind,
                        crate::AccountKind::Inst | crate::AccountKind::Retail
                    )
                });
        }
        if self
            .decision
            .as_ref()
            .and_then(|(profiles, _)| profiles.get(local as usize))
            .is_some_and(|p| p.strategy.kind == crate::AccountKind::Hot)
        {
            return true;
        }
        self.root_projection.as_ref().is_some_and(|root| {
            root.chain_params
                .get(self.roster_offset + local as usize)
                .is_some_and(Option::is_some)
        })
    }

    pub(crate) fn seed_own_quote(
        &mut self,
        local: LocalIdx,
        stock: StockIdx,
        serial: u64,
        side: Side,
        price: i64,
    ) {
        if self.tracks_own_quotes(local) {
            self.own_limits
                .insert((local, stock, serial), (side, price));
        }
    }

    pub(super) fn note_quote(
        &mut self,
        local: LocalIdx,
        stock: StockIdx,
        serial: u64,
        side: Side,
        price: i64,
    ) {
        if !self.tracks_own_quotes(local) {
            return;
        }
        let key = (local, stock, serial);
        let prev = self.own_limits.insert(key, (side, price));
        self.push_undo(GroupUndo::OwnLimit { key, prev });
    }

    /// 做 T 复核本人同股的最终限价。部分成交的原单仍占有队列位置，
    /// 包括其他策略已经申报的同向委托，直到收到终结回报。
    pub(super) fn has_live_quote(
        &self,
        local: LocalIdx,
        stock: StockIdx,
        side: Side,
        limit: i64,
    ) -> bool {
        self.own_limits
            .range((local, stock, 0)..=(local, stock, u64::MAX))
            .any(|(_, &quote)| quote == (side, limit))
    }

    pub(super) fn crossing(
        &self,
        local: LocalIdx,
        stock: StockIdx,
        side: Side,
        limit: i64,
    ) -> impl Iterator<Item = u64> + '_ {
        self.own_limits
            .range((local, stock, 0)..=(local, stock, u64::MAX))
            .filter_map(move |(&(_, _, serial), &(other, price))| {
                let crosses = match side {
                    Side::Buy => other == Side::Sell && price <= limit,
                    Side::Sell => other == Side::Buy && price >= limit,
                };
                crosses.then(|| desk_order_serial(serial))
            })
    }
}

/// 两种游资每股每拍只选一个方向，主单和垫单可撞到同一张旧单。
/// 连续竞价只定向撤冲突旧单，保留新单可吃到的全部外部流动性。
/// 其他阶段不依赖撤单，保留本人对面最优价之前仍可交易的价格区间。
pub(super) fn coordinate_hot(
    limits: &OwnLimits,
    snapshot: &TickSnapshot,
    root: Option<&crate::runtime::world::RootProjection>,
    mut op: PendingOp,
    cancels: &mut std::collections::BTreeSet<QuoteKey>,
) -> Result<Option<PendingOp>, RuntimeError> {
    let RoutedPrice::Fixed(mut limit) = op.routed else {
        return Err(RuntimeError::ProtocolInvariant {
            detail: format!("游资只支持固定限价，收到 {:?}", op.routed),
        });
    };
    let (local, stock) = (op.local, op.stock);
    for (&(_, _, serial), &(side, price)) in
        limits.range((local, stock, 0)..=(local, stock, u64::MAX))
    {
        if side == op.side
            || match op.side {
                Side::Buy => price > limit,
                Side::Sell => price < limit,
            }
        {
            continue;
        }
        if snapshot.calendar.phase_before() == crate::TradingPhase::Continuous {
            cancels.insert((local, stock, desk_order_serial(serial)));
            continue;
        }
        let step = root
            .and_then(|r| r.tick_size_cents.get(&crate::StockId(u32::from(stock))))
            .copied()
            .filter(|&step| step > 0)
            .ok_or_else(|| RuntimeError::ProtocolInvariant {
                detail: format!("游资避开本人挂单缺有效最小报价单位：stock={stock}"),
            })?;
        let market = &snapshot.stocks[stock as usize];
        let Some(safe) = (match op.side {
            Side::Buy => price
                .checked_sub(step)
                .filter(|p| *p >= market.daily_lower_limit),
            Side::Sell => price
                .checked_add(step)
                .filter(|p| *p <= market.daily_upper_limit),
        }) else {
            return Ok(None);
        };
        limit = safe;
    }
    op.routed = RoutedPrice::Fixed(limit);
    op.purse_reference = limit;
    Ok(Some(op))
}
