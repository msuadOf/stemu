import type { SessionSetup } from "../types/engine.ts";
import type { FloatAllocation } from "../types/generated/FloatAllocation.ts";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import { applyTradingFeesDraft, type TradingFeesDraft } from "../components/trading-fees.ts";
import {
  applyEtfStabilizationDraft,
  type EtfStabilizationDraft,
} from "../components/etf-stabilization-draft.ts";
import { applyCompanyDraft, type CompanyNewGameDraft } from "../config/company-default-preset.ts";
import { unsupportedReason, type NewGameFeatureSupport } from "../host/new-game-features.ts";

export interface NewGameDrafts {
  readonly floatAllocation: FloatAllocation;
  readonly tradingFees?: TradingFeesDraft;
  readonly reportFrequency: ReportFrequencyDraft;
  readonly company: CompanyNewGameDraft;
  readonly etfStabilization?: EtfStabilizationDraft;
  /** 宿主新局功能声明；不支持的选择在创建前显式拒绝。 */
  readonly features: NewGameFeatureSupport;
}

/**
 * 把新游戏草稿写入 SessionSetup（只用于创建新局，不改当前局）。
 * 财报频率：季度 = 既有默认行为，字段缺席（与未设置时完全相同）；月度必须带完整排期，
 * 未选排期的半成品草稿显式拒绝，不默认补一个排期。交易税费与公司系统按草稿写入新局配置。
 */
export function applyNewGameDrafts(setup: SessionSetup, drafts: NewGameDrafts): SessionSetup {
  if (drafts.reportFrequency === "Monthly") throw new Error("请明确选择月报排期后再创建新局");
  const monthlyReason = unsupportedReason(drafts.features, "monthly_reports");
  if (drafts.reportFrequency !== "Quarterly" && monthlyReason !== null) throw new Error(`当前宿主不支持月度财报：${monthlyReason}`);
  const { report_frequency: _previous, ...rest } = setup;
  const next: SessionSetup = {
    ...rest,
    config: { ...setup.config, price_cage_enabled: false },
    float_allocation: drafts.floatAllocation,
  };
  const withReports = drafts.reportFrequency === "Quarterly" ? next : { ...next, report_frequency: drafts.reportFrequency };
  const withCompany = applyCompanyDraft(withReports, drafts.company, drafts.features);
  const stampTaxLockedZero = drafts.company.enabled && drafts.company.taxMode === "Exempt";
  const withFees =
    drafts.tradingFees === undefined
      ? withCompany
      : applyTradingFeesDraft(withCompany, drafts.tradingFees, stampTaxLockedZero);
  return drafts.etfStabilization === undefined
    ? withFees
    : applyEtfStabilizationDraft(withFees, drafts.etfStabilization);
}

/** 从现有局的设置读出财报频率草稿；缺席即季度默认。 */
export function reportFrequencyDraftOf(setup: SessionSetup): ReportFrequencyDraft {
  return setup.report_frequency ?? "Quarterly";
}
