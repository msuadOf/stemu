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
  const persistence = {
    createCredentialStore: (): never => assert.fail("不应重新登录"),
    saveFiles: createSaveFileCommands(platformSaveFiles),
    readLegacy: async () => null, watchlistStorage: () => localStorage, pauseStorage: () => sessionStorage,
  };
  return render(<Provider store={store}><App startup={{ ...createSessionStartup(false), archive: { has: async () => false, remove: async () => assert.fail("不应删除存档") } }} persistence={persistence} /></Provider>);
}

function renderError(error: HostFailure | string, returning = false, remote = false) {
  const view = mount(remote);
  if (returning) {
    session().stopStartupRef.current = () => new Promise(() => {});
    fireEvent.click(screen.getByRole("button", { name: /取消加载/ }));
    screen.getByText(/正在结束当前启动/);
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
  const html = renderError("远端初始化失败", false, true);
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

test("行情和时钟推进不重渲染根 Shell，错误页仍显示最新 tick", () => {
  const snapshot = baseState().snapshot;
  store.dispatch(setSnapshot(snapshot));
  mount();
  const renders = lifecycle.mock.calls.length;
  assert.ok(renders > 0);
  act(() => { store.dispatch(setSnapshot({ ...snapshot, markets: { ...snapshot.markets } })); });
  assert.equal(lifecycle.mock.calls.length, renders);
  act(() => { store.dispatch(setSnapshot({ ...snapshot, tick: snapshot.tick + 1 })); });
  assert.equal(lifecycle.mock.calls.length, renders);
  act(() => session().fatalHostErrorRef.current("行情中断"));
  assert.equal(screen.getByRole("alert").getAttribute("data-game-tick"), String(snapshot.tick + 1));
});

test("加载时只播报当前阶段，超时后不再显示进度或建议替换存档", () => {
  mount();
  act(() => session().setStartupProgress("正在初始化行情引擎"));
  assert.equal(screen.getByRole("status").textContent, "正在初始化行情引擎…");
  act(() => session().fatalHostErrorRef.current({ code: "WASM_WORKER_INIT_TIMEOUT", where: "worker-host.initialize", message: "启动超时" }));
  screen.getByRole("heading", { name: "游戏启动超时" });
  screen.getByRole("button", { name: "刷新页面重试" });
  assert.equal(screen.queryByRole("status"), null);
  assert.equal(screen.queryByRole("button", { name: "创建新游戏" }), null);
});

test("启动记录包含先后阶段和耗时，出错时复制同一份记录", async () => {
  const writeText = vi.fn(async (_text: string) => {});
  vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
  mount();
  act(() => {
    session().setStartupProgress("正在启动 Worker");
    session().setStartupProgress("正在建立市场会话");
  });
  assert.match(screen.getByRole("log").textContent!, /\d+ ms.*正在启动 Worker/);
  act(() => session().fatalHostErrorRef.current({ code: "WASM_WORKER_INIT_TIMEOUT", where: "worker-host.initialize", message: "启动超时" }));
  const details = screen.getByLabelText("错误反馈详情").textContent!;
  assert.match(details, /启动记录[\s\S]*正在启动 Worker[\s\S]*正在建立市场会话/);
  await act(async () => fireEvent.click(screen.getByRole("button", { name: "复制错误反馈" })));
  assert.equal(writeText.mock.calls[0][0], details);
});

test("启动超过五秒可手动刷新，等待中的进度仍可继续更新", () => {
  vi.useFakeTimers();
  try {
    mount();
    assert.equal(screen.queryByRole("button", { name: "刷新页面重试" }), null);
    act(() => vi.advanceTimersByTime(5000));
    screen.getByRole("button", { name: "刷新页面重试" });
    act(() => session().setStartupProgress("正在建立市场会话"));
    assert.equal(screen.getByRole("status").textContent, "正在建立市场会话…");
  } finally { cleanup(); vi.useRealTimers(); }
});
