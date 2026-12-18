//! 宽基 ETF 基金托管专户（Custody Vault）与一级市场实物申购/赎回（In-Kind Creation/Redemption）。
//!
//! 核心金融守恒设计（对应上交所/深交所单市场/宽基 ETF 实物申赎机制）：
//! - 每一份流通在外的 ETF 份额均 100% 由托管专户中真实锁仓的成份股篮子（PCF）足额抵押；
//! - 开局初始 ETF 份额由成份股初始流通盘划转入托管专户铸造，绝不凭空创造股权；
//! - 申购（Creation）扣减授权参与商/做市商成份股 → 锁仓入托管专户 → 铸造等额篮子 ETF，零现金变动；
//! - 赎回（Redemption）扣减 ETF → 托管专户注销 → 释放对应成份股，零现金变动；
//! - 生产路径仅执行 O(k) 原子整数划转（k 为成份股数量），不引入全市场扫描开销。

use std::collections::BTreeMap;

use thiserror::Error;

use crate::account::{Account, AccountError, StockCode, StockId};
use crate::etf::{EtfConstituentWeight, ETF_WEIGHT_TOTAL_BP};
use crate::money::{Money, MoneyError};

/// 默认 1 个标准申赎篮子对应的 ETF 份额（100 万份，与 A 股主流沪深 300 ETF 申赎篮子量级一致）。
pub const DEFAULT_BASKET_UNIT_SHARES: u64 = 1_000_000;

/// 申购赎回清单（PCF）单只成份股条目。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PcfComponent {
    /// 成份股代码。
    pub code: StockCode,
    /// 每申购/赎回 1 个标准篮子所需的精确成份股股数（100 股整数倍，> 0）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub shares_per_basket: u64,
}

/// ETF 基金托管专户状态（持久化至存档）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct EtfCustodyVault {
    /// 所托管的宽基 ETF 证券代码。
    pub etf_code: StockCode,
    /// 1 个标准申赎篮子对应的 ETF 份数（> 0 且为 100 的整数倍）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub basket_unit_shares: u64,
    /// 申购赎回清单（PCF），按成份股代码有序。
    pub pcf: Vec<PcfComponent>,
    /// 当前已发行并流通在外的 ETF 总份数（恒等于 `issued_baskets * basket_unit_shares`；u64 解除 42.94 亿份硬顶）。
    #[serde(with = "crate::orderbook::js_safe_u64")]
    #[ts(type = "number")]
    pub issued_shares: u64,
    /// 托管专户当前真实锁仓的各成份股股数（恒等于 `issued_baskets * pcf[i].shares_per_basket - substituted[i]`）。
    #[ts(type = "Record<string, number>")]
    pub locked_constituents: BTreeMap<StockCode, u64>,
    /// 托管专户当前锁定的涨停股现金替代池（分）；仅当成份股封死涨停无卖盘时实缴入池，
    /// 与交易账户现金之和严格守恒。
    #[serde(default)]
    pub cash_substitute: Money,
    /// 各成份股当前因封涨停而以等额现金替代锁定的缺口股数（恒满足 `locked + substituted == issued_baskets * pcf`）。
    #[serde(default)]
    #[ts(type = "Record<string, number>")]
    pub substituted_constituents: BTreeMap<StockCode, u64>,
    /// 累计一级市场申购篮子数（不含开局初始创设）。
    pub total_created_baskets: u64,
    /// 累计一级市场赎回篮子数。
    pub total_redeemed_baskets: u64,
}

/// 托管专户与实物申赎错误（绝不静默吞错）。
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CustodyError {
    #[error("篮子单位份数非法：{0}（必须为 100 的正整数倍）")]
    InvalidBasketUnit(u64),
    #[error("申购/赎回篮子数必须大于 0")]
    ZeroBaskets,
    #[error("PCF 成份股清单为空或权重之和不为 10000 bp（实际 {0}）")]
    InvalidPcfWeights(u32),
    #[error("缺少成份股 {0:?} 的有效参考价或 StockId 映射")]
    MissingConstituent(StockCode),
    #[error("赎回篮子数 {requested} 超过当前已发行篮子数 {issued}")]
    InsufficientIssuedBaskets { requested: u64, issued: u64 },
    #[error("托管专户算术溢出")]
    Overflow,
    #[error("持仓不足，无法完成实物申赎")]
    InsufficientShares,
    #[error("账户持仓不足，无法完成实物申赎：{0}")]
    Account(String),
}

impl From<AccountError> for CustodyError {
    fn from(err: AccountError) -> Self {
        Self::Account(err.to_string())
    }
}

impl From<MoneyError> for CustodyError {
    fn from(_: MoneyError) -> Self {
        Self::Overflow
    }
}

/// 按成份股目标权重与初始价格推导精确的整数 PCF（每篮子成份股股数，按 100 股整手取整）。
pub fn derive_pcf_from_weights(
    constituents: &[EtfConstituentWeight],
    initial_prices: &BTreeMap<StockCode, Money>,
    base_etf_price: Money,
    basket_unit_shares: u64,
) -> Result<Vec<PcfComponent>, CustodyError> {
    if basket_unit_shares == 0 || basket_unit_shares % 100 != 0 {
        return Err(CustodyError::InvalidBasketUnit(basket_unit_shares));
    }
    if base_etf_price.cents() <= 0 {
        return Err(CustodyError::Overflow);
    }
    let weight_sum: u32 = constituents.iter().map(|c| c.weight_bp).sum();
    if constituents.is_empty() || weight_sum != ETF_WEIGHT_TOTAL_BP {
        return Err(CustodyError::InvalidPcfWeights(weight_sum));
    }
    let basket_value_cents = (basket_unit_shares as i128)
        .checked_mul(base_etf_price.cents() as i128)
        .ok_or(CustodyError::Overflow)?;

    let mut pcf = Vec::with_capacity(constituents.len());
    for item in constituents {
        let price = initial_prices
            .get(&item.code)
            .copied()
            .filter(|p| p.cents() > 0)
            .ok_or_else(|| CustodyError::MissingConstituent(item.code.clone()))?;
        let target_cents = basket_value_cents
            .checked_mul(item.weight_bp as i128)
            .ok_or(CustodyError::Overflow)?
            / (ETF_WEIGHT_TOTAL_BP as i128);
        let raw_shares = target_cents / (price.cents() as i128);
        // 按 100 股（1 手）四舍五入，至少 100 股。
        let lots = ((raw_shares + 50) / 100).max(1);
        let shares_u64 = u64::try_from(lots * 100)
            .ok()
            .filter(|&v| v <= crate::orderbook::js_safe_u64::MAX)
            .ok_or(CustodyError::Overflow)?;
        pcf.push(PcfComponent {
            code: item.code.clone(),
            shares_per_basket: shares_u64,
        });
    }
    pcf.sort_by(|a, b| a.code.cmp(&b.code));
    Ok(pcf)
}

/// 无堆分配的纯整数 PCF-IOPV 计算核（生产 `calculate_pcf_iopv` 与 Kani 源码级证明共用同一函数）。
pub fn calculate_pcf_iopv_slice(
    shares_and_prices: &[(u64, i64)],
    basket_unit_shares: u64,
) -> Result<Money, CustodyError> {
    if basket_unit_shares == 0 {
        return Err(CustodyError::InvalidBasketUnit(basket_unit_shares));
    }
    let mut total_cents: i128 = 0;
    for &(shares, price_cents) in shares_and_prices {
        if price_cents <= 0 {
            return Err(CustodyError::Overflow);
        }
        let term = (shares as i128)
            .checked_mul(price_cents as i128)
            .ok_or(CustodyError::Overflow)?;
        total_cents = total_cents
            .checked_add(term)
            .ok_or(CustodyError::Overflow)?;
    }
    let denom = basket_unit_shares as i128;
    let rounded = (total_cents + denom / 2) / denom;
    let iopv_cents = i64::try_from(rounded).map_err(|_| CustodyError::Overflow)?;
    Ok(Money::from_cents(iopv_cents.max(1)))
}

/// 无堆分配的一级市场实物申购整数转移核（生产与 Kani 证明共用）。
/// 返回 `(next_account_constituents, next_vault_locked, next_account_etf, next_vault_issued)`。
pub fn apply_in_kind_creation_kernel<const N: usize>(
    basket_unit_shares: u64,
    pcf: [u64; N],
    num_baskets: u64,
    account_constituents: [u64; N],
    vault_locked: [u64; N],
    account_etf: u64,
    vault_issued: u64,
) -> Result<([u64; N], [u64; N], u64, u64), CustodyError> {
    if basket_unit_shares == 0 || basket_unit_shares % 100 != 0 {
        return Err(CustodyError::InvalidBasketUnit(basket_unit_shares));
    }
    if num_baskets == 0 {
        return Err(CustodyError::ZeroBaskets);
    }
    let mint_qty = num_baskets
        .checked_mul(basket_unit_shares)
        .ok_or(CustodyError::Overflow)?;
    let next_vault_issued = vault_issued
        .checked_add(mint_qty)
        .ok_or(CustodyError::Overflow)?;
    let next_account_etf = account_etf
        .checked_add(mint_qty)
        .ok_or(CustodyError::Overflow)?;

    let mut next_acct = account_constituents;
    let mut next_vault = vault_locked;
    for i in 0..N {
        let need = num_baskets
            .checked_mul(pcf[i])
            .ok_or(CustodyError::Overflow)?;
        next_acct[i] = account_constituents[i]
            .checked_sub(need)
            .ok_or(CustodyError::InsufficientShares)?;
        next_vault[i] = vault_locked[i]
            .checked_add(need)
            .ok_or(CustodyError::Overflow)?;
    }
    Ok((next_acct, next_vault, next_account_etf, next_vault_issued))
}

/// 无堆分配的一级市场实物赎回整数转移核（生产与 Kani 证明共用）。
/// 返回 `(next_account_constituents, next_vault_locked, next_account_etf, next_vault_issued)`。
pub fn apply_in_kind_redemption_kernel<const N: usize>(
    basket_unit_shares: u64,
    pcf: [u64; N],
    num_baskets: u64,
    account_constituents: [u64; N],
    vault_locked: [u64; N],
    account_etf: u64,
    vault_issued: u64,
) -> Result<([u64; N], [u64; N], u64, u64), CustodyError> {
    if basket_unit_shares == 0 || basket_unit_shares % 100 != 0 {
        return Err(CustodyError::InvalidBasketUnit(basket_unit_shares));
    }
    if num_baskets == 0 {
        return Err(CustodyError::ZeroBaskets);
    }
    let burn_qty = num_baskets
        .checked_mul(basket_unit_shares)
        .ok_or(CustodyError::Overflow)?;
    if burn_qty > vault_issued {
        return Err(CustodyError::InsufficientShares);
    }
    let next_account_etf = account_etf
        .checked_sub(burn_qty)
        .ok_or(CustodyError::InsufficientShares)?;
    let next_vault_issued = vault_issued - burn_qty;

    let mut next_acct = account_constituents;
    let mut next_vault = vault_locked;
    for i in 0..N {
        let release = num_baskets
            .checked_mul(pcf[i])
            .ok_or(CustodyError::Overflow)?;
        next_vault[i] = vault_locked[i]
            .checked_sub(release)
            .ok_or(CustodyError::InsufficientShares)?;
        next_acct[i] = account_constituents[i]
            .checked_add(release)
            .ok_or(CustodyError::Overflow)?;
    }
    Ok((next_acct, next_vault, next_account_etf, next_vault_issued))
}

/// 按真实 PCF 物理篮子计算精确 IOPV：`round((∑ pcf_i * price_i) / basket_unit_shares)`。
pub fn calculate_pcf_iopv(
    pcf: &[PcfComponent],
    basket_unit_shares: u64,
    current_prices: &BTreeMap<StockCode, Money>,
) -> Result<Money, CustodyError> {
    let mut pairs = Vec::with_capacity(pcf.len());
    for comp in pcf {
        let price = current_prices
            .get(&comp.code)
            .copied()
            .filter(|p| p.cents() > 0)
            .ok_or_else(|| CustodyError::MissingConstituent(comp.code.clone()))?;
        pairs.push((comp.shares_per_basket, price.cents()));
    }
    calculate_pcf_iopv_slice(&pairs, basket_unit_shares)
}

impl EtfCustodyVault {
    /// 构造开局初始托管专户：锁定 `initial_baskets` 篮子成份股，铸造 `initial_baskets * basket_unit_shares` 份 ETF。
    pub fn from_initial_baskets(
        etf_code: StockCode,
        basket_unit_shares: u64,
        pcf: Vec<PcfComponent>,
        initial_baskets: u64,
    ) -> Result<Self, CustodyError> {
        if basket_unit_shares == 0 || basket_unit_shares % 100 != 0 {
            return Err(CustodyError::InvalidBasketUnit(basket_unit_shares));
        }
        if pcf.is_empty() {
            return Err(CustodyError::InvalidPcfWeights(0));
        }
        let issued_shares = initial_baskets
            .checked_mul(basket_unit_shares)
            .filter(|&v| v <= crate::orderbook::js_safe_u64::MAX)
            .ok_or(CustodyError::Overflow)?;
        let mut locked_constituents = BTreeMap::new();
        for comp in &pcf {
            let locked = initial_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            locked_constituents.insert(comp.code.clone(), locked);
        }
        Ok(Self {
            etf_code,
            basket_unit_shares,
            pcf,
            issued_shares,
            locked_constituents,
            cash_substitute: Money::ZERO,
            substituted_constituents: BTreeMap::new(),
            total_created_baskets: 0,
            total_redeemed_baskets: 0,
        })
    }

    /// 当前已发行的完整篮子数。
    pub fn issued_baskets(&self) -> u64 {
        if self.basket_unit_shares == 0 {
            0
        } else {
            self.issued_shares / self.basket_unit_shares
        }
    }

    /// 查询某账户当前持有的成份股最多可申购多少个完整篮子。
    pub fn max_creatable_baskets(
        &self,
        account: &Account,
        stock_ids: &BTreeMap<StockCode, StockId>,
    ) -> u64 {
        self.max_creatable_baskets_excluding_reserved(account, stock_ids, &BTreeMap::new())
    }

    /// 查询某账户扣除在途卖单余量后，当前自由成份股最多可申购多少个完整篮子。
    pub fn max_creatable_baskets_excluding_reserved(
        &self,
        account: &Account,
        stock_ids: &BTreeMap<StockCode, StockId>,
        reserved_sell: &BTreeMap<StockId, u64>,
    ) -> u64 {
        let mut max_baskets = u64::MAX;
        for comp in &self.pcf {
            let Some(&sid) = stock_ids.get(&comp.code) else {
                return 0;
            };
            let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
            let reserved = reserved_sell.get(&sid).copied().unwrap_or(0);
            let free = held.saturating_sub(reserved);
            max_baskets = max_baskets.min(free / comp.shares_per_basket);
        }
        if max_baskets == u64::MAX {
            0
        } else {
            max_baskets
        }
    }

    /// 在允许“封死涨停无卖盘成份股”按涨停价等额现金替代（大 A ETF 现金替代细则）的前提下，
    /// 查询账户扣除在途卖单后最多可申购的完整篮子数。
    ///
    /// 严格约束：
    /// - 至少有 1 只成份股未涨停（若全市场全部成份股均涨停买不到，则返回 0，不允许纯现金空转）；
    /// - 所有未涨停成份股必须 100% 实物足额交付；
    /// - 涨停成份股仅对实物缺口部分按涨停价实缴现金替代，且不超过 `free_cash`。
    pub fn max_creatable_baskets_with_cash_sub(
        &self,
        account: &Account,
        stock_ids: &BTreeMap<StockCode, StockId>,
        reserved_sell: &BTreeMap<StockId, u64>,
        limit_up_blocked: &BTreeMap<StockCode, Money>,
        free_cash: Money,
    ) -> u64 {
        if self.pcf.is_empty() {
            return 0;
        }
        // 1. 先按全部未涨停成份股的实物库存确定上界
        let mut max_physical = u64::MAX;
        let mut unblocked_count = 0usize;
        for comp in &self.pcf {
            let Some(&sid) = stock_ids.get(&comp.code) else {
                return 0;
            };
            if limit_up_blocked.contains_key(&comp.code) {
                continue;
            }
            unblocked_count += 1;
            let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
            let reserved = reserved_sell.get(&sid).copied().unwrap_or(0);
            let free = held.saturating_sub(reserved);
            max_physical = max_physical.min(free / comp.shares_per_basket);
        }
        if unblocked_count == 0 || max_physical == 0 || max_physical == u64::MAX {
            return 0;
        }
        // 2. 在 1..=max_physical 中找到现金替代余额可覆盖的最大篮子数
        let available_cents = i128::from(free_cash.cents().max(0));
        let mut baskets = max_physical;
        while baskets > 0 {
            let mut need_cash: i128 = 0;
            for comp in &self.pcf {
                let Some(&limit_px) = limit_up_blocked.get(&comp.code) else {
                    continue;
                };
                let Some(&sid) = stock_ids.get(&comp.code) else {
                    return 0;
                };
                let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
                let reserved = reserved_sell.get(&sid).copied().unwrap_or(0);
                let free = held.saturating_sub(reserved);
                let required = baskets.saturating_mul(comp.shares_per_basket);
                let gap = required.saturating_sub(free);
                need_cash =
                    need_cash.saturating_add(i128::from(gap) * i128::from(limit_px.cents().max(1)));
            }
            if need_cash <= available_cents {
                return baskets;
            }
            baskets -= 1;
        }
        0
    }

    /// 一级市场实物申购（支持封死涨停成份股按涨停价等额现金替代），原子扣减实物与现金并铸造 ETF。
    ///
    /// 返回 `(minted_etf_shares, cash_debited_cents, stock_transfers)`。
    pub fn create_baskets_with_cash_substitution(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
        reserved_sell: &BTreeMap<StockId, u64>,
        limit_up_blocked: &BTreeMap<StockCode, Money>,
    ) -> Result<(u64, i64, Vec<(StockId, i64, i64)>), CustodyError> {
        if num_baskets == 0 {
            return Err(CustodyError::ZeroBaskets);
        }
        let etf_sid = *stock_ids
            .get(&self.etf_code)
            .ok_or_else(|| CustodyError::MissingConstituent(self.etf_code.clone()))?;
        let mint_qty = num_baskets
            .checked_mul(self.basket_unit_shares)
            .ok_or(CustodyError::Overflow)?;
        let next_issued = self
            .issued_shares
            .checked_add(mint_qty)
            .filter(|&v| v <= crate::orderbook::js_safe_u64::MAX)
            .ok_or(CustodyError::Overflow)?;

        // 1. 全量预检：未涨停成份股实物足额、涨停成份股缺口现金足额、全部算术无溢出
        struct CompPlan {
            code: StockCode,
            sid: StockId,
            phys_deduct: u64,
            next_locked: u64,
            sub_shares: u64,
            next_sub: u64,
        }
        let mut plan = Vec::with_capacity(self.pcf.len());
        let mut total_sub_cash: i64 = 0;
        for comp in &self.pcf {
            let sid = *stock_ids
                .get(&comp.code)
                .ok_or_else(|| CustodyError::MissingConstituent(comp.code.clone()))?;
            let need = num_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
            let reserved = reserved_sell.get(&sid).copied().unwrap_or(0);
            let free = held.saturating_sub(reserved);
            let (phys_deduct, sub_shares, sub_cash_cents) =
                if let Some(&limit_px) = limit_up_blocked.get(&comp.code) {
                    let phys = free.min(need);
                    let gap = need - phys;
                    let cash = i64::try_from(
                        i128::from(gap)
                            .checked_mul(i128::from(limit_px.cents().max(1)))
                            .ok_or(CustodyError::Overflow)?,
                    )
                    .map_err(|_| CustodyError::Overflow)?;
                    (phys, gap, cash)
                } else {
                    if free < need {
                        return Err(CustodyError::Account(format!(
                            "未涨停成份股 {:?} 持仓不足：需要 {}，仅有 {}",
                            comp.code, need, free
                        )));
                    }
                    (need, 0, 0)
                };
            total_sub_cash = total_sub_cash
                .checked_add(sub_cash_cents)
                .ok_or(CustodyError::Overflow)?;
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_locked = cur_locked
                .checked_add(phys_deduct)
                .ok_or(CustodyError::Overflow)?;
            let cur_sub = self
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_sub = cur_sub
                .checked_add(sub_shares)
                .ok_or(CustodyError::Overflow)?;
            plan.push(CompPlan {
                code: comp.code.clone(),
                sid,
                phys_deduct,
                next_locked,
                sub_shares,
                next_sub,
            });
        }
        if total_sub_cash > account.cash().cents() {
            return Err(CustodyError::Account(format!(
                "现金替代余额不足：需要 {} 分，仅有 {} 分",
                total_sub_cash,
                account.cash().cents()
            )));
        }
        let next_vault_cash = self
            .cash_substitute
            .cents()
            .checked_add(total_sub_cash)
            .ok_or(CustodyError::Overflow)?;

        // 2. 原子提交：扣实物 + 扣现金替代 -> 入专户锁仓与现金替代池 -> 铸造 T+0 可卖 ETF
        if total_sub_cash > 0 {
            account.in_kind_cash_debit(total_sub_cash)?;
            self.cash_substitute = Money::from_cents(next_vault_cash);
        }
        let mut total_cost_cents: i64 = total_sub_cash;
        let mut transfers = Vec::with_capacity(plan.len() + 1);
        for item in plan {
            if item.phys_deduct > 0 {
                let deduct_u32 =
                    u32::try_from(item.phys_deduct).map_err(|_| CustodyError::Overflow)?;
                let cost = account.in_kind_deduct(item.sid, deduct_u32)?;
                total_cost_cents = total_cost_cents.saturating_add(cost);
                let deduct_i64 =
                    i64::try_from(item.phys_deduct).map_err(|_| CustodyError::Overflow)?;
                transfers.push((item.sid, -deduct_i64, -cost));
            }
            self.locked_constituents
                .insert(item.code.clone(), item.next_locked);
            if item.sub_shares > 0 {
                self.substituted_constituents
                    .insert(item.code, item.next_sub);
            }
        }
        let mint_u32 = u32::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        account.in_kind_credit(etf_sid, mint_u32, total_cost_cents)?;
        let mint_i64 = i64::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        transfers.push((etf_sid, mint_i64, total_cost_cents));
        self.issued_shares = next_issued;
        self.total_created_baskets = self.total_created_baskets.saturating_add(num_baskets);
        Ok((mint_qty, total_sub_cash, transfers))
    }

    /// 一级市场原子实物申购（Creation）：扣减账户成份股 → 划入托管专户锁仓 → 铸造并交付 ETF 份额。
    ///
    /// 先全部预检再提交，保证任一成份股不足时不产生半状态修改，且零现金变化。
    pub fn create_baskets(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
    ) -> Result<u64, CustodyError> {
        self.create_baskets_with_transfers(account, num_baskets, stock_ids)
            .map(|(minted, _)| minted)
    }

    /// 与 `create_baskets` 相同，同时返回精确的 `(StockId, qty_delta, cost_delta_cents)` 划转明细，
    /// 供运行时驱动器同步至组内权威账户。
    pub fn create_baskets_with_transfers(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
    ) -> Result<(u64, Vec<(StockId, i64, i64)>), CustodyError> {
        if num_baskets == 0 {
            return Err(CustodyError::ZeroBaskets);
        }
        let etf_sid = *stock_ids
            .get(&self.etf_code)
            .ok_or_else(|| CustodyError::MissingConstituent(self.etf_code.clone()))?;
        let mint_qty = num_baskets
            .checked_mul(self.basket_unit_shares)
            .ok_or(CustodyError::Overflow)?;
        let next_issued = self
            .issued_shares
            .checked_add(mint_qty)
            .filter(|&v| v <= crate::orderbook::js_safe_u64::MAX)
            .ok_or(CustodyError::Overflow)?;

        // 1. 全量预检：账户持仓充足且专户锁仓不溢出
        let mut plan: Vec<(StockCode, StockId, u64, u64)> = Vec::with_capacity(self.pcf.len());
        for comp in &self.pcf {
            let sid = *stock_ids
                .get(&comp.code)
                .ok_or_else(|| CustodyError::MissingConstituent(comp.code.clone()))?;
            let need = num_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
            if held < need {
                return Err(CustodyError::Account(format!(
                    "成份股 {:?} 持仓不足：需要 {}，仅有 {}",
                    comp.code, need, held
                )));
            }
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_locked = cur_locked.checked_add(need).ok_or(CustodyError::Overflow)?;
            plan.push((comp.code.clone(), sid, need, next_locked));
        }

        // 2. 原子划转：扣成份股 -> 锁仓 -> 铸造 ETF
        let mut total_cost_cents: i64 = 0;
        let mut transfers = Vec::with_capacity(plan.len() + 1);
        for (code, sid, need, next_locked) in plan {
            let need_u32 = u32::try_from(need).map_err(|_| CustodyError::Overflow)?;
            let cost = account.in_kind_deduct(sid, need_u32)?;
            total_cost_cents = total_cost_cents.saturating_add(cost);
            self.locked_constituents.insert(code, next_locked);
            let need_i64 = i64::try_from(need).map_err(|_| CustodyError::Overflow)?;
            transfers.push((sid, -need_i64, -cost));
        }
        let mint_u32 = u32::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        account.in_kind_credit(etf_sid, mint_u32, total_cost_cents)?;
        let mint_i64 = i64::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        transfers.push((etf_sid, mint_i64, total_cost_cents));
        self.issued_shares = next_issued;
        self.total_created_baskets = self.total_created_baskets.saturating_add(num_baskets);
        Ok((mint_qty, transfers))
    }

    /// 一级市场原子实物赎回（Redemption）：扣减账户 ETF → 托管专户注销 → 释放成份股给账户。
    ///
    /// 先全部预检再提交，保证 ETF 或专户不足时不产生半状态修改，且零现金变化。
    pub fn redeem_baskets(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
        current_prices: &BTreeMap<StockCode, Money>,
    ) -> Result<u64, CustodyError> {
        self.redeem_baskets_with_transfers(account, num_baskets, stock_ids, current_prices)
            .map(|(burned, _, _)| burned)
    }

    /// 与 `redeem_baskets` 相同，同时返回 `(burned_etf_shares, cash_refund_cents, stock_transfers)`，
    /// 若专户存在涨停股现金替代池，按比例优先退还现金替代并释放对应实物成份股。
    pub fn redeem_baskets_with_transfers(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
        current_prices: &BTreeMap<StockCode, Money>,
    ) -> Result<(u64, i64, Vec<(StockId, i64, i64)>), CustodyError> {
        if num_baskets == 0 {
            return Err(CustodyError::ZeroBaskets);
        }
        let issued_baskets = self.issued_baskets();
        if num_baskets > issued_baskets {
            return Err(CustodyError::InsufficientIssuedBaskets {
                requested: num_baskets,
                issued: issued_baskets,
            });
        }
        let etf_sid = *stock_ids
            .get(&self.etf_code)
            .ok_or_else(|| CustodyError::MissingConstituent(self.etf_code.clone()))?;
        let burn_qty = num_baskets
            .checked_mul(self.basket_unit_shares)
            .ok_or(CustodyError::Overflow)?;
        let held_etf = u64::from(account.position(&etf_sid).map(|p| p.qty()).unwrap_or(0));
        if held_etf < burn_qty {
            return Err(CustodyError::Account(format!(
                "ETF {:?} 持仓不足：需要 {}，仅有 {}",
                self.etf_code, burn_qty, held_etf
            )));
        }

        // 1. 预检专户锁仓与现金替代池（优先释放现金替代缺口，剩余部分释放实物成份股）
        struct ReleaseItem {
            code: StockCode,
            sid: StockId,
            phys_release: u64,
            next_locked: u64,
            next_sub: u64,
            phys_val: i128,
        }
        let mut release_plan = Vec::with_capacity(self.pcf.len());
        let mut total_phys_value: i128 = 0;
        let mut total_sub_before: u64 = 0;
        let mut total_sub_released: u64 = 0;
        for comp in &self.pcf {
            let sid = *stock_ids
                .get(&comp.code)
                .ok_or_else(|| CustodyError::MissingConstituent(comp.code.clone()))?;
            let release = num_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            let cur_sub = self
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let sub_release = cur_sub.min(release);
            let phys_release = release - sub_release;
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_locked = cur_locked.checked_sub(phys_release).ok_or(
                CustodyError::InsufficientIssuedBaskets {
                    requested: num_baskets,
                    issued: issued_baskets,
                },
            )?;
            let px = current_prices
                .get(&comp.code)
                .map(|m| m.cents().max(1) as i128)
                .unwrap_or(100);
            let phys_val = (phys_release as i128).saturating_mul(px);
            total_phys_value = total_phys_value.saturating_add(phys_val);
            total_sub_before = total_sub_before.saturating_add(cur_sub);
            total_sub_released = total_sub_released.saturating_add(sub_release);
            release_plan.push(ReleaseItem {
                code: comp.code.clone(),
                sid,
                phys_release,
                next_locked,
                next_sub: cur_sub - sub_release,
                phys_val,
            });
        }

        // 计算应从托管专户现金替代池退还的现金（全部替代股释放完时全额清零退还，零残渣）
        let cash_refund_cents: i64 = if total_sub_released == 0 || self.cash_substitute.cents() <= 0
        {
            0
        } else if total_sub_released >= total_sub_before {
            self.cash_substitute.cents()
        } else {
            ((i128::from(self.cash_substitute.cents()) * i128::from(total_sub_released))
                / i128::from(total_sub_before)) as i64
        };

        // 2. 原子划转：注销 ETF -> 退还现金替代 -> 释放实物成份股
        let burn_u32 = u32::try_from(burn_qty).map_err(|_| CustodyError::Overflow)?;
        let etf_cost = account.in_kind_deduct(etf_sid, burn_u32)?;
        self.issued_shares -= burn_qty;
        if cash_refund_cents > 0 {
            account.in_kind_cash_credit(cash_refund_cents)?;
            self.cash_substitute = Money::from_cents(
                self.cash_substitute
                    .cents()
                    .saturating_sub(cash_refund_cents),
            );
        }
        let mut transfers = Vec::with_capacity(release_plan.len() + 1);
        let burn_i64 = i64::try_from(burn_qty).map_err(|_| CustodyError::Overflow)?;
        transfers.push((etf_sid, -burn_i64, -etf_cost));
        let mut remaining_cost = etf_cost.saturating_sub(cash_refund_cents).max(0);
        let phys_items_count = release_plan.iter().filter(|r| r.phys_release > 0).count();
        let mut phys_seen = 0usize;
        for item in release_plan {
            self.locked_constituents
                .insert(item.code.clone(), item.next_locked);
            if item.next_sub == 0 {
                self.substituted_constituents.remove(&item.code);
            } else {
                self.substituted_constituents
                    .insert(item.code, item.next_sub);
            }
            if item.phys_release > 0 {
                phys_seen += 1;
                let alloc_cost = if phys_seen == phys_items_count || total_phys_value <= 0 {
                    remaining_cost
                } else {
                    let share = ((i128::from(etf_cost.saturating_sub(cash_refund_cents).max(0))
                        * item.phys_val)
                        / total_phys_value) as i64;
                    remaining_cost = remaining_cost.saturating_sub(share);
                    share
                };
                let phys_u32 =
                    u32::try_from(item.phys_release).map_err(|_| CustodyError::Overflow)?;
                account.in_kind_credit(item.sid, phys_u32, alloc_cost)?;
                let phys_i64 =
                    i64::try_from(item.phys_release).map_err(|_| CustodyError::Overflow)?;
                transfers.push((item.sid, phys_i64, alloc_cost));
            }
        }
        self.total_redeemed_baskets = self.total_redeemed_baskets.saturating_add(num_baskets);
        Ok((burn_qty, cash_refund_cents, transfers))
    }

    /// 基金公司代持代管实时扩容铸造（Pass-Through Creation）：
    /// 按盘口真实申购需求向基金公司通道账户铸造 `num_baskets` 篮子 ETF，并同步登记待买成份股缺口
    /// `substituted_constituents`；零现金变动，且每只成份股的 `locked + substituted` 严格不超过市场流通盘。
    pub fn mint_pass_through_baskets(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
        float_by_code: &BTreeMap<StockCode, u64>,
    ) -> Result<(u64, Vec<(StockId, i64, i64)>), CustodyError> {
        if num_baskets == 0 {
            return Err(CustodyError::ZeroBaskets);
        }
        let etf_sid = *stock_ids
            .get(&self.etf_code)
            .ok_or_else(|| CustodyError::MissingConstituent(self.etf_code.clone()))?;
        let mint_qty = num_baskets
            .checked_mul(self.basket_unit_shares)
            .ok_or(CustodyError::Overflow)?;
        let next_issued = self
            .issued_shares
            .checked_add(mint_qty)
            .filter(|&v| v <= crate::orderbook::js_safe_u64::MAX)
            .ok_or(CustodyError::Overflow)?;

        let mut next_subs = Vec::with_capacity(self.pcf.len());
        for comp in &self.pcf {
            let add_shares = num_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let cur_sub = self
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_sub = cur_sub
                .checked_add(add_shares)
                .ok_or(CustodyError::Overflow)?;
            let total_backed = cur_locked
                .checked_add(next_sub)
                .ok_or(CustodyError::Overflow)?;
            if let Some(&max_float) = float_by_code.get(&comp.code) {
                if total_backed > max_float {
                    return Err(CustodyError::InsufficientShares);
                }
            }
            next_subs.push((comp.code.clone(), next_sub));
        }

        let mint_u32 = u32::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        account.in_kind_credit(etf_sid, mint_u32, 0)?;
        for (code, next_sub) in next_subs {
            self.substituted_constituents.insert(code, next_sub);
        }
        self.issued_shares = next_issued;
        self.total_created_baskets = self.total_created_baskets.saturating_add(num_baskets);
        let mint_i64 = i64::try_from(mint_qty).map_err(|_| CustodyError::Overflow)?;
        Ok((mint_qty, vec![(etf_sid, mint_i64, 0)]))
    }

    /// 基金公司将已用申购款买回的自由成份股实时入库锁仓，等额冲减 `substituted_constituents`（零现金变动）。
    pub fn deposit_constituents_to_vault(
        &mut self,
        account: &mut Account,
        stock_ids: &BTreeMap<StockCode, StockId>,
        reserved_sell: &BTreeMap<StockId, u64>,
    ) -> Result<Vec<(StockId, i64, i64)>, CustodyError> {
        let mut plan: Vec<(StockCode, StockId, u64, u64, u64)> = Vec::new();
        for comp in &self.pcf {
            let cur_sub = self
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            if cur_sub == 0 {
                continue;
            }
            let Some(&sid) = stock_ids.get(&comp.code) else {
                continue;
            };
            let held = u64::from(account.position(&sid).map(|p| p.qty()).unwrap_or(0));
            let reserved = reserved_sell.get(&sid).copied().unwrap_or(0);
            let free = held.saturating_sub(reserved);
            let deposit = free.min(cur_sub);
            if deposit == 0 {
                continue;
            }
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_locked = cur_locked
                .checked_add(deposit)
                .ok_or(CustodyError::Overflow)?;
            plan.push((
                comp.code.clone(),
                sid,
                deposit,
                next_locked,
                cur_sub - deposit,
            ));
        }
        if plan.is_empty() {
            return Ok(Vec::new());
        }
        let mut transfers = Vec::with_capacity(plan.len());
        for (code, sid, deposit, next_locked, next_sub) in plan {
            let deposit_u32 = u32::try_from(deposit).map_err(|_| CustodyError::Overflow)?;
            let cost = account.in_kind_deduct(sid, deposit_u32)?;
            self.locked_constituents.insert(code.clone(), next_locked);
            if next_sub == 0 {
                self.substituted_constituents.remove(&code);
            } else {
                self.substituted_constituents.insert(code, next_sub);
            }
            let deposit_i64 = i64::try_from(deposit).map_err(|_| CustodyError::Overflow)?;
            transfers.push((sid, -deposit_i64, -cost));
        }
        Ok(transfers)
    }

    /// 零自有现金缩容预释放：当 ETF 出现折价卖盘且基金公司账户现金不足以直接吃单时，
    /// 先从托管专户释放 `num_baskets` 篮子锁仓成份股到基金公司通道账户供即时卖出回笼现金，
    /// 同时等额记入 `substituted_constituents` 保持 `locked + substituted == issued_baskets * pcf` 严格守恒。
    pub fn release_constituents_for_redemption(
        &mut self,
        account: &mut Account,
        num_baskets: u64,
        stock_ids: &BTreeMap<StockCode, StockId>,
        current_prices: &BTreeMap<StockCode, Money>,
    ) -> Result<Vec<(StockId, i64, i64)>, CustodyError> {
        if num_baskets == 0 {
            return Err(CustodyError::ZeroBaskets);
        }
        let mut plan: Vec<(StockCode, StockId, u64, u64, u64, i64)> =
            Vec::with_capacity(self.pcf.len());
        for comp in &self.pcf {
            let sid = *stock_ids
                .get(&comp.code)
                .ok_or_else(|| CustodyError::MissingConstituent(comp.code.clone()))?;
            let release = num_baskets
                .checked_mul(comp.shares_per_basket)
                .ok_or(CustodyError::Overflow)?;
            let cur_locked = self
                .locked_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_locked = cur_locked
                .checked_sub(release)
                .ok_or(CustodyError::InsufficientShares)?;
            let cur_sub = self
                .substituted_constituents
                .get(&comp.code)
                .copied()
                .unwrap_or(0);
            let next_sub = cur_sub.checked_add(release).ok_or(CustodyError::Overflow)?;
            let px = current_prices
                .get(&comp.code)
                .map(|m| m.cents().max(1))
                .unwrap_or(100);
            let est_cost =
                i64::try_from(i128::from(release) * i128::from(px)).unwrap_or(i64::MAX / 4);
            plan.push((
                comp.code.clone(),
                sid,
                release,
                next_locked,
                next_sub,
                est_cost,
            ));
        }

        let mut transfers = Vec::with_capacity(plan.len());
        for (code, sid, release, next_locked, next_sub, est_cost) in plan {
            let release_u32 = u32::try_from(release).map_err(|_| CustodyError::Overflow)?;
            account.in_kind_credit(sid, release_u32, est_cost)?;
            self.locked_constituents.insert(code.clone(), next_locked);
            self.substituted_constituents.insert(code, next_sub);
            let release_i64 = i64::try_from(release).map_err(|_| CustodyError::Overflow)?;
            transfers.push((sid, release_i64, est_cost));
        }
        Ok(transfers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountKind;
    use crate::orderbook::AccountId;

    fn sample_setup() -> (
        BTreeMap<StockCode, StockId>,
        BTreeMap<StockCode, Money>,
        Vec<EtfConstituentWeight>,
    ) {
        let mut ids = BTreeMap::new();
        ids.insert(StockCode("600101".into()), StockId(0));
        ids.insert(StockCode("002156".into()), StockId(1));
        ids.insert(StockCode("510300".into()), StockId(2));

        let mut prices = BTreeMap::new();
        prices.insert(StockCode("600101".into()), Money::from_cents(1000));
        prices.insert(StockCode("002156".into()), Money::from_cents(2000));

        let weights = vec![
            EtfConstituentWeight {
                code: StockCode("600101".into()),
                weight_bp: 5000,
            },
            EtfConstituentWeight {
                code: StockCode("002156".into()),
                weight_bp: 5000,
            },
        ];
        (ids, prices, weights)
    }

    #[test]
    fn pcf_derivation_and_iopv_are_exact_and_conserved() {
        let (_ids, prices, weights) = sample_setup();
        let pcf =
            derive_pcf_from_weights(&weights, &prices, Money::from_cents(400), 1_000_000).unwrap();
        // 1 篮子 = 1_000_000 * 4.00 元 = 4_000_000 元
        // 600101 (50%, 10元) -> 200_000 股; 002156 (50%, 20元) -> 100_000 股
        let p600 = pcf.iter().find(|c| c.code.0 == "600101").unwrap();
        let p002 = pcf.iter().find(|c| c.code.0 == "002156").unwrap();
        assert_eq!(p600.shares_per_basket, 200_000);
        assert_eq!(p002.shares_per_basket, 100_000);

        let iopv = calculate_pcf_iopv(&pcf, 1_000_000, &prices).unwrap();
        assert_eq!(iopv.cents(), 400);

        // 600101 涨 10% 至 11.00 元 -> IOPV 应精确涨 5% 至 4.20 元
        let mut moved = prices.clone();
        moved.insert(StockCode("600101".into()), Money::from_cents(1100));
        assert_eq!(
            calculate_pcf_iopv(&pcf, 1_000_000, &moved).unwrap().cents(),
            420
        );
    }

    #[test]
    fn in_kind_creation_and_redemption_preserve_all_shares_and_zero_cash() {
        let (ids, prices, weights) = sample_setup();
        let pcf =
            derive_pcf_from_weights(&weights, &prices, Money::from_cents(400), 1_000_000).unwrap();
        let mut vault =
            EtfCustodyVault::from_initial_baskets(StockCode("510300".into()), 1_000_000, pcf, 10)
                .unwrap();

        let mut ap = Account::new(
            AccountId(99),
            AccountKind::EtfMarketMaker,
            Money::from_cents(50_000_000),
        );
        ap.grant_position(StockId(0), 400_000, Money::from_cents(1000))
            .unwrap();
        ap.grant_position(StockId(1), 200_000, Money::from_cents(2000))
            .unwrap();

        let initial_cash = ap.cash();
        let total_s0 = 400_000 + vault.locked_constituents[&StockCode("600101".into())];
        let total_s1 = 200_000 + vault.locked_constituents[&StockCode("002156".into())];

        // 申购 2 篮子
        let minted = vault.create_baskets(&mut ap, 2, &ids).unwrap();
        assert_eq!(minted, 2_000_000);
        assert_eq!(ap.cash(), initial_cash);
        assert!(ap.position(&StockId(0)).is_none());
        assert!(ap.position(&StockId(1)).is_none());
        assert_eq!(ap.position(&StockId(2)).unwrap().qty(), 2_000_000);
        assert_eq!(ap.sellable_qty(&StockId(2)), 2_000_000);
        assert_eq!(vault.issued_shares, 12_000_000);
        assert_eq!(
            vault.locked_constituents[&StockCode("600101".into())],
            total_s0
        );
        assert_eq!(
            vault.locked_constituents[&StockCode("002156".into())],
            total_s1
        );

        // 赎回 1 篮子
        let burned = vault.redeem_baskets(&mut ap, 1, &ids, &prices).unwrap();
        assert_eq!(burned, 1_000_000);
        assert_eq!(ap.cash(), initial_cash);
        assert_eq!(ap.position(&StockId(2)).unwrap().qty(), 1_000_000);
        assert_eq!(ap.position(&StockId(0)).unwrap().qty(), 200_000);
        assert_eq!(ap.position(&StockId(1)).unwrap().qty(), 100_000);
        assert_eq!(
            u64::from(ap.position(&StockId(0)).unwrap().qty())
                + vault.locked_constituents[&StockCode("600101".into())],
            total_s0
        );
        assert_eq!(
            u64::from(ap.position(&StockId(1)).unwrap().qty())
                + vault.locked_constituents[&StockCode("002156".into())],
            total_s1
        );
        assert_eq!(vault.issued_shares, 11_000_000);
        assert_eq!(vault.total_created_baskets, 2);
        assert_eq!(vault.total_redeemed_baskets, 1);
    }

    #[test]
    fn insufficient_constituents_rejects_creation_atomically() {
        let (ids, prices, weights) = sample_setup();
        let pcf =
            derive_pcf_from_weights(&weights, &prices, Money::from_cents(400), 1_000_000).unwrap();
        let mut vault =
            EtfCustodyVault::from_initial_baskets(StockCode("510300".into()), 1_000_000, pcf, 1)
                .unwrap();
        let mut ap = Account::new(
            AccountId(100),
            AccountKind::EtfMarketMaker,
            Money::from_cents(10_000),
        );
        // 600101 足够但 002156 缺少 100 股 -> 必须原子拒绝，不扣减 600101
        ap.grant_position(StockId(0), 200_000, Money::from_cents(1000))
            .unwrap();
        ap.grant_position(StockId(1), 99_900, Money::from_cents(2000))
            .unwrap();
        let err = vault.create_baskets(&mut ap, 1, &ids).unwrap_err();
        assert!(matches!(err, CustodyError::Account(_)));
        assert_eq!(ap.position(&StockId(0)).unwrap().qty(), 200_000);
        assert_eq!(ap.position(&StockId(1)).unwrap().qty(), 99_900);
        assert_eq!(vault.issued_shares, 1_000_000);
    }

    #[test]
    fn cash_substitution_for_limit_up_stock_creates_and_redeems_with_strict_conservation() {
        let (ids, prices, weights) = sample_setup();
        let pcf =
            derive_pcf_from_weights(&weights, &prices, Money::from_cents(400), 1_000_000).unwrap();
        let mut vault =
            EtfCustodyVault::from_initial_baskets(StockCode("510300".into()), 1_000_000, pcf, 2)
                .unwrap();

        let mut ap = Account::new(
            AccountId(101),
            AccountKind::EtfMarketMaker,
            Money::from_cents(500_000_000), // 500 万元现金
        );
        // 600101 未涨停且已买齐 1 篮子（200,000 股）；002156 封死涨停（22.00 元）1 股买不到
        ap.grant_position(StockId(0), 200_000, Money::from_cents(1000))
            .unwrap();
        let mut blocked = BTreeMap::new();
        blocked.insert(StockCode("002156".into()), Money::from_cents(2200));

        let initial_cash = ap.cash().cents();
        let creatable = vault.max_creatable_baskets_with_cash_sub(
            &ap,
            &ids,
            &BTreeMap::new(),
            &blocked,
            ap.cash(),
        );
        assert_eq!(creatable, 1);

        let (minted, cash_debited, _transfers) = vault
            .create_baskets_with_cash_substitution(&mut ap, 1, &ids, &BTreeMap::new(), &blocked)
            .unwrap();
        assert_eq!(minted, 1_000_000);
        assert_eq!(cash_debited, 100_000 * 2200); // 10 万股 * 22.00 元 = 220 万元
                                                  // 现金守恒：账户现金 + 托管专户现金替代池 == 初始现金
        assert_eq!(
            ap.cash().cents() + vault.cash_substitute.cents(),
            initial_cash
        );
        // 抵押守恒：locked + substituted == 3 * pcf
        assert_eq!(
            vault.locked_constituents[&StockCode("600101".into())],
            600_000
        );
        assert_eq!(
            vault.locked_constituents[&StockCode("002156".into())],
            200_000
        );
        assert_eq!(
            vault.substituted_constituents[&StockCode("002156".into())],
            100_000
        );

        // 赎回 1 篮子：优先退还 220 万元现金替代池，同时释放 20 万股 600101，零现金残渣
        let (burned, cash_refund, _) = vault
            .redeem_baskets_with_transfers(&mut ap, 1, &ids, &prices)
            .unwrap();
        assert_eq!(burned, 1_000_000);
        assert_eq!(cash_refund, cash_debited);
        assert_eq!(vault.cash_substitute.cents(), 0);
        assert!(vault.substituted_constituents.is_empty());
        assert_eq!(ap.cash().cents(), initial_cash);
        assert_eq!(ap.position(&StockId(0)).unwrap().qty(), 200_000);
    }

    #[test]
    fn issued_shares_exceeds_u32_max_without_capping_market_maker() {
        let pcf = vec![PcfComponent {
            code: StockCode("600101".into()),
            shares_per_basket: 100,
        }];
        let mut vault = EtfCustodyVault::from_initial_baskets(
            StockCode("510300".into()),
            1_000_000,
            pcf,
            4_290, // 42.90 亿份（接近 u32::MAX）
        )
        .unwrap();
        assert_eq!(vault.issued_shares, 4_290_000_000);

        let mut mm = Account::new(
            crate::orderbook::AccountId(9),
            AccountKind::EtfMarketMaker,
            Money::from_cents(100_000_000),
        );
        let ids = BTreeMap::from([
            (StockCode("600101".into()), StockId(0)),
            (StockCode("510300".into()), StockId(1)),
        ]);
        let floats = BTreeMap::from([(StockCode("600101".into()), u64::from(u32::MAX))]);

        // 继续实时扩容 100 篮子（+1 亿份），总份额跨过 u32::MAX 达到 43.90 亿份
        let (minted, _) = vault
            .mint_pass_through_baskets(&mut mm, 100, &ids, &floats)
            .expect("总份额跨过 u32::MAX 时不得再被 42.94 亿硬顶卡死");
        assert_eq!(minted, 100_000_000);
        assert_eq!(vault.issued_shares, 4_390_000_000);
        assert_eq!(vault.issued_baskets(), 4_390);
        assert!(vault.issued_shares > u64::from(u32::MAX));
    }
}

/// 源码级形式化验证入口（仅在 `cargo kani` 编译时启用，生产构建零开销）。
/// 对无堆分配的真实 Rust 整数转移核执行全称符号验证（CBMC 6.11.0）。
#[allow(unexpected_cfgs)]
#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// 证明：任意合法参数下，一级市场实物申购转移核永不 panic/溢出，
    /// 且严格保持成份股总股本（账户 + 托管锁仓）守恒与 ETF 100% 物理篮子抵押守恒。
    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_proof_in_kind_creation_preserves_equity_and_zero_cash() {
        let basket_lots: u8 = kani::any();
        kani::assume(basket_lots >= 1 && basket_lots <= 64);
        let basket_unit = u32::from(basket_lots) * 100;

        let pcf0_lots: u8 = kani::any();
        let pcf1_lots: u8 = kani::any();
        kani::assume(pcf0_lots >= 1 && pcf0_lots <= 64);
        kani::assume(pcf1_lots >= 1 && pcf1_lots <= 64);
        let pcf = [u32::from(pcf0_lots) * 100, u32::from(pcf1_lots) * 100];

        let init_baskets: u8 = kani::any();
        let create_baskets: u8 = kani::any();
        kani::assume(init_baskets <= 32);
        kani::assume(create_baskets >= 1 && create_baskets <= 16);
        let init_b = u32::from(init_baskets);
        let create_b = u32::from(create_baskets);

        let extra0: u16 = kani::any();
        let extra1: u16 = kani::any();
        let acct_c = [
            create_b * pcf[0] + u32::from(extra0),
            create_b * pcf[1] + u32::from(extra1),
        ];
        let vault_c = [init_b * pcf[0], init_b * pcf[1]];
        let vault_etf = init_b * basket_unit;
        let acct_etf: u16 = kani::any();
        let acct_etf_u32 = u32::from(acct_etf);

        let (next_acct_c, next_vault_c, next_acct_etf, next_vault_etf) =
            apply_in_kind_creation_kernel(
                basket_unit,
                pcf,
                create_b,
                acct_c,
                vault_c,
                acct_etf_u32,
                vault_etf,
            )
            .unwrap();

        // 公理 2: 成份股股权守恒（账户 + 托管专户）
        assert_eq!(next_acct_c[0] + next_vault_c[0], acct_c[0] + vault_c[0]);
        assert_eq!(next_acct_c[1] + next_vault_c[1], acct_c[1] + vault_c[1]);
        // 公理 3: ETF 100% 物理篮子抵押守恒
        let next_baskets = init_b + create_b;
        assert_eq!(next_vault_etf, next_baskets * basket_unit);
        assert_eq!(next_acct_etf - acct_etf_u32, create_b * basket_unit);
        assert_eq!(next_vault_etf - vault_etf, create_b * basket_unit);
        assert_eq!(next_vault_c[0], next_baskets * pcf[0]);
        assert_eq!(next_vault_c[1], next_baskets * pcf[1]);
    }

    /// 证明：任意合法参数下，一级市场实物赎回转移核永不 panic/溢出，
    /// 且严格保持成份股总股本守恒与 ETF 100% 物理篮子抵押守恒。
    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_proof_in_kind_redemption_preserves_equity_and_zero_cash() {
        let basket_lots: u8 = kani::any();
        kani::assume(basket_lots >= 1 && basket_lots <= 64);
        let basket_unit = u32::from(basket_lots) * 100;

        let pcf0_lots: u8 = kani::any();
        let pcf1_lots: u8 = kani::any();
        kani::assume(pcf0_lots >= 1 && pcf0_lots <= 64);
        kani::assume(pcf1_lots >= 1 && pcf1_lots <= 64);
        let pcf = [u32::from(pcf0_lots) * 100, u32::from(pcf1_lots) * 100];

        let init_baskets: u8 = kani::any();
        let redeem_baskets: u8 = kani::any();
        kani::assume(init_baskets >= 1 && init_baskets <= 32);
        kani::assume(redeem_baskets >= 1 && redeem_baskets <= init_baskets);
        let init_b = u32::from(init_baskets);
        let redeem_b = u32::from(redeem_baskets);

        let vault_c = [init_b * pcf[0], init_b * pcf[1]];
        let vault_etf = init_b * basket_unit;
        let acct_c = [0u32, 0u32];
        let acct_etf = vault_etf;

        let (next_acct_c, next_vault_c, next_acct_etf, next_vault_etf) =
            apply_in_kind_redemption_kernel(
                basket_unit,
                pcf,
                redeem_b,
                acct_c,
                vault_c,
                acct_etf,
                vault_etf,
            )
            .unwrap();

        assert_eq!(next_acct_c[0] + next_vault_c[0], acct_c[0] + vault_c[0]);
        assert_eq!(next_acct_c[1] + next_vault_c[1], acct_c[1] + vault_c[1]);
        let next_baskets = init_b - redeem_b;
        assert_eq!(next_vault_etf, next_baskets * basket_unit);
        assert_eq!(next_acct_etf, next_vault_etf);
        assert_eq!(next_vault_c[0], next_baskets * pcf[0]);
        assert_eq!(next_vault_c[1], next_baskets * pcf[1]);
    }

    /// 证明：任意合法 PCF 股数与成份股价格下，`calculate_pcf_iopv_slice` 永不溢出或返回非正净值。
    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_proof_pcf_iopv_is_positive_and_overflow_free() {
        let basket_unit: u32 = kani::any();
        kani::assume(basket_unit >= 100 && basket_unit <= 10_000_000);
        let pcf0: u32 = kani::any();
        let pcf1: u32 = kani::any();
        kani::assume(pcf0 >= 100 && pcf0 <= 1_000_000);
        kani::assume(pcf1 >= 100 && pcf1 <= 1_000_000);
        let px0: i64 = kani::any();
        let px1: i64 = kani::any();
        kani::assume(px0 >= 1 && px0 <= 1_000_000);
        kani::assume(px1 >= 1 && px1 <= 1_000_000);

        let pairs = [(pcf0, px0), (pcf1, px1)];
        let iopv = calculate_pcf_iopv_slice(&pairs, basket_unit).unwrap();
        assert!(iopv.cents() >= 1);
    }
}
