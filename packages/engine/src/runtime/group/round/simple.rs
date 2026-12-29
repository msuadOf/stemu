//! 将 Simple 报价差集转换为普通委托。以受理和终结回报为唯一在途依据，不提前释放资源。
use super::*;
use crate::strategy::simple::{diff, Market, Quote};
use std::collections::BTreeMap;

#[derive(Default)]
struct Orders {
    wanted: Vec<Quote>,
    live: Vec<(u64, Side, i64)>,
}

impl GroupState {
    #[cfg(feature = "simulation-diagnostics")]
    pub(super) fn simple_source(
        &self,
        local: LocalIdx,
        tick: u64,
    ) -> crate::runtime::diagnostics::OperationSource {
        crate::runtime::diagnostics::OperationSource::SimpleNpc {
            kind: self.decision.as_ref().expect("Simple 组决策档案").0[local as usize]
                .strategy
                .kind,
            observed_tick: tick,
        }
    }

    pub(super) fn plan_simple(
        &self,
        tick: u64,
        pending: &mut Vec<Pending>,
    ) -> Result<u64, RuntimeError> {
        let missing = || RuntimeError::ProtocolInvariant {
            detail: format!("Simple 组 {} 缺少行情、交易名册或会话投影", self.group),
        };
        let snapshot = self.snapshot.as_ref().ok_or_else(missing)?;
        let phase = snapshot.calendar.phase_before();
        if phase == crate::TradingPhase::PreOpen {
            return Ok(0);
        }
        let roster = self.simple_roster.as_ref().ok_or_else(missing)?;
        let root = self.root_projection.as_ref().ok_or_else(missing)?;
        let mut orders = BTreeMap::<(LocalIdx, StockIdx), Orders>::new();
        for (&(local, stock, serial), &(side, price)) in &self.own_limits {
            if self.stock_is_open(stock)? {
                orders.entry((local, stock)).or_default().live.push((
                    desk_order_serial(serial),
                    side,
                    price,
                ));
            }
        }
        for (index, view) in snapshot.stocks.iter().enumerate() {
            let stock = index as StockIdx;
            if !self.stock_is_open(stock)? {
                continue;
            }
            let market = Market {
                price: view.observation_price(),
                lower: view.daily_lower_limit,
                upper: view.daily_upper_limit,
                max_buy: view.max_buy_price,
                min_sell: view.min_sell_price,
                bid: view.best_bid,
                ask: view.best_ask,
                phase,
            };
            let local_index = |owner: usize| {
                owner
                    .checked_sub(self.roster_offset)
                    .filter(|&i| i < self.accounts.len())
            };
            let sellable = |owner| local_index(owner).map(|i| self.accounts[i].sellable(stock));
            let can_buy = |owner, price| {
                local_index(owner).is_some_and(|i| {
                    crate::strategy::affordable_buy_qty(
                        u64::from(self.config.lot_size),
                        Money::from_cents(price),
                        Money::from_cents(self.accounts[i].cash),
                        &self.config,
                    )
                    .is_some()
                })
            };
            for (owner, q) in
                roster.targets(market, root.session_seed, tick, stock, sellable, can_buy)
            {
                if let Some(local) = local_index(owner) {
                    orders
                        .entry((local as LocalIdx, stock))
                        .or_default()
                        .wanted
                        .push(q);
                }
            }
        }
        // 按本地户序、公示证券序处理。同拍多张申报共用余额，先前卖出未成交前也不预支回款。
        let mut budget = None;
        let mut count = 0;
        for ((local, stock), book) in orders {
            let account = &self.accounts[local as usize];
            let cash = match &mut budget {
                Some((owner, remaining)) if *owner == local => remaining,
                _ => {
                    count += 1;
                    &mut budget.insert((local, Money::from_cents(account.cash))).1
                }
            };
            let mut sellable = account.sellable(stock);
            let (cancel, add) = diff(&book.wanted, &book.live, phase);
            for serial in cancel {
                pending.push(Pending::SimpleCancel {
                    local,
                    stock,
                    serial,
                });
            }
            for q in add {
                let price = Money::from_cents(q.price);
                let qty = match q.side {
                    Side::Buy => {
                        let Some(qty) =
                            crate::strategy::affordable_buy_qty(q.qty, price, *cash, &self.config)
                        else {
                            continue;
                        };
                        let remaining = buy_purse_limit(&self.config, price, qty, Money::ZERO)
                            .and_then(|amount| cash.sub(amount))
                            .map_err(|e| RuntimeError::ProtocolInvariant {
                                detail: format!(
                                    "Simple 组 {} 账户 {local} 股票 {stock} 买入预算错误 {e:?}",
                                    self.group
                                ),
                            })?;
                        *cash = remaining;
                        qty
                    }
                    Side::Sell => {
                        // 不拆分零股。可卖不足目标量时一次申报全部可卖余额。
                        let qty = q.qty.min(sellable);
                        if qty == 0 {
                            continue;
                        }
                        sellable -= qty;
                        qty
                    }
                };
                pending.push(Pending::SimpleOp(PendingOp {
                    local,
                    stock,
                    side: q.side,
                    routed: RoutedPrice::Fixed(q.price),
                    purse_reference: q.price,
                    qty,
                }));
            }
        }
        Ok(count)
    }
}
