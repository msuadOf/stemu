import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import type { CompanyNewGameDraft } from "../config/company-default-preset.ts";

const TAX_MODE_LABELS: Record<CompanyNewGameDraft["taxMode"], string> = { FlatWithholding: "简税", AShareIndividual: "大 A 方式", Exempt: "不扣税" };

export function advancedSettingsSummary(reportFrequency: ReportFrequencyDraft, company: CompanyNewGameDraft): string {
  const reportSummary = reportFrequency === "Quarterly" ? "季度财报（默认）" : reportFrequency === "Monthly" ? "月度财报（排期未选）" : "月度财报";
  const companySummary = company.enabled ? `公司系统：默认预设 · ${TAX_MODE_LABELS[company.taxMode]}` : "公司系统关闭（默认）";
  return `高级设置 · ${reportSummary} · ${companySummary}`;
}
