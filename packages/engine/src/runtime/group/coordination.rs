//! 仅看本人受理回报。挂单价格在终结前保持有效，部分成交不重排。
use super::*;

pub(super) type QuoteKey = (LocalIdx, StockIdx, u64);
pub(super) type OwnLimits = std::collections::BTreeMap<QuoteKey, (Side, i64)>;

impl GroupState {
    fn has_plan_strategy(&self, local: LocalIdx) -> bool {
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
        if self.has_plan_strategy(local) {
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
        if !self.has_plan_strategy(local) {
            return;
        }
        let key = (local, stock, serial);
        let prev = self.own_limits.insert(key, (side, price));
        self.push_undo(GroupUndo::OwnLimit { key, prev });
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
