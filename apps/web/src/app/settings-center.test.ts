// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { createElement, type ComponentProps } from "react";
import { Provider } from "react-redux";
import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { store } from "../store/store.ts";
import { NewGameAdvancedSettings, SettingsCenter, type SettingsCenterProps } from "./SettingsCenter.tsx";
import { DEFAULT_COMPANY_DRAFT, type CompanyNewGameDraft } from "../config/company-default-preset.ts";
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

afterEach(cleanup);
function setup(overrides: Partial<SettingsCenterProps> = {}) {
  const calls: string[] = [];
  const props: SettingsCenterProps = {
    user: {
      running: false, pauseAfterClose: false, pauseBeforeOpen: true, pausePreferencesPending: false,
      deliveryMode: "push", deliveryModes: ["push", "pull"], deliveryLabels: { push: "服务端推送 60Hz", pull: "客户端拉取 60Hz" },
      onPauseAfterCloseChange: (value) => calls.push(`after:${value}`), onPauseBeforeOpenChange: (value) => calls.push(`before:${value}`),
      onDeliveryModeChange: (mode) => calls.push(`delivery:${mode}`), onSave: () => calls.push("save"), onLoad: () => calls.push("load"),
      onSaveFile: () => calls.push("save-file"), onLoadFile: () => calls.push("load-file"),
    },
    theme: "light", onThemeChange: (value) => calls.push(`theme:${value}`),
    indicatorDataSource: "frontend", onIndicatorDataSourceChange: (value) => calls.push(`source:${value}`),
    showRenderFps: true, onShowRenderFpsChange: (value) => calls.push(`fps:${value}`),
    currentGame: createElement("section", { "aria-label": "当前局开局配置" }, createElement("p", null, "模拟起始日期：2030-01-01")),
    session: createElement("p", null, "运行日志"),
    ...overrides,
  };
  const providerProps: ComponentProps<typeof Provider> = { store, children: createElement(SettingsCenter, props) };
  const view = render(createElement(Provider, providerProps));
  return { view, calls };
}

test("按生效范围分组，局内设置只展示当前局只读配置而不提供新游戏设置表单", { timeout: 10000 }, () => {
  const { view } = setup();
  const runtime = view.getByRole("region", { name: "运行控制" });
  assert.ok(within(runtime).getByText("运行中生效 · 写入游戏宿主"));
  assert.ok(within(runtime).getByRole("region", { name: "游戏状态" }));
  assert.ok(within(view.getByRole("region", { name: "显示偏好" })).getByText("本机显示偏好"));
  const currentGame = view.getByRole("region", { name: "当前局配置" });
  assert.ok(within(currentGame).getByText(/进入游戏后不可修改/));
  assert.ok(within(currentGame).getByRole("region", { name: "当前局开局配置" }));
  assert.equal(view.queryByRole("region", { name: "新游戏设置" }), null);
  assert.equal(view.queryByRole("button", { name: "创建新游戏" }), null);
});

test("运行控制与显示偏好回调到对应入口", { timeout: 10000 }, () => {
  const { view, calls } = setup();
  fireEvent.click(view.getByRole("checkbox", { name: "收盘后暂停复盘" }));
  fireEvent.change(view.getByLabelText("刷新方式"), { target: { value: "pull" } });
  fireEvent.click(within(view.getByRole("group", { name: "界面主题" })).getByRole("button", { name: "暗色" }));
  fireEvent.click(within(view.getByRole("group", { name: "行情指标计算来源" })).getByRole("button", { name: "Rust" }));
  fireEvent.click(view.getByRole("checkbox", { name: "显示绘制帧率" }));
  fireEvent.click(view.getByRole("button", { name: "日终存档说明" }));
  assert.deepEqual(calls, ["after:true", "delivery:pull", "theme:dark", "source:rust", "fps:false", "save"]);
  // 当前值再次点击不重复写入。
  fireEvent.click(within(view.getByRole("group", { name: "界面主题" })).getByRole("button", { name: "亮色" }));
  assert.equal(calls.length, 6);
});

test("共享市场没有本地读档入口，保留 Server 说明", { timeout: 10000 }, () => {
  const remote = setup({ user: { ...{ running: true, pauseAfterClose: false, pauseBeforeOpen: false, pausePreferencesPending: true, deliveryMode: null, deliveryModes: [], deliveryLabels: { push: "", pull: "" }, onPauseAfterCloseChange() {}, onPauseBeforeOpenChange() {}, onDeliveryModeChange() {}, onSave() {}, onSaveFile() {}, onLoadFile() {} }, onLoad: undefined } });
  assert.equal(remote.view.queryByRole("button", { name: "读取本地进度" }), null);
  assert.ok(remote.view.getByText(/共享市场日终档案由 Server 保存/));
  assert.equal((remote.view.getByRole("checkbox", { name: "收盘后暂停复盘" }) as HTMLInputElement).disabled, true);
});

test("新游戏高级设置默认收起，摘要显示当前选择；展开可改财报频率与公司系统，并按宿主能力禁用未实现项", { timeout: 10000 }, () => {
  const reports: unknown[] = [];
  const companies: CompanyNewGameDraft[] = [];
  const features = {
    ...ALL_SUPPORTED,
    company_system_simulation: { status: "unsupported" as const, reason: "暂未接入 Simulation" },
    rights_offering: { status: "unsupported" as const, reason: "待实现配股清算" },
  };
  const view = render(createElement(NewGameAdvancedSettings, { reportFrequency: "Quarterly", onReportFrequencyChange: (value) => { reports.push(value); }, company: DEFAULT_COMPANY_DRAFT, onCompanyChange: (value) => { companies.push(value); }, features }));
  const details = view.container.querySelector("details.new-game-advanced") as HTMLDetailsElement;
  assert.equal(details.open, false);
  assert.equal(view.container.querySelector("summary")!.textContent, "高级设置 · 季度财报（默认） · 公司系统关闭（默认）");
  fireEvent.change(view.getByLabelText("财报公开频率"), { target: { value: "Monthly" } });
  assert.deepEqual(reports, ["Monthly"]);
  assert.equal(view.queryByRole("table", { name: "默认公司预设（每季度基准）" }), null);
  const simSwitch = view.getByRole("switch", { name: /公司系统 Simulation 模式/ }) as HTMLButtonElement;
  assert.equal(simSwitch.disabled, true);
  assert.ok(view.getByText(/暂未接入 Simulation/));
  fireEvent.click(view.getByRole("switch", { name: /启用公司系统/ }));
  assert.deepEqual(companies.at(-1), { ...DEFAULT_COMPANY_DRAFT, enabled: true });
  cleanup();
  const enabled = render(createElement(NewGameAdvancedSettings, { reportFrequency: "Monthly", onReportFrequencyChange() {}, company: { ...DEFAULT_COMPANY_DRAFT, enabled: true }, onCompanyChange: (value) => { companies.push(value); }, features }));
  assert.equal(enabled.container.querySelector("summary")!.textContent, "高级设置 · 月度财报（排期未选） · 公司系统：默认预设 · 简税");
  assert.ok(enabled.getByRole("table", { name: "默认公司预设（每季度基准）" }));
  const rightsSwitch = enabled.getByRole("switch", { name: /配股／增发/ }) as HTMLButtonElement;
  assert.equal(rightsSwitch.disabled, true);
  assert.ok(enabled.getByText(/待实现配股清算/));
  const repurchaseSwitch = enabled.getByRole("switch", { name: /发行人回购/ }) as HTMLButtonElement;
  assert.equal(repurchaseSwitch.disabled, false);
  fireEvent.click(enabled.getByRole("radio", { name: /不扣税/ }));
  assert.equal(companies.at(-1)!.taxMode, "Exempt");
});
