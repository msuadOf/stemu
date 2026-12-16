import { FloatAllocationInput } from "../components/FloatAllocationInput.tsx";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import { StartDateInput } from "../components/StartDateInput.tsx";
import type { CompanyNewGameDraft } from "../config/company-default-preset.ts";
import type { NewGameFeatureSupport } from "../host/new-game-features.ts";
import type { FloatAllocation } from "../types/engine.ts";
import { NewGameAdvancedSettings } from "./SettingsCenter.tsx";

export interface NewGameSetupFieldsProps {
  readonly startDate: string;
  readonly startDateError: string | null;
  readonly onStartDateChange: (value: string) => void;
  readonly floatAllocation: FloatAllocation;
  readonly onFloatAllocationChange: (value: FloatAllocation) => void;
  readonly reportFrequency: ReportFrequencyDraft;
  readonly onReportFrequencyChange: (value: ReportFrequencyDraft) => void;
  readonly company: CompanyNewGameDraft;
  readonly onCompanyChange: (value: CompanyNewGameDraft) => void;
  readonly features: NewGameFeatureSupport;
}

/**
 * 新游戏设置表单：展示在游戏初始化/启动选择界面（以及远程新建共享市场），
 * 开局时随 SessionSetup 固化，进入游戏后不可修改。
 */
export function NewGameSetupFields({
  startDate,
  startDateError,
  onStartDateChange,
  floatAllocation,
  onFloatAllocationChange,
  reportFrequency,
  onReportFrequencyChange,
  company,
  onCompanyChange,
  features,
}: NewGameSetupFieldsProps) {
  return (
    <section className="startup-new-game-settings" aria-label="新游戏设置">
      <h3>新游戏设置</h3>
      <p className="startup-new-game-hint">以下选项在开局时写入新局设置并随存档固化，进入游戏后不可修改。</p>
      <StartDateInput value={startDate} error={startDateError} onChange={onStartDateChange} />
      <FloatAllocationInput value={floatAllocation} onChange={onFloatAllocationChange} />
      <NewGameAdvancedSettings
        reportFrequency={reportFrequency}
        onReportFrequencyChange={onReportFrequencyChange}
        company={company}
        onCompanyChange={onCompanyChange}
        features={features}
      />
    </section>
  );
}
