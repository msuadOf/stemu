//! 会话级 ETF 做市商与平准基金（国家队）运行控制器桥接。
//!
//! 职责边界：
//! - 每 tick 在 `step_via_runtime` 中基于最新公开行情（`world_public_views`）与专户实时账务，
//!   调用 `crate::etf` 纯逻辑生成限价单/撤单意图，经既有 `ExternalPlan` 通道送入订单簿。
//! - 严格遵守资金/股份守恒、T+1、涨跌停边界与非对称滞回规则，不绕过任何撮合校验。
//! - 提供 `Snapshot` 只读视图构造（IOPV、折溢价率、做市商库存、平准基金状态与储备）和日终结算钩子。

use std::collections::BTreeMap;

use crate::account::{AccountKind, StockCode};
use crate::etf::market_maker::ConstituentHedgeSnap;
use crate::etf::{
    calculate_iopv, calculate_pcf_iopv, calculate_premium_bp, compute_hedge_intents,
    compute_market_maker_quotes, evaluate_stabilization_step, CustodyError, EtfCustodyVault,
    EtfMarketView, IopvConstituentInput, StabilizationFundView, StabilizationObservation,
};
use crate::money::Money;
use crate::orderbook::{AccountId, OrderId, Side};
use crate::runtime::drive::RuntimeDriver;
use crate::stock::StockId;
use crate::strategy::{Intent, LimitPrice};

use super::{GameSession, ReceiptBearingIntent, TradingPhase};

impl GameSession {
    /// 查找指定专户种类对应的唯一 AccountId（若本局未启用返回 None）。
    pub(super) fn special_account_id(&self, kind: AccountKind) -> Option<AccountId> {
        self.state
            .accounts
            .values()
            .find(|acc| acc.kind() == kind)
            .map(|acc| acc.id())
    }

    /// 读取当前局宽基 ETF 基金托管专户（只读视图，供查询与守恒验证测试使用）。
    pub fn etf_custody(&self) -> Option<&EtfCustodyVault> {
        self.state.etf_custody.as_ref()
    }

    /// 一级市场实物申购（Creation）：由指定账户向托管专户交付 `num_baskets` 篮子成份股并铸造等额 ETF。
    pub fn etf_create_baskets(
        &mut self,
        account_id: AccountId,
        num_baskets: u32,
    ) -> Result<u32, CustodyError> {
        let stock_ids: BTreeMap<StockCode, StockId> = self
            .state
            .setup
            .stocks
            .iter()
            .filter_map(|s| {
                self.state
                    .stocks
                    .id(&s.code.0)
                    .map(|id| (s.code.clone(), id))
            })
            .collect();
        let vault = self
            .state
            .etf_custody
            .as_mut()
            .ok_or(CustodyError::InvalidPcfWeights(0))?;
        let account = self
            .state
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| CustodyError::Account(format!("账户 {account_id:?} 不存在")))?;
        vault.create_baskets(account, num_baskets, &stock_ids)
    }

    /// 一级市场实物赎回（Redemption）：由指定账户向托管专户交回 `num_baskets` 篮子 ETF 并领回成份股。
    pub fn etf_redeem_baskets(
        &mut self,
        account_id: AccountId,
        num_baskets: u32,
    ) -> Result<u32, CustodyError> {
        let stock_ids: BTreeMap<StockCode, StockId> = self
            .state
            .setup
            .stocks
            .iter()
            .filter_map(|s| {
                self.state
                    .stocks
                    .id(&s.code.0)
                    .map(|id| (s.code.clone(), id))
            })
            .collect();
        let current_prices: BTreeMap<StockCode, Money> = self
            .state
            .setup
            .stocks
            .iter()
            .filter_map(|s| {
                let id = self.state.stocks.id(&s.code.0)?;
                let m = self.state.markets.get(&id)?;
                let px = if m.last_price().cents() > 0 {
                    m.last_price()
                } else {
                    m.last_close()
                };
                Some((s.code.clone(), px))
            })
            .collect();
        let vault = self
            .state
            .etf_custody
            .as_mut()
            .ok_or(CustodyError::InvalidPcfWeights(0))?;
        let account = self
            .state
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| CustodyError::Account(format!("账户 {account_id:?} 不存在")))?;
        vault.redeem_baskets(account, num_baskets, &stock_ids, &current_prices)
    }

    /// 基于当前已提交市场价格计算宽基 ETF 的实时 IOPV（优先使用真实 PCF 托管篮子精确计算）。
    pub(super) fn current_etf_iopv_from_markets(&self) -> Option<(StockId, Money, Money)> {
        let etf_cfg = self.state.setup.etf_market.as_ref()?;
        let etf_id = self.state.stocks.id(&etf_cfg.etf_code.0)?;
        let etf_spec = self
            .state
            .setup
            .stocks
            .iter()
            .find(|s| s.code == etf_cfg.etf_code)?;
        let etf_market = self.state.markets.get(&etf_id)?;
        let iopv = if let Some(vault) = &self.state.etf_custody {
            let mut prices = BTreeMap::new();
            for comp in &vault.pcf {
                let cid = self.state.stocks.id(&comp.code.0)?;
                let cmarket = self.state.markets.get(&cid)?;
                let px = if cmarket.last_price().cents() > 0 {
                    cmarket.last_price()
                } else {
                    cmarket.last_close()
                };
                prices.insert(comp.code.clone(), px);
            }
            calculate_pcf_iopv(&vault.pcf, vault.basket_unit_shares, &prices).ok()?
        } else {
            let mut inputs = Vec::with_capacity(etf_cfg.constituents.len());
            for item in &etf_cfg.constituents {
                let cid = self.state.stocks.id(&item.code.0)?;
                let cspec = self
                    .state
                    .setup
                    .stocks
                    .iter()
                    .find(|s| s.code == item.code)?;
                let cmarket = self.state.markets.get(&cid)?;
                let current_price = if cmarket.last_price().cents() > 0 {
                    cmarket.last_price()
                } else {
                    cmarket.last_close()
                };
                inputs.push(IopvConstituentInput {
                    weight_bp: item.weight_bp,
                    base_price: cspec.initial_price,
                    current_price,
                });
            }
            calculate_iopv(etf_spec.initial_price, &inputs).ok()?
        };
        let market_price = if etf_market.last_price().cents() > 0 {
            etf_market.last_price()
        } else {
            etf_market.last_close()
        };
        Some((etf_id, iopv, market_price))
    }

    /// 构造快照中公开的 ETF 与平准基金只读视图。
    pub(super) fn build_etf_and_stabilization_views(
        &self,
    ) -> (Option<EtfMarketView>, Option<StabilizationFundView>) {
        let etf_view = self.state.setup.etf_market.as_ref().and_then(|etf_cfg| {
            let (etf_id, iopv, market_price) = self.current_etf_iopv_from_markets()?;
            let premium_bp = calculate_premium_bp(market_price, iopv).unwrap_or(0);
            let mm_inventory = self
                .special_account_id(AccountKind::EtfMarketMaker)
                .and_then(|id| self.state.accounts.get(&id))
                .and_then(|acc| acc.position(&etf_id))
                .map_or(0, |pos| pos.qty());
            let vault = self.state.etf_custody.as_ref();
            Some(EtfMarketView {
                code: etf_cfg.etf_code.clone(),
                iopv,
                premium_bp,
                market_maker_inventory: mm_inventory,
                hedging_enabled: true,
                issued_shares: vault.map(|v| v.issued_shares),
                basket_unit_shares: vault.map(|v| v.basket_unit_shares),
                total_created_baskets: vault.map(|v| v.total_created_baskets),
                total_redeemed_baskets: vault.map(|v| v.total_redeemed_baskets),
                pcf: vault.map(|v| v.pcf.clone()),
            })
        });

        let stab_view = self
            .state
            .setup
            .stabilization_fund
            .as_ref()
            .zip(self.state.stabilization_state.as_ref())
            .and_then(|(stab_cfg, stab_state)| {
                let target_id = self.state.stocks.id(&stab_cfg.target_code.0)?;
                let acc_id = self.special_account_id(AccountKind::StabilizationFund)?;
                let acc = self.state.accounts.get(&acc_id)?;
                let pos = acc.position(&target_id);
                let shares = pos.map_or(0, |p| p.qty());
                let sellable = pos.map_or(0, |p| p.sellable());
                let avg_cost = pos.and_then(|p| p.cost_price());
                Some(StabilizationFundView {
                    target_code: stab_cfg.target_code.clone(),
                    mode: stab_state.mode,
                    inventory_exhausted: stab_state.inventory_exhausted,
                    anchor_price: stab_state.anchor_price,
                    cash: acc.cash(),
                    shares,
                    sellable_shares: sellable,
                    avg_cost,
                    daily_buy_amount: stab_state.daily_buy_spent,
                    daily_sell_amount: stab_state.daily_sell_amount,
                    total_buy_amount: stab_state.total_buy_amount,
                    total_sell_amount: stab_state.total_sell_amount,
                })
            });

        (etf_view, stab_view)
    }

    /// 每 tick 市场步进前，为 ETF 做市商和平准基金生成经 `ExternalPlan` 注入的限价/撤单意图。
    pub(super) fn prepare_etf_and_stabilization_intents(
        &mut self,
        driver: &RuntimeDriver,
    ) -> Vec<ReceiptBearingIntent> {
        let Some(etf_cfg) = self.state.setup.etf_market.clone() else {
            return Vec::new();
        };
        let phase = self.phase();
        // 仅在开盘集合竞价申报期或连续竞价期申报（盘前静默与收盘竞价不主动刷单）。
        if !matches!(phase, TradingPhase::CallAuction | TradingPhase::Continuous) {
            return Vec::new();
        }
        let Some(etf_id) = self.state.stocks.id(&etf_cfg.etf_code.0) else {
            return Vec::new();
        };
        let Some(etf_spec) = self
            .state
            .setup
            .stocks
            .iter()
            .find(|s| s.code == etf_cfg.etf_code)
            .cloned()
        else {
            return Vec::new();
        };

        let views = driver.world_public_views();
        let Some(etf_pub) = views.get(etf_id.0 as usize) else {
            return Vec::new();
        };

        // 1. 计算实时 IOPV（优先按真实 PCF 物理篮子精确计算）
        let mut iopv_inputs = Vec::with_capacity(etf_cfg.constituents.len());
        let mut pcf_prices = BTreeMap::new();
        let mut hedge_snaps = Vec::with_capacity(etf_cfg.constituents.len());
        let mm_id = self.special_account_id(AccountKind::EtfMarketMaker);

        for item in &etf_cfg.constituents {
            let Some(cid) = self.state.stocks.id(&item.code.0) else {
                return Vec::new();
            };
            let Some(cspec) = self.state.setup.stocks.iter().find(|s| s.code == item.code) else {
                return Vec::new();
            };
            let Some(cpub) = views.get(cid.0 as usize) else {
                return Vec::new();
            };
            let price_cents = if cpub.last_price > 0 {
                cpub.last_price
            } else {
                cpub.last_close.max(1)
            };
            let cur_money = Money::from_cents(price_cents);
            pcf_prices.insert(item.code.clone(), cur_money);
            iopv_inputs.push(IopvConstituentInput {
                weight_bp: item.weight_bp,
                base_price: cspec.initial_price,
                current_price: cur_money,
            });
            let mm_sellable_comp = mm_id
                .and_then(|id| self.state.accounts.get(&id))
                .and_then(|acc| acc.position(&cid))
                .map_or(0, |p| p.sellable());
            hedge_snaps.push(ConstituentHedgeSnap {
                code: item.code.clone(),
                weight_bp: item.weight_bp,
                last_price: cur_money,
                lower_limit: Money::from_cents(cpub.daily_lower_limit.max(1)),
                upper_limit: Money::from_cents(cpub.daily_upper_limit.max(1)),
                sellable_shares: mm_sellable_comp,
            });
        }

        let iopv = if let Some(vault) = &self.state.etf_custody {
            let Ok(v) = calculate_pcf_iopv(&vault.pcf, vault.basket_unit_shares, &pcf_prices)
            else {
                return Vec::new();
            };
            v
        } else {
            let Ok(v) = calculate_iopv(etf_spec.initial_price, &iopv_inputs) else {
                return Vec::new();
            };
            v
        };
        let lot_size = self.state.setup.config.lot_size;
        let etf_lower = Money::from_cents(etf_pub.daily_lower_limit.max(1));
        let etf_upper = Money::from_cents(etf_pub.daily_upper_limit.max(1));
        let mut out = Vec::new();

        // 2. ETF 做市商双边报价与成份股联动对冲
        if let (Some(mm_account_id), Some(mm_state)) = (mm_id, self.state.etf_market_maker.as_mut())
        {
            if let Some(mm_acc) = self.state.accounts.get(&mm_account_id) {
                let mm_cash = mm_acc.cash();
                let mm_pos = mm_acc.position(&etf_id);
                let mm_qty = mm_pos.map_or(0, |p| p.qty());
                // 做市商在宽基 ETF 上按显式登记简化支持日内回转（使用总持仓而非仅 sellable），
                // 扣除已在途卖单余量防止超卖。
                let active_mm_orders: Vec<(OrderId, Side, Money, u32)> = self
                    .state
                    .desk_book_mirror
                    .get(&etf_id)
                    .map(|mirror| {
                        mirror
                            .orders
                            .iter()
                            .filter(|(owner, _, _, _, _, _, _)| *owner == mm_account_id)
                            .map(|(_, side, price, qty, serial, _, _)| {
                                (OrderId(*serial), *side, *price, *qty)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let reserved_sell: u32 = active_mm_orders
                    .iter()
                    .filter(|(_, side, _, _)| *side == Side::Sell)
                    .map(|(_, _, _, qty)| *qty)
                    .sum();
                let available_sell_etf = mm_qty.saturating_sub(reserved_sell);

                let plan = compute_market_maker_quotes(
                    &etf_cfg,
                    mm_state.target_inventory,
                    iopv,
                    mm_qty,
                    available_sell_etf,
                    mm_cash,
                    etf_lower,
                    etf_upper,
                    lot_size,
                );

                let target_bid_price = plan.bid.map(|(p, _)| p);
                let target_ask_price = plan.ask.map(|(p, _)| p);
                let has_bid_resting = active_mm_orders
                    .iter()
                    .any(|(_, side, _, _)| *side == Side::Buy);
                let has_ask_resting = active_mm_orders
                    .iter()
                    .any(|(_, side, _, _)| *side == Side::Sell);

                let quote_stale = mm_state.last_bid_price != target_bid_price
                    || mm_state.last_ask_price != target_ask_price
                    || (target_bid_price.is_some() && !has_bid_resting)
                    || (target_ask_price.is_some() && !has_ask_resting);

                if quote_stale {
                    // 连续竞价阶段先撤销过时的旧做市单再重挂（开盘集合竞价仅首次挂单，避免频繁撤挂）。
                    if matches!(phase, TradingPhase::Continuous) {
                        for (order_id, _, _, _) in &active_mm_orders {
                            out.push(ReceiptBearingIntent {
                                owner: mm_account_id,
                                intent: Intent::Cancel {
                                    code: etf_id,
                                    id: *order_id,
                                },
                                account_ordinal: 0,
                                stock_ordinal: 0,
                            });
                        }
                    }
                    if !has_bid_resting || matches!(phase, TradingPhase::Continuous) {
                        if let Some((bid_price, bid_qty)) = plan.bid {
                            out.push(ReceiptBearingIntent {
                                owner: mm_account_id,
                                intent: Intent::PlaceLimit {
                                    code: etf_id,
                                    side: Side::Buy,
                                    price: LimitPrice::Fixed(bid_price),
                                    qty: bid_qty,
                                },
                                account_ordinal: 0,
                                stock_ordinal: 0,
                            });
                        }
                    }
                    if !has_ask_resting || matches!(phase, TradingPhase::Continuous) {
                        if let Some((ask_price, ask_qty)) = plan.ask {
                            out.push(ReceiptBearingIntent {
                                owner: mm_account_id,
                                intent: Intent::PlaceLimit {
                                    code: etf_id,
                                    side: Side::Sell,
                                    price: LimitPrice::Fixed(ask_price),
                                    qty: ask_qty,
                                },
                                account_ordinal: 0,
                                stock_ordinal: 0,
                            });
                        }
                    }
                    mm_state.last_quoted_iopv = Some(iopv);
                    mm_state.last_bid_price = target_bid_price;
                    mm_state.last_ask_price = target_ask_price;
                }

                // 成份股联动对冲（仅连续竞价且冷却归零）
                if matches!(phase, TradingPhase::Continuous) {
                    if mm_state.hedge_cooldown_ticks > 0 {
                        mm_state.hedge_cooldown_ticks -= 1;
                    } else if etf_cfg.hedging_enabled {
                        let hedges = compute_hedge_intents(
                            &etf_cfg,
                            mm_state.target_inventory,
                            mm_qty,
                            iopv,
                            mm_cash,
                            &hedge_snaps,
                            lot_size,
                        );
                        if !hedges.is_empty() {
                            // 冷却按交易日 tick 数缩放：默认 1 秒/tick 冷却 15 tick，1 分钟/tick 冷却 1 tick
                            let cd = ((self.state.setup.ticks_per_day / 1000).max(1)) as u32;
                            mm_state.hedge_cooldown_ticks = cd;
                            for hedge in hedges {
                                if let Some(cid) = self.state.stocks.id(&hedge.code.0) {
                                    out.push(ReceiptBearingIntent {
                                        owner: mm_account_id,
                                        intent: Intent::PlaceLimit {
                                            code: cid,
                                            side: hedge.side,
                                            price: LimitPrice::Fixed(hedge.price),
                                            qty: hedge.qty,
                                        },
                                        account_ordinal: 0,
                                        stock_ordinal: 0,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. 平准基金（国家队）三态滞回逆周期控制（仅连续竞价期出手）
        if matches!(phase, TradingPhase::Continuous) {
            if let (Some(stab_cfg), Some(stab_id), Some(stab_state)) = (
                self.state.setup.stabilization_fund.clone(),
                self.special_account_id(AccountKind::StabilizationFund),
                self.state.stabilization_state.as_mut(),
            ) {
                if let Some(stab_acc) = self.state.accounts.get(&stab_id) {
                    let pos = stab_acc.position(&etf_id);
                    let total_shares = pos.map_or(0, |p| p.qty());
                    let sellable = pos.map_or(0, |p| p.sellable());
                    let avg_cost = pos.and_then(|p| p.cost_price());
                    // 下单冷却按交易日 tick 数缩放：1 秒/tick 冷却 20 tick，1 分钟/tick 冷却 1 tick
                    let cooldown_ticks = ((self.state.setup.ticks_per_day / 750).max(1)) as u32;
                    let obs = StabilizationObservation {
                        observed_price: iopv,
                        prev_close: Money::from_cents(etf_pub.last_close.max(1)),
                        lower_limit: etf_lower,
                        upper_limit: etf_upper,
                        best_bid: etf_pub.best_bid.filter(|&p| p > 0).map(Money::from_cents),
                        best_ask: etf_pub.best_ask.filter(|&p| p > 0).map(Money::from_cents),
                        available_cash: stab_acc.cash(),
                        total_shares,
                        sellable_shares: sellable,
                        avg_cost,
                        lot_size,
                        cooldown_ticks,
                    };
                    let decision = evaluate_stabilization_step(&stab_cfg, stab_state, obs);
                    if let Some(action) = decision.action {
                        out.push(ReceiptBearingIntent {
                            owner: stab_id,
                            intent: Intent::PlaceLimit {
                                code: etf_id,
                                side: action.side,
                                price: LimitPrice::Fixed(action.price),
                                qty: action.qty,
                            },
                            account_ordinal: 0,
                            stock_ordinal: 0,
                        });
                    }
                }
            }
        }

        out
    }

    /// 日终结算：清空做市商盘口报价缓存，执行做市商一级市场实物申购/赎回闭环归拢，
    /// 并更新平准基金 20 日 EMA 锚定均价与当日预算计数。
    pub(super) fn on_etf_and_stabilization_day_end(&mut self) {
        if let Some(mm_state) = self.state.etf_market_maker.as_mut() {
            mm_state.last_quoted_iopv = None;
            mm_state.last_bid_price = None;
            mm_state.last_ask_price = None;
            mm_state.hedge_cooldown_ticks = 0;
        }
        // 日终静点自动执行做市商实物申购/赎回：凑齐完整 PCF 篮子即申购 ETF 补库存，超额 ETF 篮子即赎回成份股。
        if let (Some(mm_id), Some(target_inv)) = (
            self.special_account_id(AccountKind::EtfMarketMaker),
            self.state
                .etf_market_maker
                .as_ref()
                .map(|m| m.target_inventory),
        ) {
            let stock_ids: BTreeMap<StockCode, StockId> = self
                .state
                .setup
                .stocks
                .iter()
                .filter_map(|s| {
                    self.state
                        .stocks
                        .id(&s.code.0)
                        .map(|id| (s.code.clone(), id))
                })
                .collect();
            let creatable = match (
                self.state.etf_custody.as_ref(),
                self.state.accounts.get(&mm_id),
            ) {
                (Some(vault), Some(acc)) => vault.max_creatable_baskets(acc, &stock_ids),
                _ => 0,
            };
            if creatable > 0 {
                let _ = self.etf_create_baskets(mm_id, creatable);
            }
            let redeemable = match (
                self.state.etf_custody.as_ref(),
                self.state.accounts.get(&mm_id),
            ) {
                (Some(vault), Some(acc)) => {
                    let etf_sid = stock_ids.get(&vault.etf_code);
                    let etf_qty = etf_sid
                        .and_then(|sid| acc.position(sid))
                        .map_or(0, |p| p.qty());
                    let excess = etf_qty.saturating_sub(target_inv);
                    if vault.basket_unit_shares > 0 {
                        (excess / vault.basket_unit_shares).min(vault.issued_baskets())
                    } else {
                        0
                    }
                }
                _ => 0,
            };
            if redeemable > 0 {
                let _ = self.etf_redeem_baskets(mm_id, redeemable);
            }
        }
        let day_close = self
            .current_etf_iopv_from_markets()
            .map(|(_, iopv, _)| iopv);
        let stab_target_id = self
            .state
            .setup
            .stabilization_fund
            .as_ref()
            .and_then(|cfg| self.state.stocks.id(&cfg.target_code.0));
        let stab_snapshot = self
            .special_account_id(AccountKind::StabilizationFund)
            .and_then(|id| self.state.accounts.get(&id))
            .map(|acc| {
                let next_sellable = stab_target_id
                    .and_then(|tid| acc.position(&tid))
                    .map_or(0, |p| p.qty());
                (acc.cash(), next_sellable)
            });
        if let (Some(stab_state), Some(close), Some((next_cash, next_sellable))) = (
            self.state.stabilization_state.as_mut(),
            day_close,
            stab_snapshot,
        ) {
            stab_state.on_day_end(close, next_cash, next_sellable);
        }
    }
}
