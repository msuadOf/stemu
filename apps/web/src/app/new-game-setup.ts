import type { SessionSetup } from "../types/engine.ts";
import type { FloatAllocation } from "../types/generated/FloatAllocation.ts";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import { applyCompanyDraft, type CompanyNewGameDraft } from "../config/company-default-preset.ts";

export interface NewGameDrafts {
  readonly priceCageEnabled: boolean;
  readonly floatAllocation: FloatAllocation;
  readonly reportFrequency: ReportFrequencyDraft;
  readonly company: CompanyNewGameDraft;
}

/**
 * 把新游戏草稿写入 SessionSetup（只用于创建新局，不改当前局）。
 * 财报频率：季度 = 既有默认行为，字段缺席（与未设置时完全相同）；月度必须带完整排期，
 * 未选排期的半成品草稿显式拒绝，不默认补一个排期。公司系统按草稿写入默认预设或移除全部公司字段。
 */
export function applyNewGameDrafts(setup: SessionSetup, drafts: NewGameDrafts): SessionSetup {
  if (drafts.reportFrequency === "Monthly") throw new Error("请明确选择月报排期后再创建新局");
  const { report_frequency: _previous, ...rest } = setup;
  const next: SessionSetup = {
    ...rest,
    config: { ...setup.config, price_cage_enabled: drafts.priceCageEnabled },
    float_allocation: drafts.floatAllocation,
  };
  const withReports = drafts.reportFrequency === "Quarterly" ? next : { ...next, report_frequency: drafts.reportFrequency };
  return applyCompanyDraft(withReports, drafts.company);
}

/** 从现有局的设置读出财报频率草稿；缺席即季度默认。 */
export function reportFrequencyDraftOf(setup: SessionSetup): ReportFrequencyDraft {
  return setup.report_frequency ?? "Quarterly";
}
