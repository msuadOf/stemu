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
    backed_whole_baskets, calculate_iopv, calculate_pcf_iopv, calculate_premium_bp,
    compute_hedge_intents, compute_market_maker_quotes_with_book,
    compute_pass_through_constituent_buys, compute_pcf_arbitrage_intents,
    evaluate_stabilization_step, ConstituentPcfSnap, CustodyError, EtfCustodyVault, EtfMarketView,
    IopvConstituentInput, StabilizationFundView, StabilizationObservation, ARB_TRIGGER_BP,
};
use crate::money::Money;
use crate::orderbook::{AccountId, OrderId, Side};
use crate::runtime::drive::RuntimeDriver;
use crate::stock::StockId;
use crate::strategy::{Intent, LimitPrice};

use super::{GameSession, ReceiptBearingIntent, TradingPhase};

/// 按现行大 A 交易所单笔限价申报上限（主板/ETF 100 万股、创业板 30 万股）将大额套利单拆分为合规子单。
fn push_chunked_limit_orders(
    out: &mut Vec<ReceiptBearingIntent>,
    owner: AccountId,
    code: StockId,
    side: Side,
    price: Money,
    total_qty: u64,
    lot_size: u64,
    max_single_qty: u64,
) {
    let lot = lot_size.max(1);
    let max_chunk = ((max_single_qty.max(lot)) / lot) * lot;
    let mut remaining = (total_qty / lot) * lot;
    while remaining >= lot {
        let chunk = remaining.min(max_chunk);
        out.push(ReceiptBearingIntent {
            owner,
            intent: Intent::PlaceLimit {
                code,
                side,
                price: LimitPrice::Fixed(price),
                qty: chunk,
            },
            account_ordinal: 0,
            stock_ordinal: 0,
        });
        remaining -= chunk;
    }
}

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
        num_baskets: u64,
    ) -> Result<u64, CustodyError> {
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
        num_baskets: u64,
    ) -> Result<u64, CustodyError> {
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
                .map_or(0u64, |pos| u64::from(pos.qty()));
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
                let shares = pos.map_or(0u64, |p| u64::from(p.qty()));
                let sellable = pos.map_or(0u64, |p| u64::from(p.sellable()));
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

    /// 每 tick 市场步进前，为 ETF 做市商执行盘中实时实物申赎，并为做市商与平准基金生成经 `ExternalPlan` 注入的限价/撤单意图。
    pub(super) fn prepare_etf_and_stabilization_intents(
        &mut self,
        driver: &mut RuntimeDriver,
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

        let views = driver.world_public_views().to_vec();
        let Some(etf_pub) = views.get(etf_id.0 as usize) else {
            return Vec::new();
        };

        // 1. 计算实时 IOPV 与昨日收盘 IOPV（优先按真实 PCF 物理篮子精确计算）
        let mut iopv_inputs = Vec::with_capacity(etf_cfg.constituents.len());
        let mut prev_iopv_inputs = Vec::with_capacity(etf_cfg.constituents.len());
        let mut pcf_prices = BTreeMap::new();
        let mut pcf_prev_close_prices = BTreeMap::new();
        let mut stock_ids: BTreeMap<StockCode, StockId> = BTreeMap::new();
        stock_ids.insert(etf_cfg.etf_code.clone(), etf_id);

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
            let prev_close_cents = cpub.last_close.max(1);
            let price_cents = if cpub.last_price > 0 {
                cpub.last_price
            } else {
                prev_close_cents
            };
            let cur_money = Money::from_cents(price_cents);
            let prev_money = Money::from_cents(prev_close_cents);
            stock_ids.insert(item.code.clone(), cid);
            pcf_prices.insert(item.code.clone(), cur_money);
            pcf_prev_close_prices.insert(item.code.clone(), prev_money);
            iopv_inputs.push(IopvConstituentInput {
                weight_bp: item.weight_bp,
                base_price: cspec.initial_price,
                current_price: cur_money,
            });
            prev_iopv_inputs.push(IopvConstituentInput {
                weight_bp: item.weight_bp,
                base_price: cspec.initial_price,
                current_price: prev_money,
            });
        }

        let (iopv, prev_close_iopv) = if let Some(vault) = &self.state.etf_custody {
            let Ok(v) = calculate_pcf_iopv(&vault.pcf, vault.basket_unit_shares, &pcf_prices)
            else {
                return Vec::new();
            };
            let prev_v =
                calculate_pcf_iopv(&vault.pcf, vault.basket_unit_shares, &pcf_prev_close_prices)
                    .unwrap_or(v);
            (v, prev_v)
        } else {
            let Ok(v) = calculate_iopv(etf_spec.initial_price, &iopv_inputs) else {
                return Vec::new();
            };
            let prev_v = calculate_iopv(etf_spec.initial_price, &prev_iopv_inputs).unwrap_or(v);
            (v, prev_v)
        };
        let lot_size = u64::from(self.state.setup.config.lot_size);
        let etf_max_order_qty = u64::from(etf_spec.category.max_order_qty(false));
        let etf_lower = Money::from_cents(etf_pub.daily_lower_limit.max(1));
        let etf_upper = Money::from_cents(etf_pub.daily_upper_limit.max(1));
        let etf_best_bid = etf_pub.best_bid.filter(|&p| p > 0).map(Money::from_cents);
        let etf_best_ask = etf_pub.best_ask.filter(|&p| p > 0).map(Money::from_cents);

        let iopv_cents = i128::from(iopv.cents().max(1));
        let bid_premium_bp: i32 = etf_best_bid
            .map(|b| {
                let diff = i128::from(b.cents()) - iopv_cents;
                if diff > 0 {
                    ((diff * 10_000) / iopv_cents).min(i128::from(i32::MAX)) as i32
                } else {
                    0
                }
            })
            .unwrap_or(0);
        let ask_discount_bp: i32 = etf_best_ask
            .map(|a| {
                let diff = iopv_cents - i128::from(a.cents());
                if diff > 0 {
                    ((diff * 10_000) / iopv_cents).min(i128::from(i32::MAX)) as i32
                } else {
                    0
                }
            })
            .unwrap_or(0);

        let mm_id = self.special_account_id(AccountKind::EtfMarketMaker);
        let mut out = Vec::new();

        // 2. 统计做市商/基金公司在全部股票上的在途挂单占用，以及盘口非基金公司套利深度
        let mut mm_reserved_sell: BTreeMap<StockId, u64> = BTreeMap::new();
        let mut mm_reserved_buy_cents: i128 = 0;
        let mut arb_bid_depth: u64 = 0;
        let mut arb_ask_depth: u64 = 0;
        if let Some(mm_account_id) = mm_id {
            for (&sid, mirror) in &self.state.desk_book_mirror {
                for &(owner, side, price, qty, _, _, _) in &mirror.orders {
                    let qty_u64 = u64::from(qty);
                    if owner == mm_account_id {
                        match side {
                            Side::Sell => {
                                *mm_reserved_sell.entry(sid).or_insert(0) += qty_u64;
                            }
                            Side::Buy => {
                                let est =
                                    i128::from(price.cents().max(0)) * i128::from(qty_u64) * 1005
                                        / 1000
                                        + i128::from(qty_u64);
                                mm_reserved_buy_cents += est;
                            }
                        }
                    } else if sid == etf_id {
                        if side == Side::Buy && price.cents() > iopv.cents() {
                            arb_bid_depth = arb_bid_depth.saturating_add(qty_u64);
                        } else if side == Side::Sell && price.cents() < iopv.cents() {
                            arb_ask_depth = arb_ask_depth.saturating_add(qty_u64);
                        }
                    }
                }
            }
        }

        let float_by_code: BTreeMap<StockCode, u64> = self
            .state
            .setup
            .stocks
            .iter()
            .map(|s| (s.code.clone(), u64::from(s.float_shares)))
            .collect();

        // 3. 连续竞价期：基金公司代持代管实时入库、按需扩容铸造、按需缩容注销与零现金预释放
        if matches!(phase, TradingPhase::Continuous) {
            if let (Some(mm_account_id), Some(target_inv)) = (
                mm_id,
                self.state
                    .etf_market_maker
                    .as_ref()
                    .map(|m| m.target_inventory),
            ) {
                // 3a. 识别涨停封死 / 跌停封死的成份股
                let mut limit_up_blocked: BTreeMap<StockCode, Money> = BTreeMap::new();
                let mut limit_down_blocked_count: usize = 0;
                for item in &etf_cfg.constituents {
                    if let Some(&cid) = stock_ids.get(&item.code) {
                        if let Some(cpub) = views.get(cid.0 as usize) {
                            let upper = cpub.daily_upper_limit.max(1);
                            let lower = cpub.daily_lower_limit.max(1);
                            let no_ask = cpub.best_ask.is_none_or(|p| p <= 0);
                            let at_upper = cpub.last_price >= upper
                                || cpub.best_bid.is_some_and(|b| b >= upper);
                            if no_ask && at_upper {
                                limit_up_blocked
                                    .insert(item.code.clone(), Money::from_cents(upper));
                            }
                            let no_bid = cpub.best_bid.is_none_or(|p| p <= 0);
                            let at_lower = cpub.last_price <= lower
                                || cpub.best_ask.is_some_and(|a| a <= lower);
                            if no_bid && at_lower {
                                limit_down_blocked_count += 1;
                            }
                        }
                    }
                }
                let all_limit_up_blocked = !etf_cfg.constituents.is_empty()
                    && limit_up_blocked.len() >= etf_cfg.constituents.len();
                let all_limit_down_blocked = !etf_cfg.constituents.is_empty()
                    && limit_down_blocked_count >= etf_cfg.constituents.len();

                // 3b. 非折价卖股阶段：将已用买方申购款买回的自由成份股实时入库锁仓，冲减待买缺口
                if ask_discount_bp < ARB_TRIGGER_BP {
                    if let (Some(vault), Some(acc)) = (
                        self.state.etf_custody.as_mut(),
                        self.state.accounts.get_mut(&mm_account_id),
                    ) {
                        if let Ok(transfers) =
                            vault.deposit_constituents_to_vault(acc, &stock_ids, &mm_reserved_sell)
                        {
                            if !transfers.is_empty() {
                                driver
                                    .apply_etf_in_kind_transfer(mm_account_id, &transfers, 0)
                                    .expect("基金公司专户必须已注册在 RuntimeDriver 名册中");
                            }
                        }
                    }
                }

                // 3c. 纯实物申购（若账户已攒齐整篮子自由成份股，直接实物申购铸造 ETF）
                let creatable_physical = match (
                    self.state.etf_custody.as_ref(),
                    self.state.accounts.get(&mm_account_id),
                ) {
                    (Some(vault), Some(acc)) => {
                        let mm_etf_qty = u64::from(acc.position(&etf_id).map_or(0, |p| p.qty()));
                        if bid_premium_bp > 0 || mm_etf_qty < target_inv {
                            vault.max_creatable_baskets_excluding_reserved(
                                acc,
                                &stock_ids,
                                &mm_reserved_sell,
                            )
                        } else {
                            0
                        }
                    }
                    _ => 0,
                };
                if creatable_physical > 0 {
                    if let (Some(vault), Some(acc)) = (
                        self.state.etf_custody.as_mut(),
                        self.state.accounts.get_mut(&mm_account_id),
                    ) {
                        if let Ok((_, transfers)) =
                            vault.create_baskets_with_transfers(acc, creatable_physical, &stock_ids)
                        {
                            driver
                                .apply_etf_in_kind_transfer(mm_account_id, &transfers, 0)
                                .expect("基金公司专户必须已注册在 RuntimeDriver 名册中");
                        }
                    }
                }

                // 3d. 基金公司代持代管实时扩容铸造（零自有资金池、零自有底仓）：
                //     只要盘口存在溢价买盘（或常规卖一流动性不足）且并非全部成份股封死涨停，
                //     按买盘需求即时扩容铸造 ETF 交付买方，收到买方现金后立刻按市值比例扫货买齐成份股入库。
                if !all_limit_up_blocked {
                    let mint_baskets = match (
                        self.state.etf_custody.as_ref(),
                        self.state.accounts.get(&mm_account_id),
                    ) {
                        (Some(vault), Some(acc)) if vault.basket_unit_shares > 0 => {
                            let sellable_etf =
                                u64::from(acc.position(&etf_id).map_or(0, |p| p.sellable()));
                            let reserved_etf = mm_reserved_sell.get(&etf_id).copied().unwrap_or(0);
                            let avail_sell = sellable_etf.saturating_sub(reserved_etf);
                            // 做市商零自有库存：只有 ETF 盘口存在真实溢价买单时才铸造，
                            // 且仅铸造买单深度能对应的整篮；无买单或凑不满一整篮则不铸造。
                            let desired_sell = if bid_premium_bp >= ARB_TRIGGER_BP {
                                arb_bid_depth
                            } else {
                                0
                            };
                            if avail_sell < desired_sell {
                                let shortfall = desired_sell - avail_sell;
                                let need =
                                    backed_whole_baskets(shortfall, vault.basket_unit_shares, 100);
                                let mut max_headroom: u64 = u64::MAX;
                                for comp in &vault.pcf {
                                    let max_float =
                                        float_by_code.get(&comp.code).copied().unwrap_or(0);
                                    let locked = vault
                                        .locked_constituents
                                        .get(&comp.code)
                                        .copied()
                                        .unwrap_or(0);
                                    let sub = vault
                                        .substituted_constituents
                                        .get(&comp.code)
                                        .copied()
                                        .unwrap_or(0);
                                    let remain =
                                        max_float.saturating_sub(locked.saturating_add(sub));
                                    max_headroom =
                                        max_headroom.min(remain / comp.shares_per_basket.max(1));
                                }
                                let max_js_safe_headroom = (crate::orderbook::js_safe_u64::MAX
                                    .saturating_sub(vault.issued_shares))
                                    / vault.basket_unit_shares;
                                need.min(max_headroom).min(max_js_safe_headroom)
                            } else {
                                0
                            }
                        }
                        _ => 0,
                    };
                    if mint_baskets > 0 {
                        if let (Some(vault), Some(acc)) = (
                            self.state.etf_custody.as_mut(),
                            self.state.accounts.get_mut(&mm_account_id),
                        ) {
                            if let Ok((_, transfers)) = vault.mint_pass_through_baskets(
                                acc,
                                mint_baskets,
                                &stock_ids,
                                &float_by_code,
                            ) {
                                driver
                                    .apply_etf_in_kind_transfer(mm_account_id, &transfers, 0)
                                    .expect("基金公司专户必须已注册在 RuntimeDriver 名册中");
                            }
                        }
                    }
                }

                // 3e. 基金公司实时缩容注销：
                //     - 折价套利收到 ETF 份额后立即注销缩容并释放成份股卖出；
                //     - 溢价消失后，若通道账户残留多余未成交扩容份额，立刻注销归零。
                let redeemable = match (
                    self.state.etf_custody.as_ref(),
                    self.state.accounts.get(&mm_account_id),
                ) {
                    (Some(vault), Some(acc)) => {
                        let mm_etf_qty = u64::from(acc.position(&etf_id).map_or(0, |p| p.qty()));
                        let reserved_etf = mm_reserved_sell.get(&etf_id).copied().unwrap_or(0);
                        let free_etf = mm_etf_qty.saturating_sub(reserved_etf);
                        let max_burnable = vault.issued_baskets().saturating_sub(1);
                        if vault.basket_unit_shares == 0 || max_burnable == 0 {
                            0
                        } else if ask_discount_bp >= ARB_TRIGGER_BP {
                            (free_etf / vault.basket_unit_shares)
                                .min(50)
                                .min(max_burnable)
                        } else if bid_premium_bp == 0 || arb_bid_depth == 0 {
                            let keep = target_inv.max(vault.basket_unit_shares);
                            if free_etf >= keep.saturating_add(vault.basket_unit_shares) {
                                ((free_etf - keep) / vault.basket_unit_shares)
                                    .min(50)
                                    .min(max_burnable)
                            } else {
                                0
                            }
                        } else {
                            0
                        }
                    }
                    _ => 0,
                };
                if redeemable > 0 {
                    if let (Some(vault), Some(acc)) = (
                        self.state.etf_custody.as_mut(),
                        self.state.accounts.get_mut(&mm_account_id),
                    ) {
                        if let Ok((_, cash_refund, transfers)) = vault
                            .redeem_baskets_with_transfers(acc, redeemable, &stock_ids, &pcf_prices)
                        {
                            driver
                                .apply_etf_in_kind_transfer(mm_account_id, &transfers, cash_refund)
                                .expect("基金公司专户必须已注册在 RuntimeDriver 名册中");
                        }
                    }
                }

                // 3f. 零自有现金折价缩容预释放：
                //     当盘口存在折价卖盘（卖一 < IOPV）但基金公司账户现金不足以承接时，
                //     先从托管专户释放锁仓成份股到通道账户，立刻在股票市场卖出回笼现金，再用现金买回并注销折价 ETF。
                if ask_discount_bp >= ARB_TRIGGER_BP && arb_ask_depth > 0 && !all_limit_down_blocked
                {
                    let release_baskets = match (
                        self.state.etf_custody.as_ref(),
                        self.state.accounts.get(&mm_account_id),
                    ) {
                        (Some(vault), Some(acc))
                            if vault.basket_unit_shares > 0 && vault.issued_baskets() > 1 =>
                        {
                            let free_cash =
                                (i128::from(acc.cash().cents()) - mm_reserved_buy_cents).max(0);
                            let mut held_comp_val: i128 = 0;
                            let mut max_locked_baskets: u64 =
                                vault.issued_baskets().saturating_sub(1);
                            for comp in &vault.pcf {
                                if let Some(&cid) = stock_ids.get(&comp.code) {
                                    let sellable_c = acc.position(&cid).map_or(0, |p| p.sellable());
                                    let px =
                                        pcf_prices.get(&comp.code).map_or(1, |m| m.cents().max(1));
                                    held_comp_val = held_comp_val
                                        .saturating_add(i128::from(sellable_c) * i128::from(px));
                                }
                                let locked = vault
                                    .locked_constituents
                                    .get(&comp.code)
                                    .copied()
                                    .unwrap_or(0);
                                max_locked_baskets =
                                    max_locked_baskets.min(locked / comp.shares_per_basket.max(1));
                            }
                            let need_cash = i128::from(arb_ask_depth) * iopv_cents;
                            let shortfall =
                                need_cash.saturating_sub(free_cash.saturating_add(held_comp_val));
                            let basket_val =
                                (i128::from(vault.basket_unit_shares) * iopv_cents).max(1);
                            if shortfall > 0 && max_locked_baskets > 0 {
                                let raw =
                                    ((shortfall + basket_val - 1) / basket_val).min(20) as u64;
                                raw.min(max_locked_baskets)
                            } else {
                                0
                            }
                        }
                        _ => 0,
                    };
                    if release_baskets > 0 {
                        if let (Some(vault), Some(acc)) = (
                            self.state.etf_custody.as_mut(),
                            self.state.accounts.get_mut(&mm_account_id),
                        ) {
                            if let Ok(transfers) = vault.release_constituents_for_redemption(
                                acc,
                                release_baskets,
                                &stock_ids,
                                &pcf_prices,
                            ) {
                                driver
                                    .apply_etf_in_kind_transfer(mm_account_id, &transfers, 0)
                                    .expect("基金公司专户必须已注册在 RuntimeDriver 名册中");
                            }
                        }
                    }
                }
            }
        }

        // 4. ETF 做市商双边报价（含折溢价套利放量）与成份股 PCF 精确双向套利对冲
        if let (Some(mm_account_id), Some(mm_state)) = (mm_id, self.state.etf_market_maker.as_mut())
        {
            if let Some(mm_acc) = self.state.accounts.get(&mm_account_id) {
                let raw_cash_cents = i128::from(mm_acc.cash().cents());
                let free_cash_cents = (raw_cash_cents - mm_reserved_buy_cents).max(0);
                let mm_free_cash =
                    Money::from_cents(free_cash_cents.min(i128::from(i64::MAX)) as i64);

                let mm_pos = mm_acc.position(&etf_id);
                let mm_qty = u64::from(mm_pos.map_or(0, |p| p.qty()));
                let mm_sellable_etf = u64::from(mm_pos.map_or(0, |p| p.sellable()));

                let active_mm_orders: Vec<(OrderId, Side, Money, u64)> = self
                    .state
                    .desk_book_mirror
                    .get(&etf_id)
                    .map(|mirror| {
                        mirror
                            .orders
                            .iter()
                            .filter(|(owner, _, _, _, _, _, _)| *owner == mm_account_id)
                            .map(|(_, side, price, qty, serial, _, _)| {
                                (OrderId(*serial), *side, *price, u64::from(*qty))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let reserved_sell_etf: u64 = active_mm_orders
                    .iter()
                    .filter(|(_, side, _, _)| *side == Side::Sell)
                    .map(|(_, _, _, qty)| *qty)
                    .sum();
                let active_bid_qty: u64 = active_mm_orders
                    .iter()
                    .filter(|(_, side, _, _)| *side == Side::Buy)
                    .map(|(_, _, _, qty)| *qty)
                    .sum();
                let available_sell_etf = mm_sellable_etf.saturating_sub(reserved_sell_etf);

                let plan = compute_market_maker_quotes_with_book(
                    &etf_cfg,
                    mm_state.target_inventory,
                    iopv,
                    mm_qty,
                    available_sell_etf,
                    mm_free_cash,
                    etf_lower,
                    etf_upper,
                    etf_best_bid,
                    etf_best_ask,
                    arb_bid_depth,
                    arb_ask_depth,
                    lot_size,
                );

                let target_bid_price = plan.bid.map(|(p, _)| p);
                let target_ask_price = plan.ask.map(|(p, _)| p);
                let target_bid_qty = plan.bid.map_or(0, |(_, q)| q);
                let target_ask_qty = plan.ask.map_or(0, |(_, q)| q);
                let has_bid_resting = active_bid_qty > 0;
                let has_ask_resting = reserved_sell_etf > 0;

                // 盘口价差变化、存在任意有利可图的折溢价（买一 > IOPV 或卖一 < IOPV）、某边被打空或套利放量需要显著增大挂单量时立即撤旧重挂
                let has_profitable_arb = etf_best_bid.is_some_and(|b| b.cents() > iopv.cents())
                    || etf_best_ask.is_some_and(|a| a.cents() > 0 && a.cents() < iopv.cents());
                let quote_stale = has_profitable_arb
                    || mm_state.last_bid_price != target_bid_price
                    || mm_state.last_ask_price != target_ask_price
                    || (target_bid_price.is_some() && !has_bid_resting)
                    || (target_ask_price.is_some() && !has_ask_resting)
                    || (target_ask_qty > 0 && reserved_sell_etf < target_ask_qty / 2)
                    || (target_bid_qty > 0 && active_bid_qty < target_bid_qty / 2);

                let mut cash_after_etf_quote = free_cash_cents;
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
                            let est_cost =
                                i128::from(bid_price.cents()) * i128::from(bid_qty) * 1005 / 1000
                                    + i128::from(bid_qty);
                            cash_after_etf_quote = cash_after_etf_quote.saturating_sub(est_cost);
                            push_chunked_limit_orders(
                                &mut out,
                                mm_account_id,
                                etf_id,
                                Side::Buy,
                                bid_price,
                                bid_qty,
                                lot_size,
                                etf_max_order_qty,
                            );
                            // 连续竞价期在外侧 1 分处加挂二档 2x 厚度护城河买单，防止散户/游资常规单打穿盘口扎针
                            if matches!(phase, TradingPhase::Continuous)
                                && bid_price.cents() > etf_lower.cents()
                            {
                                let bid2_price = Money::from_cents(bid_price.cents() - 1);
                                let bid2_target = etf_cfg.quote_order_qty.saturating_mul(2);
                                let unit2 = i128::from(bid2_price.cents()) * 1005 / 1000 + 1;
                                let max_aff2 = (cash_after_etf_quote.max(0) / unit2)
                                    .min(i128::from(crate::orderbook::js_safe_u64::MAX))
                                    as u64;
                                let bid2_qty = (bid2_target.min(max_aff2) / lot_size) * lot_size;
                                if bid2_qty >= lot_size {
                                    cash_after_etf_quote = cash_after_etf_quote
                                        .saturating_sub(i128::from(bid2_qty) * unit2);
                                    push_chunked_limit_orders(
                                        &mut out,
                                        mm_account_id,
                                        etf_id,
                                        Side::Buy,
                                        bid2_price,
                                        bid2_qty,
                                        lot_size,
                                        etf_max_order_qty,
                                    );
                                }
                            }
                        }
                    }
                    if !has_ask_resting || matches!(phase, TradingPhase::Continuous) {
                        if let Some((ask_price, ask_qty)) = plan.ask {
                            push_chunked_limit_orders(
                                &mut out,
                                mm_account_id,
                                etf_id,
                                Side::Sell,
                                ask_price,
                                ask_qty,
                                lot_size,
                                etf_max_order_qty,
                            );
                            // 连续竞价期在外侧 1 分处加挂二档 2x 厚度护城河卖单，防止情绪追高轻易拉飞脱离 IOPV
                            if matches!(phase, TradingPhase::Continuous)
                                && ask_price.cents() < etf_upper.cents()
                            {
                                let ask2_price = Money::from_cents(ask_price.cents() + 1);
                                let remain_sell = available_sell_etf.saturating_sub(ask_qty);
                                let ask2_target = etf_cfg.quote_order_qty.saturating_mul(2);
                                let ask2_qty = (ask2_target.min(remain_sell) / lot_size) * lot_size;
                                if ask2_qty >= lot_size {
                                    push_chunked_limit_orders(
                                        &mut out,
                                        mm_account_id,
                                        etf_id,
                                        Side::Sell,
                                        ask2_price,
                                        ask2_qty,
                                        lot_size,
                                        etf_max_order_qty,
                                    );
                                }
                            }
                        }
                    }
                    mm_state.last_quoted_iopv = Some(iopv);
                    mm_state.last_bid_price = target_bid_price;
                    mm_state.last_ask_price = target_ask_price;
                }

                // 成份股代持建仓与 PCF 精确双向套利对冲（连续竞价期：有待买缺口或折溢价时无冷却立即触发）
                if matches!(phase, TradingPhase::Continuous) && etf_cfg.hedging_enabled {
                    let has_pending_sub = self
                        .state
                        .etf_custody
                        .as_ref()
                        .is_some_and(|v| !v.substituted_constituents.is_empty());
                    let urgent_arb = bid_premium_bp >= ARB_TRIGGER_BP
                        || ask_discount_bp >= ARB_TRIGGER_BP
                        || has_pending_sub;
                    if !urgent_arb && mm_state.hedge_cooldown_ticks > 0 {
                        mm_state.hedge_cooldown_ticks -= 1;
                    } else {
                        let cash_for_hedge = Money::from_cents(
                            cash_after_etf_quote.clamp(0, i128::from(i64::MAX)) as i64,
                        );
                        let hedges = if let Some(vault) = &self.state.etf_custody {
                            let mut pcf_snaps = Vec::with_capacity(vault.pcf.len());
                            let mut owed_by_code: BTreeMap<StockCode, u64> = BTreeMap::new();
                            let mut total_sellable_comp: u64 = 0;
                            for comp in &vault.pcf {
                                let Some(&cid) = stock_ids.get(&comp.code) else {
                                    continue;
                                };
                                let Some(cpub) = views.get(cid.0 as usize) else {
                                    continue;
                                };
                                let px = if cpub.last_price > 0 {
                                    Money::from_cents(cpub.last_price)
                                } else {
                                    Money::from_cents(cpub.last_close.max(1))
                                };
                                let pos = mm_acc.position(&cid);
                                let held = u64::from(pos.map_or(0, |p| p.qty()));
                                let reserved_c = mm_reserved_sell.get(&cid).copied().unwrap_or(0);
                                let sellable_c = u64::from(pos.map_or(0, |p| p.sellable()))
                                    .saturating_sub(reserved_c);
                                total_sellable_comp =
                                    total_sellable_comp.saturating_add(sellable_c);
                                let sub = vault
                                    .substituted_constituents
                                    .get(&comp.code)
                                    .copied()
                                    .unwrap_or(0);
                                let unsold_equiv = if vault.basket_unit_shares > 0 {
                                    ((u128::from(mm_qty) * u128::from(comp.shares_per_basket))
                                        / u128::from(vault.basket_unit_shares))
                                    .min(u128::from(u64::MAX))
                                        as u64
                                } else {
                                    0
                                };
                                let net_owed = sub.saturating_sub(unsold_equiv);
                                if net_owed > 0 {
                                    owed_by_code.insert(comp.code.clone(), net_owed);
                                }
                                pcf_snaps.push(ConstituentPcfSnap {
                                    code: comp.code.clone(),
                                    shares_per_basket: comp.shares_per_basket,
                                    last_price: px,
                                    best_bid: cpub
                                        .best_bid
                                        .filter(|&p| p > 0)
                                        .map(Money::from_cents),
                                    best_ask: cpub
                                        .best_ask
                                        .filter(|&p| p > 0)
                                        .map(Money::from_cents),
                                    lower_limit: Money::from_cents(cpub.daily_lower_limit.max(1)),
                                    upper_limit: Money::from_cents(cpub.daily_upper_limit.max(1)),
                                    held_shares: held,
                                    sellable_shares: sellable_c,
                                });
                            }
                            let pass_through_buys = if !owed_by_code.is_empty()
                                && cash_for_hedge.cents() > 0
                                && (ask_discount_bp < ARB_TRIGGER_BP || total_sellable_comp == 0)
                            {
                                compute_pass_through_constituent_buys(
                                    cash_for_hedge,
                                    &pcf_snaps,
                                    &owed_by_code,
                                    lot_size,
                                )
                            } else {
                                Vec::new()
                            };
                            if !pass_through_buys.is_empty() {
                                pass_through_buys
                            } else {
                                compute_pcf_arbitrage_intents(
                                    &etf_cfg,
                                    mm_state.target_inventory,
                                    mm_qty,
                                    iopv,
                                    etf_best_bid,
                                    etf_best_ask,
                                    arb_bid_depth,
                                    cash_for_hedge,
                                    vault.basket_unit_shares,
                                    &pcf_snaps,
                                    lot_size,
                                )
                            }
                        } else {
                            let mut hedge_snaps = Vec::with_capacity(etf_cfg.constituents.len());
                            for item in &etf_cfg.constituents {
                                let Some(&cid) = stock_ids.get(&item.code) else {
                                    continue;
                                };
                                let Some(cpub) = views.get(cid.0 as usize) else {
                                    continue;
                                };
                                let px = if cpub.last_price > 0 {
                                    Money::from_cents(cpub.last_price)
                                } else {
                                    Money::from_cents(cpub.last_close.max(1))
                                };
                                let reserved_c = mm_reserved_sell.get(&cid).copied().unwrap_or(0);
                                let sellable_c =
                                    u64::from(mm_acc.position(&cid).map_or(0, |p| p.sellable()))
                                        .saturating_sub(reserved_c);
                                hedge_snaps.push(ConstituentHedgeSnap {
                                    code: item.code.clone(),
                                    weight_bp: item.weight_bp,
                                    last_price: px,
                                    lower_limit: Money::from_cents(cpub.daily_lower_limit.max(1)),
                                    upper_limit: Money::from_cents(cpub.daily_upper_limit.max(1)),
                                    sellable_shares: sellable_c,
                                });
                            }
                            compute_hedge_intents(
                                &etf_cfg,
                                mm_state.target_inventory,
                                mm_qty,
                                iopv,
                                cash_for_hedge,
                                &hedge_snaps,
                                lot_size,
                            )
                        };

                        // 智能增量同步成份股对冲挂单：方向与价格已对齐的挂单直接保留（不“挂一拍撤一拍”），
                        // 仅撤销方向或价格过时的挂单，并按各板块大 A 单笔上限拆单补足剩余量。
                        let hedge_by_code: BTreeMap<&StockCode, &crate::etf::HedgeIntent> =
                            hedges.iter().map(|h| (&h.code, h)).collect();
                        let mut resting_aligned_qty: BTreeMap<StockId, u64> = BTreeMap::new();

                        for item in &etf_cfg.constituents {
                            let Some(&cid) = stock_ids.get(&item.code) else {
                                continue;
                            };
                            let desired = hedge_by_code.get(&item.code).copied();
                            if let Some(mirror) = self.state.desk_book_mirror.get(&cid) {
                                for &(owner, side, price, qty, serial, _, _) in &mirror.orders {
                                    if owner != mm_account_id {
                                        continue;
                                    }
                                    let aligned =
                                        desired.is_some_and(|h| h.side == side && h.price == price);
                                    if aligned {
                                        *resting_aligned_qty.entry(cid).or_insert(0) +=
                                            u64::from(qty);
                                    } else {
                                        out.push(ReceiptBearingIntent {
                                            owner: mm_account_id,
                                            intent: Intent::Cancel {
                                                code: cid,
                                                id: OrderId(serial),
                                            },
                                            account_ordinal: 0,
                                            stock_ordinal: 0,
                                        });
                                    }
                                }
                            }
                        }

                        if !hedges.is_empty() {
                            if !urgent_arb {
                                let cd = ((self.state.setup.ticks_per_day / 1000).max(1)) as u32;
                                mm_state.hedge_cooldown_ticks = cd;
                            } else {
                                mm_state.hedge_cooldown_ticks = 0;
                            }
                            for hedge in hedges {
                                let Some(&cid) = stock_ids.get(&hedge.code) else {
                                    continue;
                                };
                                let max_single_qty = u64::from(
                                    self.state
                                        .setup
                                        .stocks
                                        .iter()
                                        .find(|s| s.code == hedge.code)
                                        .map_or(1_000_000, |s| s.category.max_order_qty(false)),
                                );
                                let already_resting =
                                    resting_aligned_qty.get(&cid).copied().unwrap_or(0);
                                let add_qty = if hedge.side == Side::Buy {
                                    hedge.qty.saturating_sub(already_resting)
                                } else {
                                    // 卖单在 compute_pcf_arbitrage_intents 中已扣除 reserved_sell，故直接发增量
                                    hedge.qty
                                };
                                // 涨停价买单只吃盘口真实卖盘深度，绝不在涨停价挂超出卖盘的剩余买单：
                                // 否则剩余部分会形成巨额虚假封单，下一拍该股被判为“封死涨停”后又被整笔撤掉，
                                // 盘口封单出现“一拍有、一拍无”的闪烁。
                                let at_upper = views.get(cid.0 as usize).is_some_and(|v| {
                                    hedge.price.cents() >= v.daily_upper_limit.max(1)
                                });
                                let add_qty = if hedge.side == Side::Buy && at_upper {
                                    let ask_depth: u64 =
                                        self.state.desk_book_mirror.get(&cid).map_or(0, |m| {
                                            m.orders
                                                .iter()
                                                .filter(|(owner, side, price, ..)| {
                                                    *owner != mm_account_id
                                                        && *side == Side::Sell
                                                        && price.cents() <= hedge.price.cents()
                                                })
                                                .map(|(_, _, _, qty, ..)| u64::from(*qty))
                                                .sum()
                                        });
                                    add_qty.min(ask_depth) / lot_size * lot_size
                                } else {
                                    add_qty
                                };
                                if add_qty >= lot_size {
                                    push_chunked_limit_orders(
                                        &mut out,
                                        mm_account_id,
                                        cid,
                                        hedge.side,
                                        hedge.price,
                                        add_qty,
                                        lot_size,
                                        max_single_qty,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. 平准基金（国家队）连续比例式逆周期平抑控制：
        //    - 连续竞价期：按涨跌幅比例平滑承接/释放，跌得少买得少、跌得多买得多，涨得少卖得少、涨得多卖得多；
        //    - 开盘集合竞价期：若盘口参考价/IOPV 相对昨收出现显著跳空（如跌停低开），同样按比例挂单平抑开盘缺口；
        //    - 所有大额委托均按大 A 单笔 100 万股上限自动拆单，避免超限被拒。
        if matches!(phase, TradingPhase::CallAuction | TradingPhase::Continuous) {
            if let (Some(stab_cfg), Some(stab_id), Some(stab_state)) = (
                self.state.setup.stabilization_fund.clone(),
                self.special_account_id(AccountKind::StabilizationFund),
                self.state.stabilization_state.as_mut(),
            ) {
                if let Some(stab_acc) = self.state.accounts.get(&stab_id) {
                    let pos = stab_acc.position(&etf_id);
                    let total_shares = u64::from(pos.map_or(0, |p| p.qty()));
                    // 扣除平准基金在 ETF 上的在途挂单占用，防止重复占用资金或超卖；
                    // 同时记录在途买单编号与价格，连续竞价发新托底单前撤掉滞后低价买单以释放资金。
                    let mut stab_reserved_sell: u64 = 0;
                    let mut stab_reserved_buy_cents: i128 = 0;
                    let mut stab_resting_buys: Vec<(u64, Money)> = Vec::new();
                    let mut stab_resting_sells: Vec<(u64, Money)> = Vec::new();
                    if let Some(mirror) = self.state.desk_book_mirror.get(&etf_id) {
                        for &(owner, side, price, qty, serial, _, _) in &mirror.orders {
                            if owner != stab_id {
                                continue;
                            }
                            match side {
                                Side::Sell => {
                                    stab_resting_sells.push((serial, price));
                                    stab_reserved_sell =
                                        stab_reserved_sell.saturating_add(u64::from(qty));
                                }
                                Side::Buy => {
                                    stab_resting_buys.push((serial, price));
                                    stab_reserved_buy_cents +=
                                        i128::from(price.cents().max(0)) * i128::from(qty) * 1005
                                            / 1000
                                            + i128::from(qty);
                                }
                            }
                        }
                    }
                    let sellable = u64::from(pos.map_or(0, |p| p.sellable()))
                        .saturating_sub(stab_reserved_sell);
                    let free_cash_cents = (i128::from(stab_acc.cash().cents())
                        - stab_reserved_buy_cents)
                        .max(0)
                        .min(i128::from(i64::MAX)) as i64;
                    let avg_cost = pos.and_then(|p| p.cost_price());
                    // 平准基金救的是大盘指数（实体成份股系统性暴跌），而非 ETF 二级市场高溢价炒作泡沫：
                    // 统一以「昨日收盘 IOPV」作为基准，与「当日实时 IOPV」（或盘口折价跌破 IOPV 的成交价）同口径比较。
                    let prev_close = prev_close_iopv;
                    let observed_price = if etf_pub.last_price > 0 && etf_pub.last_price < iopv.cents() {
                        Money::from_cents(etf_pub.last_price)
                    } else {
                        iopv
                    };
                    // 集合竞价期仅在出现明显跳空（>= 1.5%）且尚无在途平抑单时出手一次，避免开盘前耗尽全日预算
                    let allow_this_tick = if matches!(phase, TradingPhase::CallAuction) {
                        let gap_bp = ((observed_price.cents() - prev_close.cents()).abs() * 10_000)
                            / prev_close.cents().max(1);
                        gap_bp >= 150 && stab_resting_buys.is_empty() && stab_reserved_sell == 0
                    } else {
                        true
                    };
                    if allow_this_tick {
                        // 有限资金波段间停顿观察窗口（约 8 分钟）：1 分钟/tick 停 8 拍，1 秒/tick 停 480 拍；
                        // 无限资金模式下 `evaluate_stabilization_step` 内部直接忽略停顿，每拍均可护盘。
                        let cooldown_ticks = ((self.state.setup.ticks_per_day / 32).max(6)) as u32;
                        let obs = StabilizationObservation {
                            observed_price,
                            prev_close,
                            lower_limit: etf_lower,
                            upper_limit: etf_upper,
                            best_bid: etf_pub.best_bid.filter(|&p| p > 0).map(Money::from_cents),
                            best_ask: etf_pub.best_ask.filter(|&p| p > 0).map(Money::from_cents),
                            available_cash: Money::from_cents(free_cash_cents),
                            total_shares,
                            sellable_shares: sellable,
                            avg_cost,
                            lot_size,
                            cooldown_ticks,
                        };
                        let decision = evaluate_stabilization_step(&stab_cfg, stab_state, obs);
                        if let Some(action) = decision.action {
                            if matches!(phase, TradingPhase::Continuous) {
                                if action.side == Side::Buy {
                                    for &(serial, price) in &stab_resting_buys {
                                        if price.cents() < action.price.cents() {
                                            out.push(ReceiptBearingIntent {
                                                owner: stab_id,
                                                intent: Intent::Cancel {
                                                    code: etf_id,
                                                    id: OrderId(serial),
                                                },
                                                account_ordinal: 0,
                                                stock_ordinal: 0,
                                            });
                                        }
                                    }
                                } else {
                                    for &(serial, price) in &stab_resting_sells {
                                        if price.cents() > action.price.cents() {
                                            out.push(ReceiptBearingIntent {
                                                owner: stab_id,
                                                intent: Intent::Cancel {
                                                    code: etf_id,
                                                    id: OrderId(serial),
                                                },
                                                account_ordinal: 0,
                                                stock_ordinal: 0,
                                            });
                                        }
                                    }
                                }
                            }
                            push_chunked_limit_orders(
                                &mut out,
                                stab_id,
                                etf_id,
                                action.side,
                                action.price,
                                action.qty,
                                lot_size,
                                etf_max_order_qty,
                            );
                        }
                    }
                }
            }
        }

        out
    }

    /// 日终结算：清空做市商盘口报价缓存，并更新平准基金 20 日 EMA 锚定均价与当日预算计数。
    ///
    /// 说明：做市商一级市场实物申购/赎回已在连续竞价期每拍实时执行并原子同步至 `RuntimeDriver`
    /// 的组内权威账户，避免日终单边修改 `session.state.accounts` 造成跨日账户分歧。
    pub(super) fn on_etf_and_stabilization_day_end(&mut self) {
        if let Some(mm_state) = self.state.etf_market_maker.as_mut() {
            mm_state.last_quoted_iopv = None;
            mm_state.last_bid_price = None;
            mm_state.last_ask_price = None;
            mm_state.hedge_cooldown_ticks = 0;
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
                let next_sellable = u64::from(
                    stab_target_id
                        .and_then(|tid| acc.position(&tid))
                        .map_or(0, |p| p.qty()),
                );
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
