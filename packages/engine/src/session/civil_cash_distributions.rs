//! 现金权益与受限盘前送转绑定真实行政基线、原 typed operand 和完整账户。

use super::administrative_mirror::CivilInformationError;
use super::corporate_actions::distributions_day_end::{
    DistributionIntent, DistributionSource, DistributionsDayEndError, DistributionsDayEndInput,
    WithholdingSource,
};
use super::corporate_actions::rights_offering_day_end::{
    rights_offering_day_end_candidate, RightsAccountDisposition, RightsFinalResources,
    RightsOfferingCandidateError, RightsOfferingIntent,
};
use super::*;
use crate::runtime::drive::AdministrativeBaseline;
use crate::runtime::group::GroupAccount;
use crate::runtime::world::{
    AdminCandidate, AdminOperation, AdminOperationStage, PreparedAdministrativeStages,
};
use crate::runtime::{GroupIdx, LocalIdx, RuntimeError, StockIdx};
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
enum CashPreparationError {
    #[error("{0}")]
    Runtime(#[from] RuntimeError),
    #[error("{0}")]
    Distribution(#[from] DistributionsDayEndError),
    #[error("{0}")]
    Company(#[from] crate::company::CompanySystemError),
    #[error("{0}")]
    Rights(#[from] RightsOfferingCandidateError),
}

fn invalid(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::ProtocolInvariant {
        detail: detail.into(),
    }
}

pub(super) struct CivilSettlementView {
    pub(super) accounts: BTreeMap<AccountId, (GroupIdx, LocalIdx, GroupAccount)>,
    pub(super) active_plans: bool,
}

impl CivilSettlementView {
    pub(super) fn new(
        rows: Vec<(AccountId, GroupIdx, LocalIdx, GroupAccount)>,
        active_plans: bool,
    ) -> Result<Self, RuntimeError> {
        let mut accounts = BTreeMap::new();
        let mut coordinates = BTreeSet::new();
        for (id, group, local, account) in rows {
            if !coordinates.insert((group, local))
                || accounts.insert(id, (group, local, account)).is_some()
            {
                return Err(invalid("现金权益账户或坐标重复"));
            }
        }
        Ok(Self {
            accounts,
            active_plans,
        })
    }

    fn from_baseline(baseline: &AdministrativeBaseline) -> Result<Self, RuntimeError> {
        let mut rows = Vec::with_capacity(baseline.roster.len());
        for (index, id) in baseline.roster.iter().enumerate() {
            if baseline.per_group == 0 {
                return Err(invalid("现金权益真实分组宽度为零"));
            }
            let group = GroupIdx::try_from(index / baseline.per_group)
                .map_err(|_| invalid("现金权益 group 溢出"))?;
            let local = LocalIdx::try_from(index % baseline.per_group)
                .map_err(|_| invalid("现金权益 local 溢出"))?;
            let account = baseline
                .accounts
                .get(usize::from(group))
                .filter(|(actual, _)| *actual == group)
                .and_then(|(_, rows)| rows.get(local as usize))
                .ok_or_else(|| invalid("现金权益缺真实完整组账户"))?;
            rows.push((*id, group, local, account.clone()));
        }
        Self::new(rows, !baseline.plans.active_plan_ids().is_empty())
    }
}

#[derive(Clone, Copy)]
enum IntentOperand {
    Distribution(usize),
    Rights(AdminOperation),
}

struct IntentPosition {
    intent: IntentOperand,
    stage: u32,
    group: GroupIdx,
    group_index: usize,
    local: LocalIdx,
    operation_index: usize,
}

pub(super) struct PreparedCivilCash {
    day: crate::CivilDate,
    intents: Vec<DistributionIntent>,
    positions: Vec<IntentPosition>,
    repurchase_operands: Vec<((crate::runtime::GroupIdx, u32, usize), AdminOperation)>,
    expected_accounts: BTreeMap<(GroupIdx, LocalIdx), GroupAccount>,
}

fn operation(intent: &DistributionIntent, local: LocalIdx) -> Result<AdminOperation, RuntimeError> {
    let (stock, amount, tax) = match intent {
        DistributionIntent::ShareSplitAdjustment { stock, change, .. } => {
            let qty = u32::try_from(change.unsigned_abs())
                .ok()
                .filter(|qty| *qty > 0 && *qty <= i32::MAX as u32)
                .ok_or_else(|| invalid("拆缩股数量超出行政回滚边界"))?;
            let stock = StockIdx::try_from(stock.0).map_err(|_| invalid("拆缩股证券坐标溢出"))?;
            return Ok(if *change > 0 {
                AdminOperation::ShareSplit {
                    local,
                    stock,
                    bonus_qty: qty,
                }
            } else {
                AdminOperation::ShareReduction { local, stock, qty }
            });
        }
        DistributionIntent::DividendGrossCredit { stock, amount, .. } => (*stock, *amount, false),
        DistributionIntent::DividendWithholding { stock, amount, .. } => (*stock, *amount, true),
        DistributionIntent::StockDistributionCredit { stock, shares, .. } => {
            if *shares == 0 || *shares > i32::MAX as u64 {
                return Err(invalid("送转股份必须为正且在行政可回滚数量范围内"));
            }
            return Ok(AdminOperation::ShareSplit {
                local,
                stock: StockIdx::try_from(stock.0).map_err(|_| invalid("送转证券坐标溢出"))?,
                bonus_qty: u32::try_from(*shares)
                    .map_err(|_| invalid("送转股份超出账户数量范围"))?,
            });
        }
    };
    let stock = StockIdx::try_from(stock.0).map_err(|_| invalid("现金权益证券坐标溢出"))?;
    if amount.cents() <= 0 {
        return Err(invalid("现金权益 typed operand 必须为正分额"));
    }
    Ok(if tax {
        AdminOperation::WithholdingTax {
            local,
            stock,
            amount: amount.cents(),
        }
    } else {
        AdminOperation::CashDividend {
            local,
            stock,
            amount: amount.cents(),
        }
    })
}

fn rights_payment_operation(
    intent: &RightsOfferingIntent,
    local: LocalIdx,
    stock: StockIdx,
) -> Result<AdminOperation, RuntimeError> {
    match intent {
        RightsOfferingIntent::PaymentDebit { amount, .. } if amount.cents() > 0 => {
            Ok(AdminOperation::PaymentDebit {
                local,
                stock,
                amount: amount.cents(),
            })
        }
        RightsOfferingIntent::FailureRefund { amount, .. } if amount.cents() > 0 => {
            Ok(AdminOperation::SubscriptionRefund {
                local,
                stock,
                amount: amount.cents(),
            })
        }
        RightsOfferingIntent::NewShares {
            shares,
            paid_amount,
            ..
        } if *shares > 0 && paid_amount.cents() > 0 => Ok(AdminOperation::SharesWithCost {
            local,
            stock,
            qty: u32::try_from(*shares).map_err(|_| invalid("配股新股超出账户股数范围"))?,
            subscription_cost: paid_amount.cents(),
        }),
        _ => Err(invalid("配股资金或新股操作数无效")),
    }
}

impl GameSession {
    pub(super) fn prepare_serial_cash_settlement(
        &mut self,
        day: CivilDate,
        next: CivilDate,
        market_closed: bool,
    ) -> Result<(), SessionError> {
        if !self.state.setup.rights_offering_enabled {
            return Ok(());
        }
        if self.has_current_external_runtime_authority()
            && !crate::features::RUNTIME_RIGHTS_OFFERING_SETTLEMENT_SUPPORTED
        {
            return Err(SessionError::UnsupportedCapitalBoundary(
                "外持 runtime authority 的配股结算需要真实账户静点".into(),
            ));
        }
        let fail = |detail: &str| {
            SessionError::CivilInformation(CivilInformationError::new(day, invalid(detail)))
        };
        if self
            .state
            .markets
            .values()
            .any(|market| market.resting_order_count() != 0)
            || self.state.envelope_ledger.iter().next().is_some()
        {
            return Err(fail("串行现金权益存在无法投影的在途订单资源"));
        }
        let mut rows = Vec::new();
        for (index, (id, account)) in self.state.accounts.iter().enumerate() {
            let group = GroupIdx::try_from(index / 256).map_err(|_| fail("串行账户 group 溢出"))?;
            let local = LocalIdx::try_from(index % 256).map_err(|_| fail("串行账户 local 溢出"))?;
            if account.cash().cents() < 0 {
                return Err(fail("串行账户现金为负"));
            }
            let mut raw = GroupAccount::new(account.cash().cents(), self.state.stocks.len());
            for (stock, position) in account.positions() {
                let index = stock.0 as usize;
                if index >= self.state.stocks.len() || position.t1_locked() > position.qty() {
                    return Err(fail("串行账户持仓坐标或冻结数量无效"));
                }
                raw.shares[index] = position.qty();
                raw.frozen_today[index] = position.t1_locked();
                raw.invested_cents[index] = position.invested_cents();
                raw.recovered_cents[index] = position.recovered_cents();
                raw.ever_held[index] = position.qty() == 0;
            }
            rows.push((*id, group, local, raw));
        }
        let view = CivilSettlementView::new(rows, !self.state.plans.active_plan_ids().is_empty())
            .map_err(|source| {
            SessionError::CivilInformation(CivilInformationError::new(day, source))
        })?;
        self.prepare_ordinary_tax_day_end(day, market_closed)?;
        let (stages, prepared) = self.prepare_civil_cash_distributions_with_view(day, &view)?;
        let accounts = prepared.apply_serial(&view, &stages)?;
        for (id, (group, local, _)) in &view.accounts {
            if let Some(raw) = accounts.get(&(*group, *local)) {
                let account = self.administrative_account(*id, raw).map_err(|source| {
                    SessionError::CivilInformation(CivilInformationError::new(day, source))
                })?;
                self.state.accounts.insert(*id, account);
            }
        }
        self.prepare_serial_rights_ex_anchors(next)?;
        Ok(())
    }

    /// 只安装到 civil shadow；真实账户、公司付款与税账均在同一个 Admin 成功尾发布。
    pub(super) fn prepare_civil_cash_distributions(
        &mut self,
        day: crate::CivilDate,
        baseline: &AdministrativeBaseline,
    ) -> Result<(Vec<AdminOperationStage>, PreparedCivilCash), SessionError> {
        let view = CivilSettlementView::from_baseline(baseline).map_err(|source| {
            SessionError::CivilInformation(CivilInformationError::new(day, source))
        })?;
        self.prepare_civil_cash_distributions_with_view(day, &view)
    }

    pub(super) fn prepare_civil_cash_distributions_with_view(
        &mut self,
        day: crate::CivilDate,
        view: &CivilSettlementView,
    ) -> Result<(Vec<AdminOperationStage>, PreparedCivilCash), SessionError> {
        let result: Result<_, CashPreparationError> = (|| {
            let mut owners = BTreeMap::new();
            let mut available = BTreeMap::new();
            let mut raw_accounts = BTreeMap::new();
            for (id, (group, local, raw)) in &view.accounts {
                owners.insert(*id, (*group, *local));
                available.insert(*id, Money::from_cents(raw.cash));
                raw_accounts.insert((*group, *local), raw.clone());
            }
            let mut prepared = PreparedCivilCash {
                day,
                intents: Vec::new(),
                positions: Vec::new(),
                repurchase_operands: Vec::new(),
                expected_accounts: BTreeMap::new(),
            };
            let Some(actions) = self.state.companies.corporate_actions() else {
                return Ok((Vec::new(), prepared));
            };
            let system = self
                .state
                .companies
                .company_system()
                .ok_or_else(|| invalid("现金权益缺 CompanySystem"))?;
            let mode = self
                .state
                .setup
                .dividend_tax_mode
                .ok_or_else(|| invalid("现金权益缺开局税务模式"))?;
            let mut candidate =
                actions.cash_distributions_day_end_candidate(DistributionsDayEndInput {
                    day,
                    calendar: self.state.civil_clock.calendar(),
                    catalog: &self.state.stocks,
                    company_system: system,
                    available_cash: &available,
                    tax_mode: mode,
                    flat_withholding_bp: self.state.setup.flat_withholding_bp,
                    capital_reserve_tax_sources: &BTreeMap::new(),
                })?;
            let next = day.next().map_err(|error| invalid(error.to_string()))?;
            if self.validate_stock_opening_scope(next, view)? {
                candidate.prepare_stock_opening(&DistributionsDayEndInput {
                    day: next,
                    calendar: self.state.civil_clock.calendar(),
                    catalog: &self.state.stocks,
                    company_system: system,
                    available_cash: &available,
                    tax_mode: mode,
                    flat_withholding_bp: self.state.setup.flat_withholding_bp,
                    capital_reserve_tax_sources: &BTreeMap::new(),
                })?;
            }
            if self.validate_split_opening_scope(next, view)? {
                candidate.prepare_split_opening(&DistributionsDayEndInput {
                    day: next,
                    calendar: self.state.civil_clock.calendar(),
                    catalog: &self.state.stocks,
                    company_system: system,
                    available_cash: &available,
                    tax_mode: mode,
                    flat_withholding_bp: self.state.setup.flat_withholding_bp,
                    capital_reserve_tax_sources: &BTreeMap::new(),
                })?;
            }
            candidate
                .company_system
                .validate_cash_dividend_books(&candidate.actions.dividends)?;
            let mut plan_stocks = BTreeMap::new();
            for book in &candidate.actions.dividends {
                let stock = self
                    .state
                    .stocks
                    .id(&book.plan().stock.0)
                    .ok_or_else(|| invalid("现金分红方案证券不在目录"))?;
                if plan_stocks
                    .insert(book.plan().plan_id.clone(), stock)
                    .is_some()
                {
                    return Err(invalid("现金分红方案身份重复").into());
                }
            }
            let mut stock_sources = BTreeMap::new();
            let mut split_sources = BTreeMap::new();
            let mut gross_sources = BTreeMap::new();
            for source in &candidate.sources {
                match source {
                    DistributionSource::ShareSplit {
                        event_id,
                        holder,
                        stock,
                        change,
                    } => {
                        let crate::company::share_registry::HolderId::Account(account) = holder
                        else {
                            return Err(invalid("拆缩股缺真实账户来源").into());
                        };
                        let book = candidate
                            .actions
                            .share_splits
                            .iter()
                            .find(|book| book.plan().event_id == *event_id)
                            .ok_or_else(|| invalid("拆缩股来源缺事件"))?;
                        if book.settled_on() != Some(next)
                            || self.state.stocks.id(&book.plan().stock.0) != Some(*stock)
                            || !book.receipt().is_some_and(|receipt| {
                                receipt.holders.iter().any(|row| {
                                    row.holder == *holder
                                        && i128::from(row.new_shares)
                                            - i128::from(row.original_shares)
                                            == *change
                                })
                            })
                            || split_sources
                                .insert((event_id.clone(), *account, *stock), *change)
                                .is_some()
                        {
                            return Err(invalid("拆缩股来源与冻结换算不符").into());
                        }
                    }
                    DistributionSource::SimpleSyntheticDividend {
                        payment_id,
                        plan_id,
                        holder,
                        stock,
                        gross,
                    } => {
                        if plan_stocks.get(plan_id) != Some(stock) {
                            return Err(invalid("税前股利原意图证券与方案不一致").into());
                        }
                        if let crate::company::share_registry::HolderId::Account(account) = holder {
                            if gross_sources
                                .insert(
                                    (payment_id.clone(), plan_id.clone(), *account, *stock),
                                    *gross,
                                )
                                .is_some()
                            {
                                return Err(invalid("现金股利公司来源重复").into());
                            }
                        }
                    }
                    DistributionSource::StockDistribution {
                        event_id,
                        holder,
                        stock,
                        shares,
                        ..
                    } => {
                        let crate::company::share_registry::HolderId::Account(account) = holder
                        else {
                            return Err(invalid("生产送转来源必须是真实账户").into());
                        };
                        let book = candidate
                            .actions
                            .stock_distributions
                            .iter()
                            .find(|book| book.plan().event_id == *event_id)
                            .ok_or_else(|| invalid("送转来源缺少事件"))?;
                        let receipt = book
                            .receipt()
                            .ok_or_else(|| invalid("送转来源缺少冻结分配"))?;
                        if book.credited_on() != Some(next)
                            || self.state.stocks.id(&book.plan().stock.0) != Some(*stock)
                            || !receipt
                                .holders
                                .iter()
                                .any(|row| row.holder == *holder && row.whole_shares == *shares)
                            || stock_sources
                                .insert((event_id.clone(), *account, *stock), *shares)
                                .is_some()
                        {
                            return Err(invalid("送转来源与唯一冻结分配不一致").into());
                        }
                    }
                }
            }
            let mut gross_receipts = BTreeMap::new();
            for receipt in candidate
                .actions
                .account_gross_receipts
                .iter()
                .filter(|receipt| receipt.paid_on == day)
            {
                if gross_receipts
                    .insert(
                        (
                            receipt.payment_id.clone(),
                            receipt.plan_id.clone(),
                            receipt.account,
                        ),
                        receipt.gross,
                    )
                    .is_some()
                {
                    return Err(invalid("现金股利税前回执重复").into());
                }
            }
            let mut flat_receipts = BTreeMap::new();
            for receipt in candidate
                .actions
                .flat_withholding_receipts
                .iter()
                .filter(|receipt| receipt.paid_on == day && receipt.withheld.cents() > 0)
            {
                if flat_receipts
                    .insert(
                        (
                            receipt.payment_id.clone(),
                            receipt.plan_id.clone(),
                            receipt.account,
                        ),
                        receipt.withheld,
                    )
                    .is_some()
                {
                    return Err(invalid("简税代扣回执重复").into());
                }
            }
            let mut collections = BTreeMap::new();
            for book in &candidate.actions.dividend_tax_books {
                if let Some(receipt) = book
                    .collections()
                    .last()
                    .filter(|receipt| receipt.day == day && receipt.collected.cents() > 0)
                {
                    let stock = self
                        .state
                        .stocks
                        .id(&book.stock().0)
                        .ok_or_else(|| invalid("个人收缴证券不在目录"))?;
                    if collections
                        .insert(
                            (book.account(), stock, receipt.event_id.clone()),
                            receipt.collected,
                        )
                        .is_some()
                    {
                        return Err(invalid("个人收缴回执重复").into());
                    }
                }
            }
            let mut stages: Vec<AdminOperationStage> = Vec::new();
            let mut flat_offsets = BTreeMap::<GroupIdx, usize>::new();
            let mut prior_tax = None;
            for (intent_index, intent) in candidate.intents.iter().enumerate() {
                let (account, is_tax) = match intent {
                    DistributionIntent::ShareSplitAdjustment {
                        event_id,
                        account,
                        stock,
                        change,
                        available_on,
                    } => {
                        if *available_on != next
                            || split_sources.remove(&(event_id.clone(), *account, *stock))
                                != Some(*change)
                        {
                            return Err(invalid("拆缩股意图缺唯一冻结来源").into());
                        }
                        (*account, false)
                    }
                    DistributionIntent::DividendGrossCredit {
                        account,
                        payment_id,
                        plan_id,
                        stock,
                        amount,
                    } => {
                        if gross_sources.remove(&(
                            payment_id.clone(),
                            plan_id.clone(),
                            *account,
                            *stock,
                        )) != Some(*amount)
                            || gross_receipts.remove(&(
                                payment_id.clone(),
                                plan_id.clone(),
                                *account,
                            )) != Some(*amount)
                        {
                            return Err(invalid("现金股利缺唯一同源公司来源或税前回执").into());
                        }
                        (*account, false)
                    }
                    DistributionIntent::DividendWithholding {
                        account,
                        stock,
                        amount,
                        source,
                    } => {
                        let actual = match source {
                            WithholdingSource::FlatPayment {
                                payment_id,
                                plan_id,
                            } => {
                                if plan_stocks.get(plan_id) != Some(stock) {
                                    return Err(invalid("简税原意图证券与付款方案不一致").into());
                                }
                                flat_receipts.remove(&(
                                    payment_id.clone(),
                                    plan_id.clone(),
                                    *account,
                                ))
                            }
                            WithholdingSource::IndividualCollection { collection_id } => {
                                collections.remove(&(*account, *stock, collection_id.clone()))
                            }
                        };
                        if actual != Some(*amount) {
                            return Err(invalid("扣税意图缺唯一真实候选收缴来源").into());
                        }
                        (*account, true)
                    }
                    DistributionIntent::StockDistributionCredit {
                        event_id,
                        account,
                        stock,
                        shares,
                        available_on,
                    } => {
                        if *available_on != next
                            || stock_sources.remove(&(event_id.clone(), *account, *stock))
                                != Some(*shares)
                        {
                            return Err(invalid("送转意图缺少同日唯一真实来源").into());
                        }
                        (*account, false)
                    }
                };
                let &(group, local) = owners
                    .get(&account)
                    .ok_or_else(|| invalid("现金权益账户不在真实 Owner 名册"))?;
                let typed = operation(intent, local)?;
                // 按原意图连续段分 stage，不重排同账户的 credit／tax，保留 checked overflow 顺序。
                if prior_tax != Some(is_tax) {
                    stages.push(AdminOperationStage {
                        operations: Vec::new(),
                    });
                    prior_tax = Some(is_tax);
                }
                let stage =
                    u32::try_from(stages.len() - 1).map_err(|_| invalid("现金权益 stage 溢出"))?;
                let rows = &mut stages.last_mut().expect("刚建立当前连续段").operations;
                let group_index = match rows.iter().position(|(actual, _)| *actual == group) {
                    Some(index) => {
                        rows[index].1.push(typed);
                        index
                    }
                    None => {
                        rows.push((group, vec![typed]));
                        rows.len() - 1
                    }
                };
                let offset = flat_offsets.entry(group).or_default();
                prepared.positions.push(IntentPosition {
                    intent: IntentOperand::Distribution(intent_index),
                    stage,
                    group,
                    group_index,
                    local,
                    operation_index: *offset,
                });
                *offset = offset
                    .checked_add(1)
                    .ok_or_else(|| invalid("现金权益 flat index 溢出"))?;
                // 未触及的真实账户沿基线保持原值，不以零值或另一账户代替。
                let raw = prepared
                    .expected_accounts
                    .entry((group, local))
                    .or_insert_with(|| raw_accounts[&(group, local)].clone());
                match typed {
                    AdminOperation::CashDividend { amount, .. } => {
                        raw.cash = raw
                            .cash
                            .checked_add(amount)
                            .ok_or_else(|| invalid("现金股利溢出"))?;
                    }
                    AdminOperation::WithholdingTax { amount, .. } => {
                        raw.cash = raw
                            .cash
                            .checked_sub(amount)
                            .filter(|cash| *cash >= 0)
                            .ok_or_else(|| invalid("现金权益预期现金不足"))?;
                    }
                    AdminOperation::ShareSplit {
                        stock, bonus_qty, ..
                    } => {
                        raw.shares[usize::from(stock)] = raw.shares[usize::from(stock)]
                            .checked_add(bonus_qty)
                            .ok_or_else(|| invalid("送转完整账户股数溢出"))?;
                        raw.ever_held[usize::from(stock)] = false;
                    }
                    AdminOperation::ShareReduction { stock, qty, .. } => {
                        let index = usize::from(stock);
                        raw.shares[index] = raw.shares[index]
                            .checked_sub(qty)
                            .ok_or_else(|| invalid("缩股股份不足"))?;
                        if raw.shares[index] == 0 {
                            raw.invested_cents[index] = 0;
                            raw.recovered_cents[index] = 0;
                            raw.ever_held[index] = true;
                        } else {
                            raw.ever_held[index] = false;
                        }
                    }
                    _ => unreachable!("operation 只生成现金权益与股份原语"),
                }
            }
            if !split_sources.is_empty()
                || !stock_sources.is_empty()
                || !gross_sources.is_empty()
                || !gross_receipts.is_empty()
                || !flat_receipts.is_empty()
                || !collections.is_empty()
            {
                return Err(invalid("现金候选存在未被原 typed 意图消费的付款或收缴事实").into());
            }
            for (account, expected_cash) in &candidate.projected_available_cash {
                let &(group, local) = owners
                    .get(account)
                    .ok_or_else(|| invalid("现金权益候选额外账户"))?;
                let raw = prepared
                    .expected_accounts
                    .get(&(group, local))
                    .unwrap_or(&raw_accounts[&(group, local)]);
                if raw.cash != expected_cash.cents() {
                    return Err(invalid("现金权益候选与完整账户预期金额不一致").into());
                }
            }
            if candidate.projected_available_cash.len() != available.len() {
                return Err(invalid("现金权益候选漏真实账户").into());
            }
            // 缴款和失败退款复用同一真实账户行政事务。
            let payment_active = candidate.actions.rights_offerings.iter().any(|book| {
                (book.status() == &crate::company::rights_offering::RightsOfferingStatus::Entitled
                    && book.plan().payment_window_contains(day))
                    || (book.status()
                        == &crate::company::rights_offering::RightsOfferingStatus::Closed
                        && day >= book.plan().settlement_on)
            });
            if payment_active {
                let mut resources = BTreeMap::new();
                let mut personal_accounts = BTreeSet::new();
                for (account, cash) in &candidate.projected_available_cash {
                    let kind = self
                        .state
                        .accounts
                        .get(account)
                        .ok_or_else(|| invalid("配股账户缺少身份"))?
                        .kind();
                    if mode
                        == crate::company::cash_dividend_tax::CashDividendTaxMode::AShareIndividual
                        && corporate_actions::taxpayer_identity_of_kind(kind)
                            == TaxpayerIdentity::Personal
                    {
                        personal_accounts.insert(*account);
                    }
                    resources.insert(
                        *account,
                        RightsFinalResources {
                            available_cash: *cash,
                            kind,
                        },
                    );
                }
                let rights = rights_offering_day_end_candidate(
                    &candidate.actions,
                    day,
                    self.state.civil_clock.calendar(),
                    &resources,
                    &personal_accounts,
                )?;
                if rights.registries != candidate.actions.registries
                    || rights.dividend_tax_books != candidate.actions.dividend_tax_books
                {
                    return Err(invalid("配股名册或税账候选与同一 typed 日结不一致").into());
                }
                let mut receipts = BTreeMap::new();
                for result in &rights.results {
                    let (kind, amount, shares) = match &result.disposition {
                        RightsAccountDisposition::PreparedSubscription => {
                            (0u8, result.paid_amount, 0)
                        }
                        RightsAccountDisposition::PreparedSettlement
                            if result.refunded_amount > Money::ZERO =>
                        {
                            (1u8, result.refunded_amount, 0)
                        }
                        RightsAccountDisposition::PreparedSettlement => {
                            (2u8, result.paid_amount, result.paid_shares)
                        }
                        RightsAccountDisposition::Rejected { .. } => continue,
                    };
                    if amount > Money::ZERO
                        && receipts
                            .insert(
                                (
                                    kind,
                                    result.request.event_id.clone(),
                                    result.request.account,
                                    result.request.submitted_on,
                                ),
                                (amount, shares),
                            )
                            .is_some()
                    {
                        return Err(invalid("配股资金申请身份重复").into());
                    }
                }
                if !rights.intents.is_empty() {
                    stages.push(AdminOperationStage {
                        operations: Vec::new(),
                    });
                }
                for intent in &rights.intents {
                    let (kind, request, amount, shares) = match intent {
                        RightsOfferingIntent::PaymentDebit { request, amount } => {
                            (0u8, request, amount, 0u64)
                        }
                        RightsOfferingIntent::FailureRefund { request, amount } => {
                            (1u8, request, amount, 0u64)
                        }
                        RightsOfferingIntent::NewShares {
                            request,
                            shares,
                            paid_amount,
                            ..
                        } => (2u8, request, paid_amount, *shares),
                    };
                    if receipts.remove(&(
                        kind,
                        request.event_id.clone(),
                        request.account,
                        request.submitted_on,
                    )) != Some((*amount, shares))
                    {
                        return Err(invalid("配股资金操作缺少唯一回执").into());
                    }
                    let book = rights
                        .rights_offerings
                        .iter()
                        .find(|book| book.plan().event_id == request.event_id)
                        .ok_or_else(|| invalid("配股扣款缺少方案"))?;
                    if let RightsOfferingIntent::NewShares {
                        stock: issued_stock,
                        ..
                    } = intent
                    {
                        if issued_stock != &book.plan().stock {
                            return Err(invalid("配股新股证券与方案不一致").into());
                        }
                    }
                    let stock_id = self
                        .state
                        .stocks
                        .id(&book.plan().stock.0)
                        .ok_or_else(|| invalid("配股扣款证券不在目录"))?;
                    let stock =
                        StockIdx::try_from(stock_id.0).map_err(|_| invalid("配股证券坐标溢出"))?;
                    let &(group, local) = owners
                        .get(&request.account)
                        .ok_or_else(|| invalid("配股扣款账户不在真实 Owner 名册"))?;
                    let typed = rights_payment_operation(intent, local, stock)?;
                    let stage =
                        u32::try_from(stages.len() - 1).map_err(|_| invalid("配股 stage 溢出"))?;
                    let rows = &mut stages.last_mut().expect("已建立缴款阶段").operations;
                    let group_index = match rows.iter().position(|(actual, _)| *actual == group) {
                        Some(index) => {
                            rows[index].1.push(typed);
                            index
                        }
                        None => {
                            rows.push((group, vec![typed]));
                            rows.len() - 1
                        }
                    };
                    let offset = flat_offsets.entry(group).or_default();
                    prepared.positions.push(IntentPosition {
                        intent: IntentOperand::Rights(typed),
                        stage,
                        group,
                        group_index,
                        local,
                        operation_index: *offset,
                    });
                    *offset = offset
                        .checked_add(1)
                        .ok_or_else(|| invalid("配股 flat index 溢出"))?;
                    let raw = prepared
                        .expected_accounts
                        .entry((group, local))
                        .or_insert_with(|| raw_accounts[&(group, local)].clone());
                    match typed {
                        AdminOperation::PaymentDebit { amount, .. } => {
                            raw.cash = raw
                                .cash
                                .checked_sub(amount)
                                .filter(|cash| *cash >= 0)
                                .ok_or_else(|| invalid("配股余额不足"))?
                        }
                        AdminOperation::SubscriptionRefund { amount, .. } => {
                            raw.cash = raw
                                .cash
                                .checked_add(amount)
                                .ok_or_else(|| invalid("配股退款溢出"))?
                        }
                        AdminOperation::SharesWithCost {
                            qty,
                            subscription_cost,
                            ..
                        } => {
                            let index = usize::from(stock);
                            raw.shares[index] = raw.shares[index]
                                .checked_add(qty)
                                .ok_or_else(|| invalid("配股股份溢出"))?;
                            raw.invested_cents[index] = raw.invested_cents[index]
                                .checked_add(subscription_cost)
                                .ok_or_else(|| invalid("配股成本溢出"))?;
                            raw.ever_held[index] = false;
                        }
                        _ => unreachable!("配股只准备资金与新股操作"),
                    }
                }
                if !receipts.is_empty() {
                    return Err(invalid("配股实缴回执缺少扣款意图").into());
                }
                for fact in &rights.finance_settlements {
                    let book = rights
                        .rights_offerings
                        .iter()
                        .find(|book| book.plan().event_id == fact.event_id)
                        .ok_or_else(|| invalid("配股退款缺少账簿"))?;
                    let settlement = book.settlement().ok_or_else(|| invalid("配股缺结算回执"))?;
                    if fact.settled_on != day
                        || settlement.settlement_on != day
                        || (settlement.failed
                            && (fact.issued_shares != 0 || fact.proceeds != Money::ZERO))
                        || (!settlement.failed
                            && (!matches!(mode, crate::company::cash_dividend_tax::CashDividendTaxMode::Exempt | crate::company::cash_dividend_tax::CashDividendTaxMode::FlatWithholding)
                                || fact.issued_shares != settlement.total_paid_shares
                                || fact.proceeds != settlement.total_paid_amount))
                    {
                        return Err(invalid("配股公司资本与结算回执不一致").into());
                    }
                    candidate.company_system.record_rights_offering_settlement(
                        &fact.issuer,
                        &fact.event_id,
                        fact.settled_on,
                        fact.issued_shares,
                        crate::accounting::AccountingAmount::from_money(fact.proceeds),
                    )?;
                }
                candidate.actions.rights_offerings = rights.rights_offerings;
                candidate.actions.rights_subscription_queue = rights.rights_subscription_queue;
                candidate.actions.rejected_rights_subscriptions =
                    rights.rejected_rights_subscriptions;
                candidate
                    .company_system
                    .validate_rights_offering_books(&candidate.actions.rights_offerings)?;
            }
            prepared.intents = candidate.intents;
            let SessionCompanies::CompanySystem(state) = &mut self.state.companies else {
                unreachable!("候选来自同一公司容器")
            };
            state.system = Arc::new(candidate.company_system);
            state.corporate_actions = candidate.actions;
            Ok((stages, prepared))
        })();
        result.map_err(|source| {
            SessionError::CivilInformation(CivilInformationError::new(day, source))
        })
    }
}

impl PreparedCivilCash {
    pub(super) fn apply_serial(
        &self,
        view: &CivilSettlementView,
        stages: &[AdminOperationStage],
    ) -> Result<BTreeMap<(GroupIdx, LocalIdx), GroupAccount>, SessionError> {
        let apply = || -> Result<_, RuntimeError> {
            let mut expected = BTreeMap::new();
            for position in &self.positions {
                let typed = match position.intent {
                    IntentOperand::Distribution(index) => {
                        operation(&self.intents[index], position.local)?
                    }
                    IntentOperand::Rights(typed) => typed,
                };
                if expected
                    .insert(
                        (position.group, position.stage, position.operation_index),
                        typed,
                    )
                    .is_some()
                {
                    return Err(invalid("现金权益原意图坐标重复"));
                }
            }
            for (key, operation) in &self.repurchase_operands {
                if expected.insert(*key, *operation).is_some() {
                    return Err(invalid("回购原意图坐标重复"));
                }
            }
            let mut accounts: BTreeMap<_, _> = view
                .accounts
                .values()
                .map(|(group, local, account)| ((*group, *local), account.clone()))
                .collect();
            let mut touched = BTreeSet::new();
            let mut offsets = BTreeMap::<GroupIdx, usize>::new();
            for (stage_index, stage) in stages.iter().enumerate() {
                let stage_index =
                    u32::try_from(stage_index).map_err(|_| invalid("现金权益 stage 溢出"))?;
                for (group, operations) in &stage.operations {
                    for operation in operations {
                        let offset = offsets.entry(*group).or_default();
                        if expected.remove(&(*group, stage_index, *offset)) != Some(*operation) {
                            return Err(invalid("现金权益原意图与 serial typed operand 不一致"));
                        }
                        *offset = offset
                            .checked_add(1)
                            .ok_or_else(|| invalid("现金权益 flat index 溢出"))?;
                        let (local, stock) = operation.coordinates();
                        let account = accounts
                            .get_mut(&(*group, local))
                            .ok_or_else(|| invalid("现金权益 operand 缺少完整账户"))?;
                        crate::runtime::group::admin_transaction::apply_operation(
                            account, stock, *operation,
                        )?;
                        touched.insert((*group, local));
                    }
                }
            }
            if !expected.is_empty() {
                return Err(invalid("现金权益漏原 typed operand"));
            }
            let actual: BTreeMap<_, _> = accounts
                .into_iter()
                .filter(|(key, _)| touched.contains(key))
                .collect();
            if actual != self.expected_accounts {
                return Err(invalid("现金权益最终完整 GroupAccount 与原意图不一致"));
            }
            Ok(actual)
        };
        apply().map_err(|source| {
            SessionError::CivilInformation(CivilInformationError::new(self.day, source))
        })
    }

    /// 回购阶段仍由原 checked apply 预演，完整账户与原 typed operand 一起核验。
    pub(super) fn include_repurchase(
        &mut self,
        baseline: &AdministrativeBaseline,
        cash: &[AdminOperationStage],
        extra: &[AdminOperationStage],
        payload: Option<&crate::runtime::RepurchasePreparePayload>,
    ) -> Result<(), SessionError> {
        let Some(payload) = payload else {
            return Ok(());
        };
        let mut offsets = BTreeMap::<crate::runtime::GroupIdx, usize>::new();
        for stage in cash {
            for (group, ops) in &stage.operations {
                *offsets.entry(*group).or_default() += ops.len();
            }
        }
        for (group, rows) in &payload.groups {
            for row in rows {
                self.expected_accounts
                    .entry((*group, row.local))
                    .or_insert_with(|| {
                        baseline.accounts[*group as usize].1[row.local as usize].clone()
                    });
            }
        }
        for (index, stage) in extra.iter().enumerate() {
            for (group, ops) in &stage.operations {
                for (within, operation) in ops.iter().enumerate() {
                    let offset = *offsets.get(group).unwrap_or(&0);
                    self.repurchase_operands.push((
                        (*group, (cash.len() + index) as u32, offset + within),
                        *operation,
                    ));
                    if !matches!(operation, AdminOperation::CloseIssuerRepurchase { .. }) {
                        let (local, _) = operation.coordinates();
                        let account = self
                            .expected_accounts
                            .get_mut(&(*group, local))
                            .ok_or_else(|| {
                                SessionError::CivilInformation(CivilInformationError::new(
                                    self.day,
                                    invalid("回购 operand 缺少完整账户"),
                                ))
                            })?;
                        crate::runtime::group::admin_transaction::apply_operation(
                            account,
                            operation.coordinates().1,
                            *operation,
                        )
                        .map_err(|source| {
                            SessionError::CivilInformation(CivilInformationError::new(
                                self.day, source,
                            ))
                        })?;
                    }
                }
                *offsets.entry(*group).or_default() += ops.len();
            }
        }
        Ok(())
    }

    pub(super) fn inspect(
        &self,
        candidate: &AdminCandidate,
        stages: Option<&PreparedAdministrativeStages<'_>>,
    ) -> Result<(), SessionError> {
        let verify = (|| {
            if self.positions.is_empty()
                && self.repurchase_operands.is_empty()
                && self.expected_accounts.is_empty()
            {
                if stages.is_some_and(|source| {
                    !source.operands().is_empty() || !source.tax_projections().is_empty()
                }) {
                    return Err(invalid("空现金权益意图不应含非空阶段来源"));
                }
                return Ok(());
            }
            let stages = stages.ok_or_else(|| invalid("现金权益缺同 pending 实际阶段来源"))?;
            let mut expected = BTreeMap::new();
            let mut tax = BTreeMap::new();
            for position in &self.positions {
                let typed = match position.intent {
                    IntentOperand::Distribution(index) => {
                        operation(&self.intents[index], position.local)?
                    }
                    IntentOperand::Rights(typed) => typed,
                };
                let key = (position.group, position.stage, position.operation_index);
                if expected.insert(key, typed).is_some() {
                    return Err(invalid("现金权益原意图坐标重复"));
                }
                if let AdminOperation::WithholdingTax {
                    local,
                    stock,
                    amount,
                } = typed
                {
                    tax.insert(key, (position.group_index, local, stock, amount));
                }
            }
            expected.extend(self.repurchase_operands.iter().copied());
            for operand in stages.operands() {
                let key = (operand.group, operand.stage_index, operand.operation_index);
                if expected.remove(&key).as_ref() != Some(operand.operation) {
                    return Err(invalid("现金权益原意图与借用的真实 typed operand 不一致"));
                }
            }
            if !expected.is_empty() {
                return Err(invalid("现金权益漏原 typed operand"));
            }
            for projection in stages.tax_projections() {
                if projection.id != candidate.id {
                    return Err(invalid("现金权益税阶段不属于同一次 Admin id"));
                }
                let stage = projection
                    .stage_index
                    .ok_or_else(|| invalid("现金权益税阶段缺 stage index"))?;
                for actual in &projection.operations {
                    if tax.remove(&(actual.group, stage, actual.operation_index))
                        != Some((
                            actual.group_index,
                            actual.local,
                            actual.stock,
                            actual.amount,
                        ))
                    {
                        return Err(invalid("现金权益收缴来源与真实税阶段投影不一致"));
                    }
                }
            }
            if !tax.is_empty() {
                return Err(invalid("现金权益遗漏实际税阶段投影"));
            }
            let mut actual = BTreeMap::new();
            for group in &candidate.groups {
                for (local, account) in &group.accounts {
                    if actual
                        .insert((group.group, *local), account.as_ref().clone())
                        .is_some()
                    {
                        return Err(invalid("现金权益最终账户重复"));
                    }
                }
            }
            if actual != self.expected_accounts {
                return Err(invalid("现金权益最终完整 GroupAccount 与原意图不一致"));
            }
            Ok(())
        })();
        verify.map_err(|source| {
            SessionError::CivilInformation(CivilInformationError::new(self.day, source))
        })
    }
}

#[cfg(test)]
mod rights_payment_tests {
    use super::*;
    use crate::session::corporate_actions::rights_offering_day_end::{
        RightsOfferingIntent, RightsRequestKey,
    };

    #[test]
    fn settlement_view_rejects_duplicate_account_or_coordinates() {
        let account = GroupAccount::new(100, 1);
        assert!(CivilSettlementView::new(
            vec![
                (AccountId(1), 0, 0, account.clone()),
                (AccountId(1), 0, 1, account.clone())
            ],
            false
        )
        .is_err());
        assert!(CivilSettlementView::new(
            vec![
                (AccountId(1), 0, 0, account.clone()),
                (AccountId(2), 0, 0, account)
            ],
            false
        )
        .is_err());
    }

    #[test]
    fn serial_settlement_checks_operands_and_complete_account() {
        let account = GroupAccount::new(100, 1);
        let view = CivilSettlementView::new(vec![(AccountId(1), 0, 0, account)], false).unwrap();
        let op = AdminOperation::PaymentDebit {
            local: 0,
            stock: 0,
            amount: 40,
        };
        let mut expected = GroupAccount::new(60, 1);
        let mut prepared = PreparedCivilCash {
            day: crate::CivilDate::from_iso("2030-06-04").unwrap(),
            intents: vec![],
            positions: vec![IntentPosition {
                intent: IntentOperand::Rights(op),
                stage: 0,
                group: 0,
                group_index: 0,
                local: 0,
                operation_index: 0,
            }],
            repurchase_operands: vec![],
            expected_accounts: BTreeMap::from([((0, 0), expected.clone())]),
        };
        let stages = vec![AdminOperationStage {
            operations: vec![(0, vec![op])],
        }];
        assert_eq!(
            prepared.apply_serial(&view, &stages).unwrap()[&(0, 0)],
            expected
        );
        let wrong = vec![AdminOperationStage {
            operations: vec![(
                0,
                vec![AdminOperation::PaymentDebit {
                    local: 0,
                    stock: 0,
                    amount: 41,
                }],
            )],
        }];
        assert!(prepared.apply_serial(&view, &wrong).is_err());
        expected.cash = 59;
        prepared.expected_accounts.insert((0, 0), expected);
        assert!(prepared.apply_serial(&view, &stages).is_err());
    }

    #[test]
    fn failed_subscription_refund_uses_dedicated_credit_operand() {
        let request = RightsRequestKey {
            event_id: "退款测试".into(),
            account: AccountId(3),
            submitted_on: crate::CivilDate::from_iso("2030-06-04").unwrap(),
        };
        let intent = RightsOfferingIntent::FailureRefund {
            request,
            amount: Money::from_cents(2500),
        };
        assert_eq!(
            rights_payment_operation(&intent, 2, 1).unwrap(),
            AdminOperation::SubscriptionRefund {
                local: 2,
                stock: 1,
                amount: 2500
            }
        );
    }

    #[test]
    fn rights_payment_uses_dedicated_debit_operand_and_checks_amount() {
        let request = RightsRequestKey {
            event_id: "配股测试".into(),
            account: AccountId(3),
            submitted_on: crate::CivilDate::from_iso("2030-06-04").unwrap(),
        };
        let intent = RightsOfferingIntent::PaymentDebit {
            request,
            amount: Money::from_cents(2500),
        };
        assert_eq!(
            rights_payment_operation(&intent, 2, 1).unwrap(),
            AdminOperation::PaymentDebit {
                local: 2,
                stock: 1,
                amount: 2500
            }
        );
    }
}
