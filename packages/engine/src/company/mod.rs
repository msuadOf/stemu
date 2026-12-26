//! 公司域：公司实体、开局账套、外部对手方、四行业经营会计与公司行为建模。
//!
//! 资金边界：公司经营资金只存在于公司账套（[`Books`]，现金走科目
//! 1001/1002），外部商业对手方用独立 `CounterpartyId`；投资者交易 `Account`
//! 与公司账套互不复用。发行人映射要求股本精确匹配（`issued_shares` == 股票
//! `total_shares`），不依据初始股价反推任何资产负债价值。Simple 允许开局
//! 按显式虚拟估值倍率反推初值，后续结算和恢复不重新锚定股价。
//!
//! 本模块提供公司实体、显式平衡开局账套、合同与授信数据、四行业处理器，
//! 以及自然日经营演化、事件目录、到期调度、RNG 分流与前史生成
//! （`operations`/`events`/`scheduler`/`rng`）；公司行为（现金分红/送转/
//! 拆股/配股/回购）的登记、税务、方案事实和除息计算由对应子模块提供——
//! 公司行为的登记与方案事实不等于已完成投资者付款（落账通道见日终编排）。
//! Simple 公司现金只作账面展示，不是实际分红预算。报表由 `accounting` 提供，
//! 历史公开库由 `information` 提供，会话装配由 `session` 负责。
//! 公司注册表独立构建，不依赖 `session`；依赖方向为 session → company。

pub mod api;
pub(crate) mod assembly;
pub mod bank;
pub mod capabilities;
pub mod config;
mod contracts;
mod correction;
pub(crate) use correction::{PreparedSimpleDisclosureCorrection, SimpleDisclosureCorrectionInput};
mod counterparty;
pub mod customer_finance;
mod defaults;
mod error;
pub mod events;
pub mod groups;
pub mod identity;
pub(crate) mod income_tax;
pub mod industrial;
pub mod insurance;
pub mod issuer_repurchase;
mod opening;
pub mod operations;
pub mod persistence;
pub mod query;
mod read_facts;
pub mod real_estate;
pub(crate) mod report_correction;
pub mod rights_offering;
pub mod rng;
pub mod scheduler;
pub mod share_registry;
pub mod share_split;
pub mod simple;
mod spec;
pub mod stock_distribution;
mod system;
pub use read_facts::{CompanyReadFacts, CompanyReadFactsError};
pub use system::{CompanySystem, CompanySystemError};
pub mod cash_dividend_tax;
pub use cash_dividend_tax::{CashDividendTaxBook, CashDividendTaxMode, DividendTaxProfile};
pub mod cash_dividend;
mod dividend;
pub mod ex_reference_price;
pub use dividend::{
    DistributableProfit, DividendDeclaration, DividendLegalFacts, DividendPaymentFact,
    DividendPaymentReceipt, DividendPlanFact, DividendPlanReceipt,
};
pub use income_tax::{IncomeTaxOutcome, IncomeTaxOwnerError};
pub use report_correction::CompanyCorrectionError;

#[cfg(test)]
#[path = "disclosure_correction_test_fixture.rs"]
pub(crate) mod disclosure_correction_test_fixture;

#[cfg(test)]
mod capabilities_tests;
#[cfg(test)]
mod dividend_contract_tests;
#[cfg(test)]
mod error_classification_tests;

pub use contracts::{
    ContractBook, ContractId, ContractRole, CreditLine, DayCountBasis, OperatingBudget,
    OperatingContract,
};
pub use counterparty::{
    CounterpartyFlow, CounterpartyId, CounterpartyKind, CounterpartyLedger, ExternalCounterparty,
    FlowDirection,
};
pub use customer_finance::{
    CashEndpoint, CompanyClaimIdentity, CompanyClaimSource, CustomerCashFlow, CustomerDebt,
    CustomerFinanceBook, CustomerFinanceError, CustomerFinanceEventId, CustomerFinanceState,
    DebtCreditor, DebtId, DebtPayment, DebtWriteOff, WriteOffEvidence,
};
pub use defaults::default_companies;
pub use error::CompanyError;
pub use error::CompanyErrorClass;
pub use events::{ActiveShock, ShockKind, ShockParams};
pub use industrial::{
    IndustrialBooks, IndustrialConfig, OpeningAssetItem, OpeningDebtTerms, OpeningInventoryItem,
};
pub use insurance::{
    insurance_account_chart, ClaimId, ClaimState, ContractGroupState, DiscountAssumption,
    InsuranceBooks, InsuranceConfig, InsuranceError, InsuranceProductKind,
};
pub use opening::{
    opening_event_id, AssetSubLedger, CompanyOpening, ContractSubLedger, InventorySubLedger,
    OpeningLine, SubsidiaryLedgers,
};
pub use operations::{
    generate_history, CompanyDayReport, CompanyOperations, CompanyOperationsConfig, HistoryMeta,
    OperatingCompanyConfig, OperationsError, PaymentFailureRecord,
};
pub use query::{
    PublicComparativeAmount, PublicReportAccountingSummary, PublicReportAvailability,
    PublicReportAvailabilityQuery, PublicReportBalanceComparison, PublicReportBalanceSheet,
    PublicReportCashFlow, PublicReportComparative, PublicReportEquity, PublicReportFinancials,
    PublicReportIncome, PublicReportIncomeColumns, PublicReportKind, PublicReportLine,
    PublicReportNoteItem, PublicReportNoteTarget, PublicReportNotes, PublicReportPage,
    PublicReportQuery, PublicReportScope, PublicReportSummary, PublicReportUnavailableReason,
    PublicReportVersionKind, PublicUnavailableReason, DEFAULT_PUBLIC_REPORT_PAGE_SIZE,
    MAX_PUBLIC_REPORT_PAGE_SIZE,
};
pub use real_estate::{
    real_estate_account_chart, CapitalizationPolicy, DeliveryOutcome, InterestSplitItem,
    Interruption, PresaleContract, ProjectId, ProjectLoanState, ProjectState, RealEstateBooks,
    RealEstateConfig, RealEstateError,
};
pub use rng::{OperatingRng, RngStream};
pub use scheduler::{
    OperatingScheduler, ScheduledAction, ScheduledDue, ScheduledDueId, SchedulerError,
    SchedulerRequest,
};
pub use spec::{CompanyCatalog, CompanyId, CompanyKind, CompanyMeta, CompanySpec, IndustryId};

use std::collections::BTreeMap;

use crate::account::StockCode;
use crate::accounting::Books;

/// 公司装配输入：规格 + 开局账套 + 外部对手方 + 经营预算（含授信）。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct CompanyConfig {
    pub spec: CompanySpec,
    pub opening: CompanyOpening,
    pub counterparties: Vec<ExternalCounterparty>,
    pub budget: OperatingBudget,
}

/// 公司实体：规格 + 权威账套 + 对手方/合同/预算 + 子账占位。
///
/// 现金在账套（accounting 域）而非交易账户；具体行业子账由各行业账套持有。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Company {
    id: CompanyId,
    spec: CompanySpec,
    books: Books,
    counterparties: CounterpartyLedger,
    contracts: ContractBook,
    budget: OperatingBudget,
    sub_ledgers: SubsidiaryLedgers,
}

impl Company {
    /// 由配置构造：过账开局凭证（经 [`Books::post_batch`] 验证路径——不平衡/
    /// 未知科目/负现金 ⇒ `CompanyError::OpeningPost`，无半构造公司）并登记
    /// 外部对手方。
    pub fn new(id: CompanyId, config: CompanyConfig) -> Result<Self, CompanyError> {
        let CompanyConfig {
            spec,
            opening,
            counterparties,
            budget,
        } = config;
        spec.validate()?;
        let voucher = opening.to_voucher();
        let mut books = Books::new(opening.chart);
        books
            .post_batch(vec![voucher])
            .map_err(|source| CompanyError::OpeningPost {
                company: id,
                source,
            })?;
        let mut ledger = CounterpartyLedger::new();
        for counterparty in counterparties {
            ledger.register(counterparty)?;
        }
        Ok(Self {
            id,
            spec,
            books,
            counterparties: ledger,
            contracts: ContractBook::new(),
            budget,
            sub_ledgers: SubsidiaryLedgers::default(),
        })
    }

    pub(crate) fn reassign_id(&mut self, id: CompanyId) {
        self.id = id;
    }

    /// 登记经营合同：数据验证 + 对手方已登记 + 借款授信占用检查
    /// （无授信/超授信 ⇒ 类型化拒绝；恰好用满授信合法）。
    pub fn register_contract(&mut self, contract: OperatingContract) -> Result<(), CompanyError> {
        contract.validate()?;
        if self.counterparties.get(&contract.counterparty).is_none() {
            return Err(CompanyError::UnknownCounterparty {
                counterparty: contract.counterparty,
            });
        }
        if contract.role == ContractRole::Borrowing {
            let requested = contract.principal;
            let outstanding = self
                .contracts
                .outstanding_borrowings(&contract.counterparty)?;
            let Some(credit_limit) = self.budget.credit_line(&contract.counterparty) else {
                return Err(CompanyError::NoCreditLine {
                    company: self.id,
                    lender: contract.counterparty,
                    requested,
                });
            };
            let projected = outstanding.add(requested)?;
            if projected > credit_limit {
                return Err(CompanyError::DebtBeyondCreditLine {
                    company: self.id,
                    lender: contract.counterparty,
                    credit_limit,
                    outstanding,
                    requested,
                });
            }
        }
        self.contracts.register(contract)
    }

    /// 公司数值 id（核心标识；字符串代码见 `spec().code` 与注册表目录）。
    pub fn id(&self) -> CompanyId {
        self.id
    }

    pub fn spec(&self) -> &CompanySpec {
        &self.spec
    }

    /// 公司权威账套（开局凭证已入账；经营过账由行业处理器提供）。
    pub fn books(&self) -> &Books {
        &self.books
    }

    pub fn counterparties(&self) -> &CounterpartyLedger {
        &self.counterparties
    }

    pub fn contracts(&self) -> &ContractBook {
        &self.contracts
    }

    pub fn budget(&self) -> &OperatingBudget {
        &self.budget
    }

    pub fn sub_ledgers(&self) -> &SubsidiaryLedgers {
        &self.sub_ledgers
    }
}

/// 公司注册表：规格集合校验 + 逐公司装配。任一失败 ⇒ 整体不产生（无部分状态）。
#[derive(Clone, Eq, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct CompanyRegistry {
    catalog: CompanyCatalog,
    companies: BTreeMap<CompanyId, Company>,
}

impl CompanyRegistry {
    /// 由配置装配注册表：先按规格代码升序构造目录（分配数值 id），再逐公司
    /// 装配。任一失败 ⇒ 整体不产生（无部分状态）。id 分配序 = 代码字典序，
    /// BTreeMap 迭代序与展示序保持一致。
    pub fn new(configs: Vec<CompanyConfig>) -> Result<Self, CompanyError> {
        let specs: Vec<CompanySpec> = configs.iter().map(|config| config.spec.clone()).collect();
        CompanySpec::validate_set(&specs)?;
        let metas = specs
            .iter()
            .map(|spec| CompanyMeta {
                code: spec.code.clone(),
                name: spec.name.clone(),
            })
            .collect();
        let catalog =
            CompanyCatalog::from_metas(metas).map_err(|err| CompanyError::SpecInvalid {
                detail: err.to_string(),
            })?;
        let mut companies = BTreeMap::new();
        for config in configs {
            let id = catalog
                .id(&config.spec.code)
                .ok_or_else(|| CompanyError::SpecInvalid {
                    detail: format!("company code missing from catalog: {}", config.spec.code),
                })?;
            let company = Company::new(id, config)?;
            companies.insert(id, company);
        }
        Ok(Self { catalog, companies })
    }

    /// 追加一家代码严格大于既有全部公司的新上市发行人（保持既有 `CompanyId` 不漂移）。
    pub(crate) fn append_company(
        &self,
        mut company: Company,
    ) -> Result<(CompanyId, Self), CompanyError> {
        if self
            .catalog
            .iter()
            .any(|(_, meta)| company.spec.code <= meta.code)
        {
            return Err(CompanyError::SpecInvalid {
                detail: format!(
                    "appended company code {} must be greater than all existing company codes",
                    company.spec.code
                ),
            });
        }
        let mut metas: Vec<crate::company::spec::CompanyMeta> = self
            .catalog
            .iter()
            .map(|(_, meta)| meta.clone())
            .collect();
        metas.push(crate::company::spec::CompanyMeta {
            code: company.spec.code.clone(),
            name: company.spec.name.clone(),
        });
        let catalog =
            CompanyCatalog::from_metas(metas).map_err(|err| CompanyError::SpecInvalid {
                detail: err.to_string(),
            })?;
        let new_id = catalog
            .id(&company.spec.code)
            .ok_or_else(|| CompanyError::SpecInvalid {
                detail: format!("appended company missing from catalog: {}", company.spec.code),
            })?;
        company.reassign_id(new_id);
        let mut companies = self.companies.clone();
        companies.insert(new_id, company);
        Ok((new_id, Self { catalog, companies }))
    }

    /// 公司目录（数值 id ↔ 字符串代码/公司名 翻译层）。
    pub fn catalog(&self) -> &CompanyCatalog {
        &self.catalog
    }

    /// 发行人映射精确校验：上市公司映射的股票必须在清单内且股本精确相等；
    /// 清单内每只股票必须有唯一发行人（唯一性由规格集合校验保证）。
    /// 输入是 `(股票代码, total_shares)` 对——公司域不依赖 session 类型。
    pub fn validate_issuer_mapping(&self, stocks: &[(StockCode, u64)]) -> Result<(), CompanyError> {
        for (id, company) in &self.companies {
            if let Some(stock) = &company.spec.listed_stock {
                let Some(total_shares) = stocks
                    .iter()
                    .find(|(code, _)| code == stock)
                    .map(|(_, total)| *total)
                else {
                    return Err(CompanyError::UnknownIssuerStock {
                        company: *id,
                        stock: stock.clone(),
                    });
                };
                if company.spec.issued_shares != total_shares {
                    return Err(CompanyError::IssuedSharesMismatch {
                        company: *id,
                        stock: stock.clone(),
                        issued_shares: company.spec.issued_shares,
                        total_shares,
                    });
                }
            }
        }
        for (code, _) in stocks {
            if self.issuer_of(code).is_none() {
                return Err(CompanyError::UnmappedStock {
                    stock: code.clone(),
                });
            }
        }
        Ok(())
    }

    /// 股票的发行人公司 id（未映射 = None）。
    pub fn issuer_of(&self, stock: &StockCode) -> Option<CompanyId> {
        self.companies
            .values()
            .find(|company| company.spec.listed_stock.as_ref() == Some(stock))
            .map(|company| company.id)
    }

    pub fn get(&self, id: &CompanyId) -> Option<&Company> {
        self.companies.get(id)
    }

    pub fn get_mut(&mut self, id: &CompanyId) -> Option<&mut Company> {
        self.companies.get_mut(id)
    }

    pub fn len(&self) -> usize {
        self.companies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.companies.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&CompanyId, &Company)> {
        self.companies.iter()
    }
}

#[cfg(test)]
pub(crate) mod source_probe;
