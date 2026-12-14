import type { ReactNode } from "react";
import { AccountOverview, ChartAttribution, DataManagement, GameStateControls, type UserPanelProps } from "./LocalRefreshViews.tsx";
import { ScopeTag, Segmented, SettingRow, SettingsGroup } from "../ui/primitives.tsx";
import type { IndicatorDataSource } from "../store/store.ts";
import { UNWIRED_NEW_GAME_SWITCHES } from "./settings-catalog.ts";
import { ReportFrequencyInput } from "../components/ReportFrequencyInput.tsx";
import type { ReportFrequencyDraft } from "../components/report-frequency.ts";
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
  /** 新游戏 / 共享市场管理区域（由外壳按宿主类型提供）。 */
  readonly newGame: ReactNode;
  /** 运行日志、返回启动选择等会话级操作。 */
  readonly session: ReactNode;
}

/**
 * 新游戏高级设置：默认收起，按默认配置创建；展开后可修改。
 * 摘要行显示当前选择，避免收起时看不到非默认值。
 */
export function NewGameAdvancedSettings({ reportFrequency, onReportFrequencyChange }: { reportFrequency: ReportFrequencyDraft; onReportFrequencyChange: (value: ReportFrequencyDraft) => void }) {
  const summary = reportFrequency === "Quarterly" ? "季度财报（默认）" : reportFrequency === "Monthly" ? "月度财报（排期未选）" : "月度财报";
  return <details className="new-game-advanced">
    <summary>高级设置 · {summary}</summary>
    <ReportFrequencyInput value={reportFrequency} onChange={onReportFrequencyChange} />
    <div className="settings-unwired">
      <ScopeTag scope="unsupported" />
      <p>{UNWIRED_NEW_GAME_SWITCHES.join("、")}：SessionSetup 已有对应字段，但 Web 本地新局还没有经确认的公司系统默认配置，暂不提供开关。</p>
    </div>
  </details>;
}

/**
 * 设置中心：按生效范围分组。
 * - 运行控制写入当前游戏宿主并立即生效；
 * - 显示偏好只影响本机界面；
 * - 新游戏设置只在创建新局时随 SessionSetup 固化。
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
    <SettingsGroup title="新游戏设置" scope="new-game" description="以下选项只在点击“创建新游戏”时写入新局设置，并随存档固化；不改变当前局。" className="settings-new-game">
      {props.newGame}
    </SettingsGroup>
    <SettingsGroup title="会话与诊断" className="settings-session">
      {props.session}
      <ChartAttribution />
    </SettingsGroup>
  </div>;
}
