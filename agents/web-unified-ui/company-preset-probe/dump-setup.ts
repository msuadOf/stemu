// 导出“默认 setup + 公司默认预设”的完整 SessionSetup JSON，供 Rust 探针用真实引擎校验。
import { writeFileSync } from "node:fs";
import { DEFAULT_SETUP } from "../../../apps/web/src/config/defaults.ts";
import { applyCompanyDraft, DEFAULT_COMPANY_DRAFT } from "../../../apps/web/src/config/company-default-preset.ts";
const out = process.argv[2];
// SMALL=1 时缩小 NPC 规模，只验证公司系统装配；正式验证使用完整默认规模。
// 同时缩短交易日为 240 tick 且不含集合竞价，便于跨多个季度推进（仅探针用途）。
const base = process.env.SMALL === "1" ? { ...DEFAULT_SETUP, npcs: { ...DEFAULT_SETUP.npcs, retail_count: 200 }, ticks_per_day: 240, auction_ticks: 0, closing_auction_ticks: 0, start_date: "2030-01-02" } : DEFAULT_SETUP;
const variants = {
  flat: applyCompanyDraft(base, { ...DEFAULT_COMPANY_DRAFT, enabled: true }),
  ashare: applyCompanyDraft(base, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "AShareIndividual" }),
  // 配股／回购已在 applyCompanyDraft 中拒绝；探针直接改字段复现引擎行为（2026-12-15：配股首个日结失败）。
  rights_only: { ...applyCompanyDraft(base, { ...DEFAULT_COMPANY_DRAFT, enabled: true }), rights_offering_enabled: true },
  repurchase_only: { ...applyCompanyDraft(base, { ...DEFAULT_COMPANY_DRAFT, enabled: true }), issuer_repurchase_enabled: true },
  exempt_par2: applyCompanyDraft(base, { ...DEFAULT_COMPANY_DRAFT, enabled: true, taxMode: "Exempt", parValueCents: "200" }),
  disabled: applyCompanyDraft(base, DEFAULT_COMPANY_DRAFT),
  plain_default: base,
};
writeFileSync(out, JSON.stringify(variants));
console.log(Object.keys(variants).join(","));
