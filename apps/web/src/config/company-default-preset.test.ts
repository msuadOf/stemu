import assert from "node:assert/strict";
import { test } from "vitest";
import { DEFAULT_SETUP } from "./defaults.ts";
import { ASHARE_STAMP_TAX_RATE, DEFAULT_COMPANY_DRAFT, applyCompanyDraft, companyDraftOf, defaultCompanySystemConfig, sanitizeCompanyDraft } from "./company-default-preset.ts";
import { parseSetupCompanyOptions } from "../save/schema/setup-company-options.ts";
import { parseNewGameFeatureSupport } from "../host/new-game-features.ts";

const ALL_SUPPORTED = parseNewGameFeatureSupport({
  company_system_simple: { status: "supported" },
  company_system_simulation: { status: "supported" },
  dividend_tax_flat_withholding: { status: "supported" },
  dividend_tax_ashare_individual: { status: "supported" },
  dividend_tax_exempt: { status: "supported" },
  rights_offering: { status: "supported" },
  issuer_repurchase: { status: "supported" },
  monthly_reports: { status: "supported" },
});

test("默认关闭：不携带任何公司字段，保留财报频率，印花税恢复现行税率", { timeout: 10000 }, () => {
  const monthly = { Monthly: { schedule: { Preset: { preset: "FirstDayEvening", delay: "None" } } } } as const;
  const previous = { ...applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt" }, ALL_SUPPORTED), report_frequency: monthly };
  const next = applyCompanyDraft(previous, DEFAULT_COMPANY_DRAFT, ALL_SUPPORTED);
  for (const field of ["company_system", "dividend_tax_mode", "flat_withholding_bp", "rights_offering_enabled", "issuer_repurchase_enabled", "par_value_per_share", "auto_corporate_foundation"]) assert.equal(field in next, false, field);
  assert.deepEqual(next.report_frequency, monthly);
  assert.equal(next.config.stamp_tax_rate, ASHARE_STAMP_TAX_RATE);
});

test("开启：默认简税 10%、配股/回购关闭、面值 1 元、自动装配；结构通过 Web 严格 parser", { timeout: 10000 }, () => {
  const next = applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true }, ALL_SUPPORTED);
  assert.equal(next.dividend_tax_mode, "FlatWithholding");
  assert.equal(next.flat_withholding_bp, 1000);
  assert.equal(next.rights_offering_enabled, false);
  assert.equal(next.issuer_repurchase_enabled, false);
  assert.equal(next.par_value_per_share, "100");
  assert.equal(next.auto_corporate_foundation, true);
  assert.equal(next.config.stamp_tax_rate, 0.0005);
  assert.equal("company_operations" in next, false);
  const parsed = parseSetupCompanyOptions(next as unknown as Record<string, unknown>, "setup");
  assert.equal(parsed.company_system?.mode, "Simple");
});

test("不扣税模式免印花税且不携带简税比例；大 A 方式也不携带比例", { timeout: 10000 }, () => {
  const exempt = applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt" }, ALL_SUPPORTED);
  assert.equal(exempt.config.stamp_tax_rate, 0);
  assert.equal("flat_withholding_bp" in exempt, false);
  const ashare = applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "AShareIndividual" }, ALL_SUPPORTED);
  assert.equal(ashare.config.stamp_tax_rate, 0.0005);
  assert.equal("flat_withholding_bp" in ashare, false);
  assert.throws(() => applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, flatWithholdingBp: 10001 }, ALL_SUPPORTED), /0–10000bp/);
});

test("CompanyId 按代码升序；期初实收资本 = 面值 × 总股本；增值税 13%、所得税 25%、亏损结转 5 年", { timeout: 10000 }, () => {
  const config = defaultCompanySystemConfig(DEFAULT_SETUP.stocks, "100").config;
  const codes = [...DEFAULT_SETUP.stocks].map(stock => stock.code).sort();
  assert.deepEqual(config.companies.map(company => company.company), [0, 1, 2, 3, 4]);
  const first = config.companies[0]!;
  const stock = DEFAULT_SETUP.stocks.find(item => item.code === codes[0])!;
  assert.deepEqual(first.finance.opening_lines.map(line => [line.account, line.side, line.amount]), [["1122", "Debit", `${stock.total_shares}.00`], ["4001", "Credit", `${stock.total_shares}.00`]]);
  assert.deepEqual(first.finance.tax_policy, { version: 1, vat: { output_rate_bp: 1300, input_rate_bp: 1300, deductible_share_bp: 10000 }, income_tax: { rate_bp: 2500, loss_carryforward_years: 5 } });
  assert.equal(config.settlement_cycle, "Quarterly");
  assert.ok(config.companies.every(company => company.preferences.cash_dividend === null && company.preferences.stock_distribution === null));
  assert.equal(defaultCompanySystemConfig(DEFAULT_SETUP.stocks, "250").config.companies[0]!.finance.opening_lines[0]!.amount, `${BigInt(stock.total_shares) * 250n / 100n}.${((BigInt(stock.total_shares) * 250n) % 100n).toString().padStart(2, "0")}`);
});

test("预设外的证券与非法面值显式拒绝", { timeout: 10000 }, () => {
  assert.throws(() => defaultCompanySystemConfig([{ ...DEFAULT_SETUP.stocks[0]!, code: "688001" }], "100"), /688001/);
  assert.throws(() => defaultCompanySystemConfig(DEFAULT_SETUP.stocks, "0"), /面值/);
});

test("宿主不支持的配股／回购／税务模式在应用时显式拒绝，sanitizeCompanyDraft 自动收回并保留已支持字段", { timeout: 10000 }, () => {
  const limited = {
    ...ALL_SUPPORTED,
    rights_offering: { status: "unsupported" as const, reason: "待实现配股清算" },
    dividend_tax_exempt: { status: "unsupported" as const, reason: "宿主关闭免税模式" },
  };
  assert.throws(() => applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, rightsOfferingEnabled: true }, limited), /待实现配股清算/);
  assert.throws(() => applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt" }, limited), /宿主关闭免税模式/);
  const sanitized = sanitizeCompanyDraft({ ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt", rightsOfferingEnabled: true, issuerRepurchaseEnabled: true }, limited);
  assert.deepEqual(sanitized, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "FlatWithholding", rightsOfferingEnabled: false, issuerRepurchaseEnabled: true });
  const old = { ...applyCompanyDraft(DEFAULT_SETUP, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt", parValueCents: "200" }, ALL_SUPPORTED), rights_offering_enabled: true };
  assert.deepEqual(companyDraftOf(old), { enabled: true, taxMode: "Exempt", flatWithholdingBp: 1000, rightsOfferingEnabled: true, issuerRepurchaseEnabled: false, parValueCents: "200" });
  assert.deepEqual(companyDraftOf(DEFAULT_SETUP), DEFAULT_COMPANY_DRAFT);
});
