import assert from "node:assert/strict";
import { test } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { applyNewGameDrafts, reportFrequencyDraftOf } from "./new-game-setup.ts";
import { DEFAULT_COMPANY_DRAFT } from "../config/company-default-preset.ts";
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

const monthly = { Monthly: { schedule: { Preset: { preset: "FirstDayEvening", delay: "None" } } } } as const;

test("季度财报保持字段缺席，与默认新局完全一致；价格笼子与流通盘分配写入", { timeout: 10000 }, () => {
  const next = applyNewGameDrafts({ ...DEFAULT_SETUP, report_frequency: monthly }, { priceCageEnabled: false, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: "Quarterly", company: DEFAULT_COMPANY_DRAFT, features: ALL_SUPPORTED });
  assert.equal("report_frequency" in next, false);
  assert.equal(next.config.price_cage_enabled, false);
  assert.equal(DEFAULT_SETUP.config.price_cage_enabled, true);
});

test("月度财报写入完整排期；未选排期的草稿显式拒绝", { timeout: 10000 }, () => {
  const next = applyNewGameDrafts(DEFAULT_SETUP, { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: monthly, company: DEFAULT_COMPANY_DRAFT, features: ALL_SUPPORTED });
  assert.deepEqual(next.report_frequency, monthly);
  assert.throws(() => applyNewGameDrafts(DEFAULT_SETUP, { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: "Monthly", company: DEFAULT_COMPANY_DRAFT, features: ALL_SUPPORTED }), /月报排期/);
  const noMonthly = { ...ALL_SUPPORTED, monthly_reports: { status: "unsupported" as const, reason: "宿主暂不支持月报" } };
  assert.throws(() => applyNewGameDrafts(DEFAULT_SETUP, { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: monthly, company: DEFAULT_COMPANY_DRAFT, features: noMonthly }), /宿主暂不支持月报/);
});

test("现有局缺席财报频率时草稿为季度", { timeout: 10000 }, () => {
  assert.equal(reportFrequencyDraftOf(DEFAULT_SETUP), "Quarterly");
  assert.deepEqual(reportFrequencyDraftOf({ ...DEFAULT_SETUP, report_frequency: monthly }), monthly);
});

test("公司草稿开启时新局携带默认预设，关闭时不带公司字段", { timeout: 10000 }, () => {
  const base = { priceCageEnabled: true, floatAllocation: DEFAULT_SETUP.float_allocation, reportFrequency: "Quarterly" as const, features: ALL_SUPPORTED };
  const on = applyNewGameDrafts(DEFAULT_SETUP, { ...base, company: { ...DEFAULT_COMPANY_DRAFT, enabled: true } });
  assert.equal(on.company_system?.mode, "Simple");
  assert.equal(on.dividend_tax_mode, "FlatWithholding");
  const off = applyNewGameDrafts(on, { ...base, company: DEFAULT_COMPANY_DRAFT });
  assert.equal("company_system" in off, false);
});
