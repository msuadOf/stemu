//! 新游戏公司领域装配：只接收发行人边界事实和显式配置，装配公司域
//! 全套开局状态——[`CompanyRegistry`]（发行人映射校验）+ 经营前史 + 公开库
//! （通过 [`assemble_seeded_prehistory`] 构建）。
//!
//! 装配策略（文档化游戏假设，见 issues 登记）：
//! - 默认 5 股票（600101/002156/300260/600610/000812）复用
//!   [`crate::company::default_companies`] 数据表的开局数字；
//! - 其余股票按「实收资本 = 面值 1 元 × 总股本」推导通用工商公司
//!   （现金约 30%、短期借款约 10%，实际融资扣除现金后投入固定资产，
//!   整数取整仍严格平账，确定性无随机）；
//! - 经营流参数按实收资本等比缩放（年化收入目标 ≈ 4 × 资本、税前利润率
//!   ≈ 12.5% 的**高周转简化**——使 PE 档位估值与常见股价同一量级；真实
//!   行业参数校准属后续任务，不声称现实口径）；
//! - 税务政策为显式版本化游戏假设（13%/13%/25%/5 年，与行业测试夹具
//!   同值；税法原文取证仍未完成，见政策来源校验记录）。
//!
//! 公司域种子与策略/会话 RNG 分流：`seed ^ COMPANY_SEED_TAG` 后经
//! `OperatingRng::derive` 二次派生，绝不与会话 RNG 消费序列重叠。

use crate::account::StockCode;
use crate::company::groups::GroupStructure;

use crate::accounting::{
    AccountingAmount, FixedAssetCode, InventoryItemCode, JournalLine, LedgerAccountId, PostingSide,
    TaxPolicy,
};
use crate::calendar::CivilDate;
use crate::company::events::ShockParams;
use crate::company::industrial::{
    industrial_account_chart, IndustrialBooks, IndustrialConfig, OpeningAssetItem, OpeningDebtTerms,
};
use crate::company::operations::{
    CompanyOperations, CompanyOperationsConfig, FlowParams, IndustrialFlowParams,
    OperatingCompanyConfig,
};
use crate::company::{
    default_companies, CompanyConfig, CompanyKind, CompanyRegistry, CompanySpec, CounterpartyId,
    CounterpartyKind, CreditLine, ExternalCounterparty, IndustryId, OpeningLine, OperatingBudget,
};
use crate::error::ValidationFault;
use crate::information::{assemble_seeded_prehistory, SeededPrehistory};

/// 公司域种子标签（FNV-1a("company-operations")）：与策略/注意力/决策种子的
/// 派生模式互不相同，保证公司流与 NPC 流独立。
const COMPANY_SEED_TAG: u64 = 0x1a4d_706e_79f1_57c5;

/// 发行人装配所需的边界事实；借用现有代码元数据，不新增运行时 String。
#[derive(Clone, Copy)]
pub struct IssuerFacts<'a> {
    pub code: &'a StockCode,
    pub total_shares: u64,
}

/// 装配上下文不含 SessionSetup/GameSession 或投资者交易账户。
pub struct CompanyAssemblyContext<'a> {
    pub issuers: &'a [IssuerFacts<'a>],
    pub custom: Option<&'a CompanyOperationsConfig>,
    pub groups: &'a [GroupStructure],
    pub start_date: CivilDate,
    /// 报告频率（B4b 接线：前史公开库的排期频率；session 侧由
    /// `SessionSetup.report_frequency` 解析——缺席 = Quarterly 既有行为）。
    pub report_frequency: crate::information::ReportFrequency,
    pub seed: u64,
    pub event_multiplier_bp: u16,
}

/// 原装配站点的数值错误契约保持不变；领域入口不依赖会话错误类型。
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CompanyAssemblyError(pub ValidationFault);

impl CompanyOperations {
    pub(crate) fn assemble_new_game(
        ctx: CompanyAssemblyContext<'_>,
    ) -> Result<CompanyAssembly, CompanyAssemblyError> {
        #[cfg(test)]
        crate::company::source_probe::record(crate::company::source_probe::Call::LegacyAssembly);
        assemble_companies(&ctx)
    }

    /// 仅装配一只动态 IPO 新上市发行人并追加至现有公司注册表、经营账套、结账簿与公开前史库
    /// （不改动任何既有公司），确保后续半年报/季报重估具备本公司的历史年报锚点。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_dynamic_listed_company(
        registry: &CompanyRegistry,
        operations: &CompanyOperations,
        closing: &crate::accounting::closing::ClosingEngine,
        library: &crate::information::PublicLibrary,
        stock: IssuerFacts<'_>,
        start_date: CivilDate,
        report_frequency: crate::information::ReportFrequency,
        seed: u64,
        event_multiplier_bp: u16,
    ) -> Result<
        (
            CompanyRegistry,
            CompanyOperations,
            crate::accounting::closing::ClosingEngine,
            crate::information::PublicLibrary,
        ),
        CompanyAssemblyError,
    > {
        let single = [stock];
        let assembled = assemble_companies(&CompanyAssemblyContext {
            issuers: &single,
            custom: None,
            groups: &[],
            start_date,
            report_frequency,
            seed,
            event_multiplier_bp,
        })?;
        let company = assembled
            .registry
            .get(&crate::company::CompanyId(0))
            .cloned()
            .ok_or_else(|| CompanyAssemblyError(ValidationFault::new(1151, vec![0])))?;
        let op_company = assembled
            .prehistory
            .ops
            .companies
            .get(&crate::company::CompanyId(0))
            .cloned()
            .ok_or_else(|| CompanyAssemblyError(ValidationFault::new(1152, vec![0])))?;
        let (new_id, next_registry) = registry
            .append_company(company)
            .map_err(company_error("append registry"))?;

        let mut metas: Vec<crate::company::spec::CompanyMeta> = operations
            .catalog
            .iter()
            .map(|(_, meta)| meta.clone())
            .collect();
        metas.push(crate::company::spec::CompanyMeta {
            code: op_company.spec.code.clone(),
            name: op_company.spec.name.clone(),
        });
        let next_catalog =
            crate::company::spec::CompanyCatalog::from_metas(metas).map_err(|_| {
                CompanyAssemblyError(ValidationFault::new(1151, vec![0]))
            })?;
        if next_catalog.id(&op_company.spec.code) != Some(new_id) {
            return Err(CompanyAssemblyError(ValidationFault::new(1151, vec![u64::from(new_id.0)])));
        }
        let mut next_ops = operations.clone();
        next_ops.catalog = next_catalog;
        next_ops.companies.insert(new_id, op_company);
        for (industry, rng) in assembled.prehistory.ops.industry_rngs {
            next_ops.industry_rngs.entry(industry).or_insert(rng);
        }
        next_ops.clear_hash_cache();

        let next_closing = closing.merge_rekeyed_company(
            &assembled.prehistory.closing,
            crate::accounting::consolidation::MemberId(0),
            crate::accounting::consolidation::MemberId(new_id.0),
        );
        let next_library = library
            .merge_rekeyed_company(
                &assembled.prehistory.library,
                crate::company::CompanyId(0),
                new_id,
            )
            .map_err(|_| CompanyAssemblyError(ValidationFault::new(1152, vec![u64::from(new_id.0)])))?;
        Ok((next_registry, next_ops, next_closing, next_library))
    }
}

/// 单只上市公司的装配产物：CompanyConfig 注册表配置与 OperatingCompanyConfig 经营配置。
struct ListedCompanyConfigs {
    registry: CompanyConfig,
    operating: OperatingCompanyConfig,
}

/// 新游戏公司装配产物。
pub(crate) struct CompanyAssembly {
    pub registry: CompanyRegistry,
    pub prehistory: SeededPrehistory,
}

/// 装配新游戏的公司域全套开局状态。任一公司构造/映射校验失败 ⇒ 整体 Err
/// （无部分状态），由 [`CompanyAssemblyError`] 携带上下文显式上抛。
fn assemble_companies(
    ctx: &CompanyAssemblyContext<'_>,
) -> Result<CompanyAssembly, CompanyAssemblyError> {
    if let Some(config) = ctx.custom {
        return assemble_custom_companies(ctx, config.clone(), ctx.event_multiplier_bp);
    }
    // 前史首日 = 开局年 − 2 的 1 月 1 日；账套 as_of = 前史首日前一天
    // （generate_history 的调用方契约）。
    let as_of = CivilDate::from_ymd(ctx.start_date.year() - 3, 12, 31).map_err(|_error| {
        // fault1150: 前史账套 as_of 日期非法。槽0 待 C 批数值化（原文本为内层 CivilDateError 文本）。
        CompanyAssemblyError(ValidationFault::new(1150, vec![0]))
    })?;
    let mut registry_configs = Vec::with_capacity(ctx.issuers.len());
    let mut operating_configs = Vec::with_capacity(ctx.issuers.len());
    let defaults = default_companies(as_of).map_err(company_error("default companies"))?;
    for stock in ctx.issuers {
        // 默认表命中条件 = 精确发行人匹配（代码 + 股本逐字相等）：股本不同的
        // setup 用表内开局数字会造成量纲错配（每股账面值失真数百倍），必须
        // 走通用推导。未命中 ⇒ 按总股本推导通用工商公司。
        let figures = OpeningFigures::for_stock(stock, &defaults);
        let listed = assemble_listed_company(stock, figures, as_of)?;
        registry_configs.push(listed.registry);
        operating_configs.push(listed.operating);
    }
    let registry = CompanyRegistry::new(registry_configs).map_err(company_error("registry"))?;
    let issuer_pairs: Vec<(StockCode, u64)> = ctx
        .issuers
        .iter()
        .map(|stock| ((*stock.code).clone(), stock.total_shares))
        .collect();
    registry
        .validate_issuer_mapping(&issuer_pairs)
        .map_err(|_error| {
            // fault1151: 发行人映射校验失败。槽0 待 C 批数值化（原文本为内层校验错误文本）。
            CompanyAssemblyError(ValidationFault::new(1151, vec![0]))
        })?;
    let mut shock_params = ShockParams::current_default_parameters();
    scale_shock_params(&mut shock_params, ctx.event_multiplier_bp)?;
    let operations_config = CompanyOperationsConfig {
        seed: ctx.seed ^ COMPANY_SEED_TAG,
        shock_params,
        catalog: registry.catalog().clone(),
        companies: operating_configs,
    };
    // 报告频率 B4b 起=配置真值（SessionSetup.report_frequency 解析后传入；
    // 缺席回落 Quarterly=既有披露行为）。
    let prehistory =
        assemble_seeded_prehistory(operations_config, ctx.start_date, ctx.report_frequency)
            .map_err(|_error| {
                // fault1152: 经营前史装配失败。槽0 待 C 批数值化（原文本为内层装配错误文本）。
                CompanyAssemblyError(ValidationFault::new(1152, vec![0]))
            })?;
    Ok(CompanyAssembly {
        registry,
        prehistory,
    })
}

fn assemble_custom_companies(
    ctx: &CompanyAssemblyContext<'_>,
    mut config: CompanyOperationsConfig,
    event_multiplier_bp: u16,
) -> Result<CompanyAssembly, CompanyAssemblyError> {
    let as_of = CivilDate::from_ymd(ctx.start_date.year() - 3, 12, 31).map_err(|_error| {
        // fault1153: 自定义公司前史账套 as_of 日期非法。槽0 待 C 批数值化（原文本为内层 CivilDateError 文本）。
        CompanyAssemblyError(ValidationFault::new(1153, vec![0]))
    })?;
    let mut registry_configs = Vec::new();
    for company in &config.companies {
        let books = company.books.books();
        let entries = books.journal().entries().collect::<Vec<_>>();
        if entries.len() != 1
            || entries[0].date != as_of
            || entries[0].kind != crate::accounting::BusinessKind::OpeningBalance
        {
            // fault1154: 自定义公司开局分录必须恰为一条 OpeningBalance 且日期为 as_of。
            // 槽0 待 C 批数值化（原文本为公司 id "{}"，company.spec.id.0——公司域字符串身份）；
            // 槽1 = as_of 日期 ymd_context。
            return Err(CompanyAssemblyError(ValidationFault::new(
                1154,
                vec![0, {
                    let (y, m, d) = as_of.ymd();
                    crate::error::ymd_context(y, m, d)
                }],
            )));
        }
        registry_configs.push(CompanyConfig {
            spec: company.spec.clone(),
            opening: crate::company::CompanyOpening {
                chart: books.ledger().chart().clone(),
                as_of,
                lines: entries[0]
                    .lines
                    .iter()
                    .map(|line| OpeningLine {
                        account: line.account.clone(),
                        side: line.side,
                        amount: line.amount,
                    })
                    .collect(),
            },
            counterparties: Vec::new(),
            budget: OperatingBudget::new(AccountingAmount::ZERO, Vec::new())
                .map_err(company_error("custom operating budget"))?,
        });
    }
    let registry =
        CompanyRegistry::new(registry_configs).map_err(company_error("custom registry"))?;
    registry
        .validate_issuer_mapping(
            &ctx.issuers
                .iter()
                .map(|stock| ((*stock.code).clone(), stock.total_shares))
                .collect::<Vec<_>>(),
        )
        .map_err(company_error("custom issuer mapping"))?;
    scale_shock_params(&mut config.shock_params, event_multiplier_bp)?;
    let mut prehistory = assemble_seeded_prehistory(config, ctx.start_date, ctx.report_frequency)
        .map_err(|_error| {
        // fault1155: 自定义公司经营前史装配失败。槽0 待 C 批数值化（原文本为内层装配错误文本）。
        CompanyAssemblyError(ValidationFault::new(1155, vec![0]))
    })?;
    crate::company::groups::seed_groups(ctx.groups, &mut prehistory, ctx.start_date).map_err(
        |_error| {
            // fault1156: 自定义公司分组前史播种失败。槽0 待 C 批数值化（原文本为内层播种错误文本）。
            CompanyAssemblyError(ValidationFault::new(1156, vec![0]))
        },
    )?;
    Ok(CompanyAssembly {
        registry,
        prehistory,
    })
}

fn scale_shock_params(
    params: &mut ShockParams,
    multiplier_bp: u16,
) -> Result<(), CompanyAssemblyError> {
    let scale = |_name: &str, value: i32| -> Result<i32, CompanyAssemblyError> {
        let scaled = i64::from(value) * i64::from(multiplier_bp) / 10_000;
        i32::try_from(scaled).map_err(|_| {
            // fault1157: 冲击参数乘 bp 倍率溢出 i32。槽0 待 C 批数值化
            // （原文本为参数名 "{_name}"，取值 market/industry/company_candidate_bp、
            // market_demand/industry_cost/company_demand_band_bp、credit_deterioration_add_bp）。
            CompanyAssemblyError(ValidationFault::new(1157, vec![0]))
        })
    };
    params.market_candidate_bp = scale("market_candidate_bp", params.market_candidate_bp)?;
    params.industry_candidate_bp = scale("industry_candidate_bp", params.industry_candidate_bp)?;
    params.company_candidate_bp = scale("company_candidate_bp", params.company_candidate_bp)?;
    params.market_demand_band_bp = scale("market_demand_band_bp", params.market_demand_band_bp)?;
    params.industry_cost_band_bp = scale("industry_cost_band_bp", params.industry_cost_band_bp)?;
    params.company_demand_band_bp = scale("company_demand_band_bp", params.company_demand_band_bp)?;
    params.credit_deterioration_add_bp = scale(
        "credit_deterioration_add_bp",
        params.credit_deterioration_add_bp,
    )?;
    params.validate().map_err(|_error| {
        // fault1158: 缩放后的冲击参数未通过自身校验。槽0 待 C 批数值化（原文本为内层校验错误文本）。
        CompanyAssemblyError(ValidationFault::new(1158, vec![0]))
    })
}

fn company_error(
    _stage: &'static str,
) -> impl Fn(crate::company::CompanyError) -> CompanyAssemblyError {
    move |_error| {
        // fault1159: 公司域装配某阶段失败。槽0 待 C 批数值化（原阶段名 "{_stage}"，
        // 取值 "default companies"/"registry"/"custom operating budget"/"custom registry"/
        // "custom issuer mapping"/"company spec"/"operating budget"）；
        // 槽1 待 C 批数值化（原文本为内层 CompanyError 文本）。
        CompanyAssemblyError(ValidationFault::new(1159, vec![0, 0]))
    }
}

/// 开局数字（元）：借 = 现金 + 应收 + 固定资产；贷 = 实收资本 + 短期借款。
struct OpeningFigures {
    cash: i128,
    receivables: i128,
    fixed_assets: i128,
    paid_in_capital: i128,
    short_term_debt: i128,
}

impl OpeningFigures {
    /// 精确命中默认发行人（代码 + 股本），其余开局事实由总股本推导。
    fn for_stock(stock: &IssuerFacts<'_>, defaults: &[CompanyConfig]) -> Self {
        defaults
            .iter()
            .find(|config| {
                config.spec.listed_stock.as_ref() == Some(stock.code)
                    && config.spec.issued_shares == stock.total_shares
            })
            .map(Self::from_default_row)
            .unwrap_or_else(|| Self::from_total_shares(stock.total_shares))
    }

    /// 通用推导（游戏假设）：资本 = 面值 1 元 × 总股本；现金按 30%、借款按
    /// 10% 取整且至少 1 元，资金来源扣除现金后的实际投入形成固定资产。
    /// 整百股时固定资产为资本的 80%；零碎股不独立截断资产用途而损失资金。
    fn from_total_shares(total_shares: u64) -> Self {
        let capital = i128::from(total_shares).max(1);
        let cash = (capital * 30 / 100).max(1);
        let short_term_debt = (capital * 10 / 100).max(1);
        OpeningFigures {
            cash,
            receivables: 0,
            fixed_assets: capital + short_term_debt - cash,
            paid_in_capital: capital,
            short_term_debt,
        }
    }

    /// 从默认表行读取开局数字（元）；默认行使用通用科目表（AccountChart::version()=1）。此处
    /// 只取数字，工业账套（AccountChart::version()=2）由本模块统一重建。
    fn from_default_row(config: &CompanyConfig) -> Self {
        let mut cash = 0_i128;
        let mut receivables = 0_i128;
        let mut fixed_assets = 0_i128;
        let mut paid_in_capital = 0_i128;
        let mut short_term_debt = 0_i128;
        let to_yuan = |amount: &AccountingAmount| amount.cents() / 100;
        for line in &config.opening.lines {
            let yuan = to_yuan(&line.amount);
            match (line.account.0.as_str(), line.side) {
                ("1002", PostingSide::Debit) => cash += yuan,
                ("1122", PostingSide::Debit) => receivables += yuan,
                ("1601", PostingSide::Debit) => fixed_assets += yuan,
                ("4001", PostingSide::Credit) => paid_in_capital += yuan,
                ("2001", PostingSide::Credit) => short_term_debt += yuan,
                _ => {}
            }
        }
        OpeningFigures {
            cash,
            receivables,
            fixed_assets,
            paid_in_capital,
            short_term_debt,
        }
    }

    /// 注册表域的通用科目表投影（AccountChart::version()=1）；保留条件债务行与应收插入顺序。
    fn registry_opening_lines(&self) -> Vec<OpeningLine> {
        let mut lines = vec![
            opening_line("1002", PostingSide::Debit, self.cash),
            opening_line("1601", PostingSide::Debit, self.fixed_assets),
            opening_line("4001", PostingSide::Credit, self.paid_in_capital),
        ];
        if self.receivables > 0 {
            lines.insert(
                1,
                opening_line("1122", PostingSide::Debit, self.receivables),
            );
        }
        if self.short_term_debt > 0 {
            lines.push(opening_line(
                "2001",
                PostingSide::Credit,
                self.short_term_debt,
            ));
        }
        lines
    }

    /// 经营域的工业科目表投影（AccountChart::version()=2）；债务行为无条件行，沿用开局账套守卫。
    fn industrial_opening_lines(&self) -> Vec<JournalLine> {
        let mut lines = vec![
            journal_line("1002", PostingSide::Debit, self.cash),
            journal_line("1601", PostingSide::Debit, self.fixed_assets),
            journal_line("2001", PostingSide::Credit, self.short_term_debt),
            journal_line("4001", PostingSide::Credit, self.paid_in_capital),
        ];
        if self.receivables > 0 {
            lines.insert(
                1,
                journal_line("1122", PostingSide::Debit, self.receivables),
            );
        }
        lines
    }
}

fn yuan(value: i128) -> AccountingAmount {
    AccountingAmount::from_cents(
        value
            .checked_mul(100)
            .expect("listed company fixture yuan fits i128"),
    )
}

/// 注册表域开局行（通用科目表，AccountChart::version()=1）。
fn opening_line(code: &str, side: PostingSide, value: i128) -> OpeningLine {
    OpeningLine {
        account: LedgerAccountId(code.to_string()),
        side,
        amount: yuan(value),
    }
}

/// 工业账套域开局行（AccountChart::version()=2）。
fn journal_line(code: &str, side: PostingSide, value: i128) -> JournalLine {
    JournalLine {
        account: LedgerAccountId(code.to_string()),
        side,
        amount: yuan(value),
    }
}

/// 上市工商公司的显式版本化税务政策（游戏假设；税法原文取证 blocked，
/// 数值与行业测试夹具一致——现行大陆增值税标准税率 13%、企业所得税 25%）。
fn listed_tax_policy() -> TaxPolicy {
    TaxPolicy {
        version: 1,
        vat: crate::accounting::VatPolicy {
            output_rate_bp: 1_300,
            input_rate_bp: 1_300,
            deductible_share_bp: 10_000,
        },
        income_tax: crate::accounting::IncomeTaxPolicy {
            rate_bp: 2_500,
            loss_carryforward_years: 5,
        },
    }
}

/// 经营流参数（游戏假设，按实收资本缩放的「高周转简化」+ 按股票代码的
/// 确定性个体差异）：年化收入目标 ≈ 4 × 资本 × 代码派生倍率（1..=6）、
/// 税前利润率 ≈ 12.5%（±原料成本差异），使 PE 档位（8–24×）估值与常见
/// 初始股价处于同一量级且天然多空分歧。校准属后续任务；本函数确定性无随机。
fn listed_flow_params(code: &str, capital_yuan: i128) -> IndustrialFlowParams {
    const UNIT_PRICE_EXCL_VAT_CENTS: i128 = 4_000;
    const CONVERSION_CENTS_PER_UNIT: i128 = 800;
    const ADMIN_CENTS_PER_UNIT: i128 = 100;
    const TRADING_DAYS_PER_YEAR: i128 = 250;
    const REVENUE_TARGET_MULTIPLE: i128 = 4;
    // 代码派生确定性差异（FNV-1a，无随机）：收入倍率 1..=6、原料成本
    // 2400..=2800 分/件——同资本的不同公司财务规模自然分化。
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in code.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let revenue_multiple = 1 + (hash % 6) as i128;
    let raw_unit_cost = 2_400 + ((hash >> 16) % 5) as i128 * 100;
    // demand = capital×4×倍率 / (unit_price_yuan × 250)，至少 100 件/日。
    let unit_price_yuan = UNIT_PRICE_EXCL_VAT_CENTS / 100;
    let demand = (capital_yuan * REVENUE_TARGET_MULTIPLE * revenue_multiple
        / (unit_price_yuan * TRADING_DAYS_PER_YEAR))
        .max(100);
    IndustrialFlowParams {
        customer: CounterpartyId("EXT-CUST-LISTED".to_string()),
        supplier: CounterpartyId("EXT-SUPP-LISTED".to_string()),
        raw_item: InventoryItemCode("RAW-1".to_string()),
        finished_item: InventoryItemCode("FG-1".to_string()),
        raw_account: LedgerAccountId("1403".to_string()),
        finished_account: LedgerAccountId("1405".to_string()),
        base_daily_demand_units: demand,
        unit_price_excl_vat: AccountingAmount::from_cents(UNIT_PRICE_EXCL_VAT_CENTS),
        receivable_credit_days: 5,
        raw_replenish_target_units: demand * 5,
        raw_unit_cost_excl_vat: AccountingAmount::from_cents(raw_unit_cost),
        daily_production_units: demand,
        daily_conversion_cost: AccountingAmount::from_cents(demand * CONVERSION_CENTS_PER_UNIT),
        daily_admin_expense: AccountingAmount::from_cents(demand * ADMIN_CENTS_PER_UNIT),
        bad_debt_base_bp: 500,
        asset_impairment_fraction_bp: 1_000,
    }
}

fn counterparty(id: &str, kind: CounterpartyKind) -> ExternalCounterparty {
    ExternalCounterparty {
        id: CounterpartyId(id.to_string()),
        kind,
        name: "虚构上市公司对手方".to_string(),
    }
}

fn assemble_listed_company(
    stock: &IssuerFacts<'_>,
    figures: OpeningFigures,
    as_of: CivilDate,
) -> Result<ListedCompanyConfigs, CompanyAssemblyError> {
    let company_code = format!("C-{}", stock.code.0);
    let spec = CompanySpec {
        code: company_code.clone(),
        name: format!("虚构上市公司{}", stock.code.0),
        industry: IndustryId("listed-industrial".to_string()),
        kind: CompanyKind::Industrial,
        listed_stock: Some((*stock.code).clone()),
        issued_shares: stock.total_shares,
        group_parent: None,
    };
    spec.validate().map_err(company_error("company spec"))?;
    let lender_id = CounterpartyId(format!("EXT-LDR-{}", stock.code.0));
    // 注册表配置使用通用科目表（AccountChart::version()=1）。
    let registry_lines = figures.registry_opening_lines();
    let registry_counterparties = vec![
        counterparty(
            &format!("EXT-CUST-{}", stock.code.0),
            CounterpartyKind::Customer,
        ),
        counterparty(
            &format!("EXT-SUPP-{}", stock.code.0),
            CounterpartyKind::Supplier,
        ),
        ExternalCounterparty {
            id: lender_id.clone(),
            kind: CounterpartyKind::Lender,
            name: "虚构合作银行".to_string(),
        },
    ];
    // 授信下限 1 元（极小股本公司的 20% 取整可能为 0；授信面必须为正）。
    let credit_limit = yuan((figures.paid_in_capital * 20 / 100).max(1));
    let registry = CompanyConfig {
        spec: spec.clone(),
        opening: crate::company::CompanyOpening::generic_chart(as_of, registry_lines),
        counterparties: registry_counterparties,
        budget: OperatingBudget::new(
            AccountingAmount::ZERO,
            vec![CreditLine {
                lender: lender_id.clone(),
                limit: credit_limit,
            }],
        )
        .map_err(company_error("operating budget"))?,
    };

    // 经营配置包含工业科目表（AccountChart::version()=2）、子账种子与经营流参数。
    // 开局行只包含金额为正的科目（过账守卫拒绝非正行金额；通用推导的应收为 0）。
    let debt_maturity = CivilDate::from_ymd(as_of.year() + 2, 12, 31).map_err(|_error| {
        // fault1160: 开局短期借款到期日非法。槽0 待 C 批数值化（原文本为内层 CivilDateError 文本）。
        CompanyAssemblyError(ValidationFault::new(1160, vec![0]))
    })?;
    let opening_debt = (figures.short_term_debt > 0).then(|| OpeningDebtTerms {
        lender: lender_id.clone(),
        principal: yuan(figures.short_term_debt),
        annual_rate_bp: 365,
        maturity_date: debt_maturity,
    });
    let industrial_lines = figures.industrial_opening_lines();
    let industrial = IndustrialConfig {
        chart: industrial_account_chart(),
        as_of,
        opening_lines: industrial_lines,
        opening_inventory: Vec::new(),
        opening_assets: (figures.fixed_assets > 0)
            .then(|| OpeningAssetItem {
                code: FixedAssetCode("FA-1".to_string()),
                cost: yuan(figures.fixed_assets),
                salvage_value: AccountingAmount::ZERO,
                life_months: 120,
            })
            .into_iter()
            .collect(),
        opening_debt,
        counterparties: vec![
            counterparty("EXT-CUST-LISTED", CounterpartyKind::Customer),
            counterparty("EXT-SUPP-LISTED", CounterpartyKind::Supplier),
            ExternalCounterparty {
                id: lender_id,
                kind: CounterpartyKind::Lender,
                name: "虚构合作银行".to_string(),
            },
        ],
        budget: OperatingBudget::new(
            AccountingAmount::ZERO,
            vec![CreditLine {
                lender: CounterpartyId(format!("EXT-LDR-{}", stock.code.0)),
                limit: credit_limit,
            }],
        )
        .map_err(company_error("operating budget"))?,
        tax_policy: listed_tax_policy(),
    };
    let books = IndustrialBooks::new(industrial).map_err(|_error| {
        // fault1161: 工业账套构造失败。槽0 待 C 批数值化（原文本为内层构造错误文本）。
        CompanyAssemblyError(ValidationFault::new(1161, vec![0]))
    })?;
    let operating = OperatingCompanyConfig {
        spec,
        books: crate::company::operations::IndustryBooks::Industrial(books),
        flow: FlowParams::Industrial(listed_flow_params(&stock.code.0, figures.paid_in_capital)),
    };
    Ok(ListedCompanyConfigs {
        registry,
        operating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_share_company_opening_allocates_actual_funding_without_rounding_loss() {
        let as_of = CivilDate::from_ymd(2027, 12, 31).unwrap();
        let code = StockCode("600101".to_string());
        let mut stock = IssuerFacts {
            code: &code,
            total_shares: 1,
        };
        stock.total_shares = 101;
        let listed = assemble_listed_company(
            &stock,
            OpeningFigures::from_total_shares(stock.total_shares),
            as_of,
        )
        .expect("合法小股本公司的开局资金配置必须精确平账");
        let registry = CompanyRegistry::new(vec![listed.registry]).unwrap();
        let company_id = registry
            .catalog()
            .id(&format!("C-{}", stock.code.0))
            .expect("发行人代码必须在目录内");
        let registry_books = registry.get(&company_id).unwrap().books();
        let operating_books = listed.operating.books.books();
        for books in [registry_books, operating_books] {
            let trial = books.ledger().trial_balance().unwrap();
            assert_eq!(trial.total_debits, yuan(111));
            assert_eq!(trial.total_credits, yuan(111));
            assert_eq!(books.ledger().cash_total().unwrap(), yuan(30));
            assert_eq!(books.ledger().liabilities_total().unwrap(), yuan(10));
            assert_eq!(books.ledger().equity_rolling().unwrap(), yuan(101));
            assert_eq!(books.journal().entry_count(), 1);
        }
    }

    #[test]
    fn opening_figures_preserve_both_account_orders_and_yuan_units() {
        for (receivables, debt) in [(0, 0), (7, 0), (0, 11), (7, 11)] {
            let figures = OpeningFigures {
                cash: 30,
                receivables,
                fixed_assets: 80,
                paid_in_capital: 100,
                short_term_debt: debt,
            };
            let registry = figures.registry_opening_lines();
            let industrial = figures.industrial_opening_lines();
            let mut expected_registry = vec![
                ("1002", PostingSide::Debit, 3_000),
                ("1601", PostingSide::Debit, 8_000),
                ("4001", PostingSide::Credit, 10_000),
            ];
            let mut expected_industrial = vec![
                ("1002", PostingSide::Debit, 3_000),
                ("1601", PostingSide::Debit, 8_000),
                ("2001", PostingSide::Credit, debt * 100),
                ("4001", PostingSide::Credit, 10_000),
            ];
            if receivables > 0 {
                expected_registry.insert(1, ("1122", PostingSide::Debit, receivables * 100));
                expected_industrial.insert(1, ("1122", PostingSide::Debit, receivables * 100));
            }
            if debt > 0 {
                expected_registry.push(("2001", PostingSide::Credit, debt * 100));
            }
            assert_eq!(
                registry
                    .iter()
                    .map(|line| (line.account.0.as_str(), line.side, line.amount.cents()))
                    .collect::<Vec<_>>(),
                expected_registry
            );
            assert_eq!(
                industrial
                    .iter()
                    .map(|line| (line.account.0.as_str(), line.side, line.amount.cents()))
                    .collect::<Vec<_>>(),
                expected_industrial
            );
        }
    }

    #[test]
    fn opening_figures_default_selection_requires_stock_code_and_share_count() {
        let defaults = default_companies(CivilDate::from_ymd(2023, 12, 31).unwrap()).unwrap();
        let row = defaults
            .iter()
            .find(|row| {
                row.spec
                    .listed_stock
                    .as_ref()
                    .is_some_and(|code| code.0 == "600101")
            })
            .unwrap();
        let code = StockCode("600101".to_string());
        let mut stock = IssuerFacts {
            code: &code,
            total_shares: 1,
        };
        stock.code = row.spec.listed_stock.as_ref().unwrap();
        stock.total_shares = row.spec.issued_shares;
        let exact = OpeningFigures::for_stock(&stock, &defaults);
        assert_eq!(exact.cash, 6_000_000_000);
        assert_eq!(exact.paid_in_capital, i128::from(row.spec.issued_shares));
        stock.total_shares = 10_000_000;
        let different_shares = OpeningFigures::for_stock(&stock, &defaults);
        assert_eq!(different_shares.cash, 3_000_000);
        let different = StockCode("600888".to_string());
        stock.code = &different;
        stock.total_shares = row.spec.issued_shares;
        let different_code = OpeningFigures::for_stock(&stock, &defaults);
        assert_eq!(
            different_code.cash,
            i128::from(row.spec.issued_shares) * 30 / 100
        );
    }

    #[test]
    fn opening_figures_default_rows_preserve_explicit_amounts() {
        let as_of = CivilDate::from_ymd(2023, 12, 31).unwrap();
        let defaults = default_companies(as_of).unwrap();
        for row in defaults {
            let projected = OpeningFigures::from_default_row(&row).registry_opening_lines();
            assert_eq!(
                projected
                    .iter()
                    .map(|line| (&line.account, line.side, line.amount.cents()))
                    .collect::<Vec<_>>(),
                row.opening
                    .lines
                    .iter()
                    .map(|line| (&line.account, line.side, line.amount.cents()))
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn small_and_maximum_share_company_openings_preserve_registered_funding() {
        let as_of = CivilDate::from_ymd(2027, 12, 31).unwrap();
        for total_shares in [1, 2, 9, 10, 99, 100, 109, u64::MAX] {
            let code = StockCode("600101".to_string());
            let mut stock = IssuerFacts {
                code: &code,
                total_shares: 1,
            };
            stock.total_shares = total_shares;
            let figures = OpeningFigures::from_total_shares(total_shares);
            let capital = i128::from(total_shares);
            let cash = (capital * 30 / 100).max(1);
            let debt = (capital * 10 / 100).max(1);
            assert_eq!(figures.paid_in_capital, capital);
            assert_eq!(figures.cash, cash);
            assert_eq!(figures.short_term_debt, debt);
            assert_eq!(figures.fixed_assets, capital + debt - cash);
            let listed = assemble_listed_company(&stock, figures, as_of).unwrap();
            let registry = CompanyRegistry::new(vec![listed.registry]).unwrap();
            let company_id = registry
                .catalog()
                .id(&format!("C-{}", stock.code.0))
                .expect("发行人代码必须在目录内");
            let company = registry.get(&company_id).unwrap();
            for books in [company.books(), listed.operating.books.books()] {
                let trial = books.ledger().trial_balance().unwrap();
                assert_eq!(trial.total_debits, yuan(capital + debt));
                assert_eq!(trial.total_credits, yuan(capital + debt));
                assert_eq!(books.ledger().cash_total().unwrap(), yuan(cash));
                assert_eq!(books.ledger().liabilities_total().unwrap(), yuan(debt));
                assert_eq!(books.ledger().equity_rolling().unwrap(), yuan(capital));
            }
        }
    }

    #[test]
    fn zero_share_company_still_rejects_invalid_issuer_specification() {
        let as_of = CivilDate::from_ymd(2027, 12, 31).unwrap();
        let code = StockCode("600101".to_string());
        let mut stock = IssuerFacts {
            code: &code,
            total_shares: 1,
        };
        stock.total_shares = 0;
        let result = assemble_listed_company(&stock, OpeningFigures::from_total_shares(0), as_of);
        // 数值断言替代原文本断言（"company spec failed:" 前缀 + "zero issued shares"）：
        // 两者同出 fault1159（company_error 阶段包装）；内层 CompanyError 文本待 C 批数值化。
        assert!(matches!(result, Err(CompanyAssemblyError(fault)) if fault.code == 1159));
    }
}
