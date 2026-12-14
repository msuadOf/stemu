import type { CompanySystemConfig } from "../types/generated/CompanySystemConfig.ts";
import type { CashDividendTaxMode } from "../types/generated/CashDividendTaxMode.ts";
import type { PeriodNoiseConfig } from "../types/generated/PeriodNoiseConfig.ts";
import type { AnnualTrendConfig } from "../types/generated/AnnualTrendConfig.ts";
import type { SessionSetup, StockSpec } from "../types/engine.ts";
import { unsupportedReason, type NewGameFeatureKey, type NewGameFeatureSupport } from "../host/new-game-features.ts";

/**
 * Web 本地新局的公司系统默认预设（2026-12-15，用户批准方向：“A 股常见口径的默认配置，折叠菜单可展开”）。
 *
 * 全部为**虚拟游戏参数**，不对应任何真实公司，也不由股价倒推（ADR-0035）：
 * - 会计口径：增值税一般纳税人 13%（销项/进项）、企业所得税 25%、亏损结转 5 年；
 * - 结算周期：自然季度；虚拟前史 8 个季度；
 * - 期初：实收资本 = 面值 × 总股本，借方记应收账款（Simple 只生成账面汇总，不建立真实公司资金）；
 * - 期间金额为固定期间基准（不按 seed 抽样），期间波动由引擎按本局 seed 的有界扰动产生；
 * - 不配置现金分红 / 送转偏好（自动提案执行链尚未接通，见 docs/trading-rules.md），不承诺分红。
 */
export const DEFAULT_COMPANY_PRESET_ID = "web-default-2026-12-15";

const noise = (monthly: number, quarterly: number, halfYear: number, annual: number): PeriodNoiseConfig => ({ monthly_bp: monthly, quarterly_bp: quarterly, half_year_bp: halfYear, annual_bp: annual });
const fixed = (annualGrowthBp: number): AnnualTrendConfig => ({ kind: "Fixed", annual_growth_bp: annualGrowthBp });
const persistent = (min: number, max: number, durationMin: number, durationMax: number): AnnualTrendConfig => ({ kind: "Persistent", annual_growth_min_bp: min, annual_growth_max_bp: max, duration_min_months: durationMin, duration_max_months: durationMax });

interface CompanyProfile {
  /** 每季度营收基准（元，两位小数）。 */
  readonly revenue: string;
  /** 每季度固定开支基准（元，两位小数）。 */
  readonly fixedExpense: string;
  /** 变动开支占营收比例（bp）。 */
  readonly variableRatioBp: number;
  readonly revenueTrend: AnnualTrendConfig;
  readonly revenueNoise: PeriodNoiseConfig;
  readonly demandSensitivityBp: number;
}

/** 按默认五只股票的游戏人设给出的期间基准；未列出的证券显式拒绝，不套用别家参数。 */
export const DEFAULT_COMPANY_PROFILES: Readonly<Record<string, CompanyProfile>> = {
  // 稳健实业：营收大、增速低、波动小。
  "600101": { revenue: "6000000000.00", fixedExpense: "1500000000.00", variableRatioBp: 6500, revenueTrend: fixed(500), revenueNoise: noise(200, 300, 400, 500), demandSensitivityBp: 3000 },
  // 芯片科技：中等规模、景气周期明显。
  "002156": { revenue: "3000000000.00", fixedExpense: "900000000.00", variableRatioBp: 5500, revenueTrend: persistent(800, 2500, 6, 18), revenueNoise: noise(600, 800, 1000, 1200), demandSensitivityBp: 8000 },
  // 创业板成长股：规模小、增速高、波动大。
  "300260": { revenue: "800000000.00", fixedExpense: "250000000.00", variableRatioBp: 5000, revenueTrend: persistent(1000, 3000, 6, 18), revenueNoise: noise(800, 1000, 1200, 1500), demandSensitivityBp: 6000 },
  // 人气妖股：基本面薄、增速忽正忽负。
  "600610": { revenue: "500000000.00", fixedExpense: "180000000.00", variableRatioBp: 6000, revenueTrend: persistent(-1000, 2000, 3, 12), revenueNoise: noise(1200, 1500, 1800, 2000), demandSensitivityBp: 7000 },
  // ST 低价股：营收萎缩、固定开支偏高，期间基准为亏损。
  "000812": { revenue: "300000000.00", fixedExpense: "160000000.00", variableRatioBp: 5500, revenueTrend: fixed(-300), revenueNoise: noise(800, 1000, 1200, 1500), demandSensitivityBp: 5000 },
};

function yuanFromCents(cents: bigint): string {
  if (cents < 0n) throw new Error("期初金额不得为负");
  return `${cents / 100n}.${(cents % 100n).toString().padStart(2, "0")}`;
}

/** 生成默认 Simple 公司系统配置；CompanyId 按股票代码升序分配（与引擎 IssuerRegistry 约定一致）。 */
export function defaultCompanySystemConfig(stocks: readonly StockSpec[], parValueCents: string): Extract<CompanySystemConfig, { mode: "Simple" }> {
  if (!/^[1-9]\d*$/.test(parValueCents)) throw new Error(`每股面值必须为正整数分，收到 ${parValueCents}`);
  const sorted = [...stocks].sort((left, right) => left.code < right.code ? -1 : left.code > right.code ? 1 : 0);
  return {
    mode: "Simple",
    config: {
      environment: { initial_change_bp: 200, persistence_bp: 8000, noise: noise(100, 150, 200, 300) },
      prehistory_periods: 8,
      settlement_cycle: "Quarterly",
      companies: sorted.map((stock, company) => {
        const profile = DEFAULT_COMPANY_PROFILES[stock.code];
        if (profile === undefined) throw new Error(`默认公司预设没有 ${stock.code} 的参数；请为该证券显式配置公司系统`);
        const capital = yuanFromCents(BigInt(parValueCents) * BigInt(stock.total_shares));
        return {
          company,
          kind: "Industrial" as const,
          generation: {
            initial_revenue: profile.revenue,
            initial_fixed_expense: profile.fixedExpense,
            revenue_trend: profile.revenueTrend,
            fixed_expense_trend: fixed(300),
            revenue_noise: profile.revenueNoise,
            fixed_expense_noise: noise(100, 150, 200, 300),
            demand_sensitivity_bp: profile.demandSensitivityBp,
            variable_expense: { rule: "RevenueRatio" as const, ratio_bp: profile.variableRatioBp, noise: noise(100, 150, 200, 300) },
          },
          finance: {
            opening_lines: [
              { account: "1122", side: "Debit" as const, amount: capital },
              { account: "4001", side: "Credit" as const, amount: capital },
            ],
            tax_policy: { version: 1, vat: { output_rate_bp: 1300, input_rate_bp: 1300, deductible_share_bp: 10000 }, income_tax: { rate_bp: 2500, loss_carryforward_years: 5 } },
            summary_rule: "ReceivableRevenuePayableExpenses" as const,
            book_display: { investment_of_revenue_bp: 3000 },
          },
          preferences: { cash_dividend: null, stock_distribution: null },
        };
      }),
    },
  };
}

/**
 * 新局公司系统草稿：默认关闭；开启后各项取 ADR-0038/0039/0040 与 N2a 的默认值。
 * 各选项是否可用由宿主的新局功能声明决定（`NewGameFeatureSupport`），不在前端写死。
 */
export interface CompanyNewGameDraft {
  readonly enabled: boolean;
  readonly taxMode: CashDividendTaxMode;
  /** 简税比例（bp），仅简税模式写入。 */
  readonly flatWithholdingBp: number;
  readonly rightsOfferingEnabled: boolean;
  readonly issuerRepurchaseEnabled: boolean;
  /** 每股面值（Money 分）。 */
  readonly parValueCents: string;
}

export const DEFAULT_COMPANY_DRAFT: CompanyNewGameDraft = {
  enabled: false,
  taxMode: "FlatWithholding",
  flatWithholdingBp: 1000,
  rightsOfferingEnabled: false,
  issuerRepurchaseEnabled: false,
  parValueCents: "100",
};

/** 现行 A 股卖出印花税率（ADR-0040 门禁：简税 / 大 A 方式必须为该值，不扣税模式必须为 0）。 */
export const ASHARE_STAMP_TAX_RATE = 0.0005;

const COMPANY_FIELDS = ["company_system", "dividend_tax_mode", "flat_withholding_bp", "rights_offering_enabled", "issuer_repurchase_enabled", "par_value_per_share", "auto_corporate_foundation"] as const;

/**
 * 把公司草稿写入新局 SessionSetup。关闭时移除全部公司字段（财报频率独立保留）并恢复现行印花税率，
 * 避免上一局“不扣税”的 0 印花税带入非公司局；
 * 开启时写入默认预设、税务模式与印花税门禁值，并移除与 Simple 冲突的旧经营字段。
 */
export function applyCompanyDraft(setup: SessionSetup, draft: CompanyNewGameDraft, features: NewGameFeatureSupport): SessionSetup {
  const stripped: SessionSetup = { ...setup };
  for (const field of COMPANY_FIELDS) delete (stripped as Record<string, unknown>)[field];
  if (!draft.enabled) return { ...stripped, config: { ...stripped.config, stamp_tax_rate: ASHARE_STAMP_TAX_RATE } };
  if (draft.taxMode === "FlatWithholding" && (!Number.isInteger(draft.flatWithholdingBp) || draft.flatWithholdingBp < 0 || draft.flatWithholdingBp > 10000)) {
    throw new Error(`简税比例必须为 0–10000bp 的整数，收到 ${draft.flatWithholdingBp}`);
  }
  const reject = (key: NewGameFeatureKey, label: string) => {
    const reason = unsupportedReason(features, key);
    if (reason !== null) throw new Error(`当前宿主不支持${label}：${reason}`);
  };
  reject("company_system_simple", "公司系统");
  reject(TAX_MODE_FEATURES[draft.taxMode], `分红税务模式 ${draft.taxMode}`);
  if (draft.rightsOfferingEnabled) reject("rights_offering", "配股／增发");
  if (draft.issuerRepurchaseEnabled) reject("issuer_repurchase", "发行人回购");
  delete (stripped as Record<string, unknown>).company_operations;
  delete (stripped as Record<string, unknown>).groups;
  return {
    ...stripped,
    config: { ...stripped.config, stamp_tax_rate: draft.taxMode === "Exempt" ? 0 : ASHARE_STAMP_TAX_RATE },
    company_system: defaultCompanySystemConfig(stripped.stocks, draft.parValueCents),
    dividend_tax_mode: draft.taxMode,
    ...(draft.taxMode === "FlatWithholding" ? { flat_withholding_bp: draft.flatWithholdingBp } : {}),
    rights_offering_enabled: draft.rightsOfferingEnabled,
    issuer_repurchase_enabled: draft.issuerRepurchaseEnabled,
    par_value_per_share: draft.parValueCents,
    auto_corporate_foundation: true,
  };
}

/** 从现有局读出公司草稿：无公司系统即默认草稿（关闭）。 */
export function companyDraftOf(setup: SessionSetup): CompanyNewGameDraft {
  if (setup.company_system === undefined) return DEFAULT_COMPANY_DRAFT;
  return {
    enabled: true,
    taxMode: setup.dividend_tax_mode ?? DEFAULT_COMPANY_DRAFT.taxMode,
    flatWithholdingBp: setup.flat_withholding_bp ?? DEFAULT_COMPANY_DRAFT.flatWithholdingBp,
    rightsOfferingEnabled: setup.rights_offering_enabled === true,
    issuerRepurchaseEnabled: setup.issuer_repurchase_enabled === true,
    parValueCents: setup.par_value_per_share ?? DEFAULT_COMPANY_DRAFT.parValueCents,
  };
}

/** 分红税务模式对应的功能键。 */
export const TAX_MODE_FEATURES: Record<CashDividendTaxMode, NewGameFeatureKey> = {
  FlatWithholding: "dividend_tax_flat_withholding",
  AShareIndividual: "dividend_tax_ashare_individual",
  Exempt: "dividend_tax_exempt",
};

/**
 * 按宿主声明收敛草稿：不支持的开关置为关闭，不支持的税务模式改为第一个受支持的模式，
 * 公司系统本身不支持时整体关闭。用于读档或宿主切换后，避免界面停在不可创建的组合上。
 */
export function sanitizeCompanyDraft(draft: CompanyNewGameDraft, features: NewGameFeatureSupport): CompanyNewGameDraft {
  if (unsupportedReason(features, "company_system_simple") !== null) return { ...draft, enabled: false, rightsOfferingEnabled: false, issuerRepurchaseEnabled: false };
  const modes = Object.keys(TAX_MODE_FEATURES) as CashDividendTaxMode[];
  const taxMode = unsupportedReason(features, TAX_MODE_FEATURES[draft.taxMode]) === null ? draft.taxMode : modes.find(mode => unsupportedReason(features, TAX_MODE_FEATURES[mode]) === null);
  return {
    ...draft,
    enabled: draft.enabled && taxMode !== undefined,
    taxMode: taxMode ?? draft.taxMode,
    rightsOfferingEnabled: draft.rightsOfferingEnabled && unsupportedReason(features, "rights_offering") === null,
    issuerRepurchaseEnabled: draft.issuerRepurchaseEnabled && unsupportedReason(features, "issuer_repurchase") === null,
  };
}
