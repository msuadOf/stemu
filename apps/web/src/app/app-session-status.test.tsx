// @vitest-environment jsdom
import assert from "node:assert/strict";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, test, vi } from "vitest";
import { Provider } from "react-redux";
import App from "../App.tsx";
import { createSessionStartup } from "../host/session-startup.ts";
import { createSaveFileCommands } from "../save/save-file.ts";
import { platformSaveFiles } from "../host/save-file-platform.ts";
import { setSnapshot, store } from "../store/store.ts";
import type { HostFailure } from "../host/host-update.ts";
import type { useSessionHostLifecycle } from "./useSessionHostLifecycle.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { baseState } from "../host/protocol-test-fixtures.ts";

const { lifecycle, initialTarget } = vi.hoisted(() => ({
  lifecycle: vi.fn<typeof useSessionHostLifecycle>(),
  initialTarget: vi.fn<typeof import("../host/startup-policy.ts").initialStartupTarget>(),
}));
vi.mock("./useSessionHostLifecycle.ts", () => ({ useSessionHostLifecycle: lifecycle }));
vi.mock("../host/startup-policy.ts", async original => ({
  ...await original<typeof import("../host/startup-policy.ts")>(), initialStartupTarget: initialTarget,
}));

afterEach(() => { cleanup(); vi.resetAllMocks(); vi.unstubAllGlobals(); });
const session = () => lifecycle.mock.calls.at(-1)![0];

function mount(remote = false) {
  initialTarget.mockReturnValue(remote ? {
    kind: "remote", baseUrl: "https://game.example", market: {
      token: "fixture", created: false, context: {
        session_id: "session", setup: DEFAULT_SETUP, seed: "1", resumed: true, generation: "1",
        member: { account_id: "1", admission_funding: { external_cash: "0" } },
        can_control: false, needs_rejoin: false,
      },
    },
  } : { kind: "wasm" });
  lifecycle.mockReturnValue(null);
  const persistence = {
    createCredentialStore: (): never => assert.fail("不应重新登录"),
    saveFiles: createSaveFileCommands(platformSaveFiles),
    readLegacy: async () => null, watchlistStorage: () => localStorage, pauseStorage: () => sessionStorage,
  };
  return render(<Provider store={store}><App startup={createSessionStartup(false)} persistence={persistence} /></Provider>);
}

function renderError(error: HostFailure | string, returning = false, handover = false, remote = false) {
  const view = mount(remote);
  if (returning) {
    session().stopStartupRef.current = () => new Promise(() => {});
    fireEvent.click(screen.getByRole("button", { name: /取消加载/ }));
    screen.getByText(/正在结束当前启动/);
  }
  if (handover) {
    const forbidden = () => assert.fail("终局不得调用恢复动作");
    lifecycle.mockReturnValue({
      handover: { kind: "lost", reason: "schema-invalid" }, selectedIntent: null, busy: false,
      error: null, onContinue: forbidden, onSelectFile: forbidden, onSelectNew: forbidden, onCancel: forbidden,
    });
  }
  act(() => session().fatalHostErrorRef.current(error));
  return view.container.innerHTML;
}

test("加载期间播报内存提示，取消后只停止一次并回到启动选择", async () => {
  mount();
  const stop = vi.fn(async () => {});
  session().stopStartupRef.current = stop;
  act(() => session().setNotice("内存不足，即将重载"));
  const message = screen.getByText("内存不足，即将重载");
  assert.equal(message.getAttribute("role"), "status");
  assert.equal(message.getAttribute("aria-live"), "polite");
  await act(async () => { fireEvent.click(screen.getByRole("button", { name: /取消加载/ })); });
  assert.equal(stop.mock.calls.length, 1);
  screen.getByRole("button", { name: "启动游戏" });
});

test("宿主错误从实际回调传到反馈页时保留 code、位置和原因", () => {
  renderError({ code: "HOST_FAILED", where: "host.start", message: "行情启动失败" });
  const alert = screen.getByRole("alert").textContent;
  for (const detail of ["HOST_FAILED", "host.start", "行情启动失败"]) assert.ok(alert.includes(detail));
});
for (const code of ["MEMORY_RESIDUAL_EXHAUSTED", "MEMORY_HANDOVER_CORRUPT"]) {
  test(`App实际错误分支对${code}只留终局面，不暴露同链恢复入口`, () => {
    const html = renderError({ code, where: "wasm-memory-storage.recovery", message: "真实失败", recoverable: true, recoveryActions: ["创建新游戏"] });
    assert.match(html, /全新标签页手动打开原网址/);
    assert.match(html, /不可直接恢复/);
    assert.match(html, /不要使用浏览器恢复或复制标签页/);
    assert.equal((html.match(/<button\b/g) || []).length, 1);
    assert.doesNotMatch(html, /宿主启动恢复|存档错误恢复|>刷新页面重试<|>返回启动选择<|>创建新游戏<|>选择其他日终存档</);
  });
}
test("终局优先于重选进行中，保留明确终局详情", () => {
  const html = renderError({ code: "MEMORY_HANDOVER_CORRUPT", where: "memory.recovery", message: "交接记录校验失败" }, true);
  assert.match(html, /内存残留账无法安全恢复/);
  assert.match(html, /交接记录校验失败/);
  assert.doesNotMatch(html, /正在结束当前启动/);
});
test("终局guard高于非空交接面板，不显示继续/别档/新局/取消入口", () => {
  const html = renderError(
    { code: "MEMORY_HANDOVER_CORRUPT", where: "memory.recovery", message: "交接记录校验失败" },
    false,
    true,
  );
  assert.match(html, /内存残留账无法安全恢复/);
  assert.match(html, /全新标签页手动打开原网址/);
  assert.doesNotMatch(html, /重载后存档确认|>继续所选目标<|>选择其他日终存档<|>创建新游戏<|>取消，返回启动选择</);
  assert.equal((html.match(/<button\b/g) || []).length, 1);
});
test("其他结构化或字符串错误保留既有明确恢复入口", () => {
  for (const error of ["普通启动失败", { code: "MEMORY_MEASUREMENT_NOT_READY", where: "memory.measurement", message: "缺少真实测量" }]) {
    const html = renderError(error);
    assert.match(html, /刷新页面重试/); assert.match(html, /返回启动选择/);
    assert.match(html, /创建新游戏/); assert.match(html, /选择其他日终存档/);
    assert.equal((html.match(/<button\b/g) || []).length, 5);
    cleanup();
  }
});

test("共享市场的启动失败也不会显示本地存档恢复入口", () => {
  const html = renderError("远端初始化失败", false, false, true);
  assert.match(html, /返回启动选择/);
  assert.doesNotMatch(html, /选择其他日终存档|创建新游戏/);
});

test("上一局留下的行情不能代替本局基线", () => {
  mount();
  act(() => {
    store.dispatch(setSnapshot({ ...baseState().snapshot, accounts: { 0: { cash: "100000", reserved_cash: "0", reserved_sell_qty: {}, positions: {} } } }));
    session().setReady(true);
  });
  screen.getByText(/正在加载行情引擎/);
  assert.equal(screen.queryByRole("alert"), null);
});

test("共享市场旁观者不能调速、暂停或读取本地存档", () => {
  vi.stubGlobal("innerWidth", 390);
  mount(true);
  act(() => {
    store.dispatch(setSnapshot({ ...baseState().snapshot, accounts: { 0: { cash: "100000", reserved_cash: "0", reserved_sell_qty: {}, positions: {} } } }));
    session().setReady(true);
    session().setHostBaselineReady(true);
  });
  fireEvent.click(screen.getByRole("button", { name: "打开我的与存档" }));
  screen.getByRole("region", { name: "共享市场管理" });
  assert.equal(screen.queryByRole("button", { name: "读取本地进度" }), null);
  assert.ok(screen.getByRole("button", { name: "从文件读取" }).hasAttribute("disabled"));
  assert.ok(document.querySelector(".speed-select select:disabled"));
  assert.ok(document.querySelector(".simulation-button:disabled"));
  assert.ok(screen.getByRole("combobox", { name: "模拟速度" }).hasAttribute("disabled"));
  assert.ok(screen.getByRole("button", { name: /^(继续|暂停)模拟$/ }).hasAttribute("disabled"));
  for (const name of ["收盘后暂停复盘", "开盘前暂停查看资讯"]) {
    assert.ok(screen.getByRole("checkbox", { name }).hasAttribute("disabled"));
  }
});

test("同一 tick 仅行情引用变化不重渲染根 Shell，时钟推进仍更新", () => {
  const snapshot = baseState().snapshot;
  store.dispatch(setSnapshot(snapshot));
  mount();
  const renders = lifecycle.mock.calls.length;
  assert.ok(renders > 0);
  act(() => { store.dispatch(setSnapshot({ ...snapshot, markets: { ...snapshot.markets } })); });
  assert.equal(lifecycle.mock.calls.length, renders);
  act(() => { store.dispatch(setSnapshot({ ...snapshot, tick: snapshot.tick + 1 })); });
  assert.ok(lifecycle.mock.calls.length > renders);
});
