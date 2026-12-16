import type { ReactNode } from "react";
import { AccountOverview, ChartAttribution, DataManagement, GameStateControls, type UserPanelProps } from "./LocalRefreshViews.tsx";
import { Segmented, SettingRow, SettingsGroup, ToggleSwitch } from "../ui/primitives.tsx";
import type { IndicatorDataSource } from "../store/store.ts";
import { ReportFrequencyInput } from "../components/ReportFrequencyInput.tsx";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
import { TaxModeInput } from "../components/TaxModeInput.tsx";
import { ParValueInput } from "../components/ParValueInput.tsx";
import { STOCK_NAMES } from "../config/defaults.ts";
import { DEFAULT_COMPANY_PRESET_ID, DEFAULT_COMPANY_PROFILES, TAX_MODE_FEATURES, type CompanyNewGameDraft } from "../config/company-default-preset.ts";
import { unsupportedReason, type NewGameFeatureKey, type NewGameFeatureSupport } from "../host/new-game-features.ts";
import "./settings-center.css";

type Theme = "light" | "dark";

export interface SettingsCenterProps {
  readonly user: UserPanelProps;
  readonly theme: Theme;
  readonly onThemeChange: (theme: Theme) => void;
  readonly indicatorDataSource: IndicatorDataSource;
  readonly onIndicatorDataSourceChange: (source: IndicatorDataSource) => void;
  readonly showRenderFps: boolean;
  readonly onShowRenderFpsChange: (show: boolean) => void;
  /** 当前局已固化的开局配置只读摘要（调整新局设置请返回启动选择界面）。 */
  readonly currentGame: ReactNode;
  /** 运行日志、返回启动选择等会话级操作。 */
  readonly session: ReactNode;
}

/**
 * 新游戏高级设置：默认收起，按默认配置创建；展开后可修改。
 * 摘要行显示当前选择，避免收起时看不到非默认值。
 */
export function NewGameAdvancedSettings({ reportFrequency, onReportFrequencyChange, company, onCompanyChange, features }: {
  reportFrequency: ReportFrequencyDraft;
  onReportFrequencyChange: (value: ReportFrequencyDraft) => void;
  company: CompanyNewGameDraft;
  onCompanyChange: (value: CompanyNewGameDraft) => void;
  /** 宿主新局功能声明：不支持的选项照常列出但禁用并说明原因。 */
  features: NewGameFeatureSupport;
}) {
  const reportSummary = reportFrequency === "Quarterly" ? "季度财报（默认）" : reportFrequency === "Monthly" ? "月度财报（排期未选）" : "月度财报";
  const companySummary = company.enabled ? `公司系统：默认预设 · ${TAX_MODE_LABELS[company.taxMode]}` : "公司系统关闭（默认）";
  const patch = (changes: Partial<CompanyNewGameDraft>) => onCompanyChange({ ...company, ...changes });
  const reason = (key: NewGameFeatureKey) => unsupportedReason(features, key);
  const taxUnsupported = Object.fromEntries((Object.keys(TAX_MODE_FEATURES) as CompanyNewGameDraft["taxMode"][]).flatMap(mode => { const why = reason(TAX_MODE_FEATURES[mode]); return why === null ? [] : [[mode, why]]; }));
  const simulationReason = reason("company_system_simulation") ?? "Web 新局尚未提供 Simulation 配置入口";
  return <details className="new-game-advanced">
    <summary>高级设置 · {reportSummary} · {companySummary}</summary>
    <ReportFrequencyInput value={reportFrequency} onChange={onReportFrequencyChange} monthlyUnsupportedReason={reason("monthly_reports")} />
    <fieldset className="new-game-company">
      <legend>公司系统（仅新游戏生效）</legend>
      <ToggleSwitch label={`启用公司系统（Simple，默认预设 ${DEFAULT_COMPANY_PRESET_ID}）`} checked={company.enabled} disabledReason={reason("company_system_simple")} onChange={enabled => patch({ enabled })}
        hint="开启后各上市公司按季度生成虚拟营收、开支与利润，并装配股东名册与注册资本。参数为游戏虚拟值，不对应真实公司，也不由股价倒推；默认不配置分红/送转偏好，不承诺分红。" />
      <ToggleSwitch label="公司系统 Simulation 模式" checked={false} disabledReason={simulationReason} onChange={() => {}} />
      {company.enabled && <>
        <TaxModeInput value={company.taxMode} onChange={taxMode => patch({ taxMode })} flatWithholdingBp={company.flatWithholdingBp} onFlatWithholdingBpChange={flatWithholdingBp => patch({ flatWithholdingBp })} unsupported={taxUnsupported} />
        {company.taxMode === "AShareIndividual" && <p className="new-game-company-unavailable" role="status">大 A 方式需为每个个人账户开立股息税账：按默认 2 万散户规模，创建新局可能需要数分钟（2026-12-15 引擎实测：2000 散户约 0.6 秒、4000 散户约 2.1 秒，耗时随规模约平方增长）。</p>}
        <ToggleSwitch label="配股／增发" checked={company.rightsOfferingEnabled} disabledReason={reason("rights_offering")} onChange={rightsOfferingEnabled => patch({ rightsOfferingEnabled })} hint="ADR-0039：仅新游戏生效，随存档固化。" />
        <ToggleSwitch label="发行人回购" checked={company.issuerRepurchaseEnabled} disabledReason={reason("issuer_repurchase")} onChange={issuerRepurchaseEnabled => patch({ issuerRepurchaseEnabled })} hint="ADR-0038：开启时开局为发行人开立回购专户（零现金起步）。" />
        <ParValueInput value={company.parValueCents} onChange={parValueCents => patch({ parValueCents })} />
        <table className="new-game-company-preset" aria-label="默认公司预设（每季度基准）">
          <thead><tr><th scope="col">证券</th><th scope="col">营收（亿元）</th><th scope="col">固定开支（亿元）</th><th scope="col">变动开支占比</th></tr></thead>
          <tbody>{Object.entries(DEFAULT_COMPANY_PROFILES).map(([code, profile]) => <tr key={code}><th scope="row">{STOCK_NAMES[code] ?? code} {code}</th><td>{yuanToYi(profile.revenue)}</td><td>{yuanToYi(profile.fixedExpense)}</td><td>{profile.variableRatioBp / 100}%</td></tr>)}</tbody>
        </table>
        <p>会计口径：增值税 13%、企业所得税 25%、亏损结转 5 年；自然季度结算，8 个季度虚拟前史；期间波动由本局 seed 的有界扰动产生。</p>
      </>}
    </fieldset>
  </details>;
}

const TAX_MODE_LABELS: Record<CompanyNewGameDraft["taxMode"], string> = { FlatWithholding: "简税", AShareIndividual: "大 A 方式", Exempt: "不扣税" };
function yuanToYi(yuan: string): string {
  const [whole] = yuan.split(".");
  return (Number(whole) / 1e8).toFixed(1);
}

/**
 * 设置中心：按生效范围分组。
 * - 运行控制写入当前游戏宿主并立即生效；
 * - 显示偏好只影响本机界面；
 * - 当前局配置为开局时固化的只读信息，调整新游戏设置请返回启动选择界面。
 */
export function SettingsCenter(props: SettingsCenterProps) {
  const { user } = props;
  return <div className="settings-center">
    <SettingsGroup title="账户" className="settings-account">
      <AccountOverview />
    </SettingsGroup>
    <SettingsGroup title="运行控制" scope="runtime" description="写入当前游戏宿主，立即生效；共享市场需要控制权。暂停偏好按自然日边界触发。">
      <GameStateControls running={user.running} pauseAfterClose={user.pauseAfterClose} pauseBeforeOpen={user.pauseBeforeOpen} pausePreferencesPending={user.pausePreferencesPending} deliveryMode={user.deliveryMode} deliveryModes={user.deliveryModes} deliveryLabels={user.deliveryLabels} onPauseAfterCloseChange={user.onPauseAfterCloseChange} onPauseBeforeOpenChange={user.onPauseBeforeOpenChange} onDeliveryModeChange={user.onDeliveryModeChange} />
    </SettingsGroup>
    <SettingsGroup title="显示偏好" scope="local" description="只影响本机界面，不改变行情、撮合或存档。">
      <SettingRow label="界面主题" control={<Segmented label="界面主题" value={props.theme} options={[{ value: "light", label: "亮色" }, { value: "dark", label: "暗色" }]} onChange={props.onThemeChange} />} />
      <SettingRow label="行情指标计算来源" hint="Rust 不支持的指标会显式报错，不自动回退到前端。" control={<Segmented label="行情指标计算来源" value={props.indicatorDataSource} options={[{ value: "frontend", label: "前端" }, { value: "rust", label: "Rust" }]} onChange={props.onIndicatorDataSourceChange} />} />
      <SettingRow label="显示绘制帧率" hint="在顶部状态栏显示分时图最近 1 秒的实际绘制帧数。" control={<label className="settings-switch"><input type="checkbox" checked={props.showRenderFps} onChange={event => props.onShowRenderFpsChange(event.currentTarget.checked)} /><span className="sr-only">显示绘制帧率</span></label>} />
    </SettingsGroup>
    <SettingsGroup title="存档与数据">
      <DataManagement onSave={user.onSave} loadDisabled={user.loadDisabled} onLoad={user.onLoad} onSaveFile={user.onSaveFile} onLoadFile={user.onLoadFile} />
    </SettingsGroup>
    <SettingsGroup title="当前局配置" description="开局参数已随当前局存档固化，进入游戏后不可修改；如需调整新游戏设置并重开，请点击下方「返回启动选择」。" className="settings-current-game">
      {props.currentGame}
    </SettingsGroup>
    <SettingsGroup title="会话与诊断" className="settings-session">
      {props.session}
      <ChartAttribution />
    </SettingsGroup>
  </div>;
}
