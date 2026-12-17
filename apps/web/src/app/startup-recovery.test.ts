// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { createElement } from "react";
import { StartupScreen } from "./StartupScreen.tsx";
import { AppRoot, type AppRootShellProps } from "./AppRoot.tsx";
import type { SessionSetup } from "../types/engine.ts";
import type { RemoteMarketContext } from "../host/remote-market-context.ts";
import type { RemoteLoginScreen } from "./RemoteLoginScreen.tsx";
import type { HostSpawnFailureReport } from "./HostStatusViews.tsx";

// 只替换远程认证，传入与真实登录页面相同的成功回调。
const { login, report } = vi.hoisted(() => ({
  login: vi.fn<(props: Parameters<typeof RemoteLoginScreen>[0]) => null>(() => null),
  report: vi.fn<(props: Parameters<typeof HostSpawnFailureReport>[0]) => void>(),
}));
vi.mock("./RemoteLoginScreen.tsx", () => ({ RemoteLoginScreen: login }));
vi.mock("./HostStatusViews.tsx", async importOriginal => {
  const original = await importOriginal<typeof import("./HostStatusViews.tsx")>();
  return { ...original, HostSpawnFailureReport(props: Parameters<typeof HostSpawnFailureReport>[0]) {
    report(props);
    return createElement(original.HostSpawnFailureReport, props);
  } };
});

afterEach(() => { cleanup(); vi.clearAllMocks(); });

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  const promise = new Promise<Value>((done) => { resolve = done; });
  return { promise, resolve };
}

function mountApp() {
  let shell!: AppRootShellProps;
  render(createElement(AppRoot, {
    startup: { selectTarget(mode, baseUrl) {
      assert.equal(mode, "remote");
      assert.equal(baseUrl, "https://runtime.example/game");
      return { kind: "remote", baseUrl };
    } },
    createCredentialStore: () => { throw new Error("测试不读取真实凭据"); },
    renderShell(props) { shell = props; return createElement("div", null, "游戏已挂载"); },
  }));
  function startRemote() {
    fireEvent.click(screen.getByRole("radio", { name: "远程 Server" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Server HTTP(S) 地址" }), { target: { value: "https://runtime.example/game" } });
    const previous = login.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "启动游戏" }));
    assert.ok(login.mock.calls.length > previous);
    assert.equal(screen.queryByText("游戏已挂载"), null);
    const [props] = login.mock.calls.at(-1)!;
    const context: RemoteMarketContext = {
      session_id: "recovery-fixture", setup: props.setup, seed: props.seed, resumed: false,
      generation: "1", member: { account_id: "1", admission_funding: { external_cash: "0" } },
      can_control: true, needs_rejoin: false,
    };
    act(() => props.onConnected("recovery-fixture-token", context, false));
    assert.equal(shell.startupTarget.kind, "remote");
    assert.deepEqual(shell.startupTarget.market, { token: "recovery-fixture-token", context, created: false });
    return shell;
  }
  return { startRemote, current: () => shell, failures: () => report.mock.calls.at(-1)![0].failures };
}

test("重选等待已提交的原子 rename/close，下一局不能越过旧写入屏障", async () => {
  const app = mountApp();
  const shell = app.startRemote();
  assert.ok(shell.dayEndPersistenceRef, "日终队列必须由外层 App 共享");
  const queue = shell.dayEndPersistenceRef.current;
  const committed = deferred<void>();
  const entered = deferred<void>();
  let target = "previous archive";
  queue.install("1");
  const oldWrite = queue.completed("1", Promise.resolve("old archive"), async (_slot, current) => {
    assert.equal(current(), true);
    entered.resolve();
    await committed.promise;
    target = "old archive";
  });
  await entered.promise;
  let stopped = false;
  let selecting!: Promise<void>;
  act(() => { selecting = shell.onSelectHost(async () => { stopped = true; }); });
  assert.equal(stopped, true);
  await Promise.resolve();
  assert.equal(app.current().startupTarget.kind, "remote", "旧提交尚未完成时不能卸载到选择页");
  assert.equal(app.current().returningToStartup, true);
  await act(async () => { await shell.onSelectHost(async () => { assert.fail("重选进行中不能再次停止或开启另一转换"); }); });
  committed.resolve();
  await act(async () => { await selecting; });
  assert.equal(await oldWrite, false);
  assert.equal(target, "old archive");
  assert.equal((screen.getByRole("radio", { name: "远程 Server" }) as HTMLInputElement).checked, true);
  const nextShell = app.startRemote();
  assert.equal(nextShell.dayEndPersistenceRef.current, queue);
  queue.install("1");
  await queue.completed("1", Promise.resolve("new archive"), async () => { target = "new archive"; });
  assert.equal(target, "new archive");
});

test("停止失败明确留在原启动，不开始下一局，并允许再次等待共享屏障", async () => {
  const app = mountApp();
  const shell = app.startRemote();
  await act(async () => { await shell.onSelectHost(async () => { throw new Error("原宿主停止失败"); }); });
  const current = app.current();
  assert.ok(current.startupReturnError);
  assert.match(current.startupReturnError, /返回启动选择失败.*原宿主停止失败/);
  assert.equal(current.returningToStartup, false);
  assert.equal(current.startupTarget.kind, "remote");
  await act(async () => { await current.onSelectHost(async () => {}); });
  assert.equal((screen.getByRole("radio", { name: "远程 Server" }) as HTMLInputElement).checked, true);
});

test("自定义新局日期和价格笼子在取消或失败重挂后保留，不重新读快速槽", async () => {
  const app = mountApp();
  let shell = app.startRemote();
  const custom: SessionSetup = {
    ...shell.sessionSetup,
    start_date: "2031-02-03",
    config: { ...shell.sessionSetup.config, price_cage_enabled: false },
  };
  shell.initialSaveSourceRef.current.reset();
  act(() => shell.setSessionSetup(custom));
  let reads = 0;
  for (const reason of ["取消", "初始化失败"]) {
    shell = app.current();
    assert.equal(shell.sessionSetup, custom, reason);
    await act(async () => { await shell.onSelectHost(async () => {}); });
    shell = app.startRemote();
    assert.equal(shell.sessionSetup.start_date, "2031-02-03", reason);
    assert.equal(shell.sessionSetup.config.price_cage_enabled, false, reason);
    assert.equal(await shell.initialSaveSourceRef.current.read(async () => { reads++; return null; }), null);
  }
  assert.equal(reads, 0);
});


test("App 同一 paint 前连续 spawn failure 全部保留，重选新宿主不清报告，用户关闭才清空", { timeout: 10000 }, async () => {
  const app = mountApp();
  const shell = app.startRemote();
  const first = { code: "WORKER_SPAWN_FAILED", where: "wasm.spawn", message: "第一次", cause: { message: "原cause" }, context: { requestId: 1 } };
  const second = { ...first, message: "第二次", context: { requestId: 2 } };
  act(() => { shell.onSpawnFailure(first); shell.onSpawnFailure(second); });
  assert.deepEqual(app.failures(), [first, second]);
  assert.equal(app.failures()[0], first);
  assert.equal(app.failures()[0].cause, first.cause);
  await act(async () => { await shell.onSelectHost(async () => {}); });
  assert.deepEqual(app.failures(), [first, second]);
  const nextShell = app.startRemote();
  assert.deepEqual(app.failures(), [first, second]);
  act(() => { for (let index = 0; index < 40; index++) nextShell.onSpawnFailure(first); });
  assert.equal(app.failures().length, 42, "未确认报告不能静默截断");
  fireEvent.click(screen.getByRole("button", { name: "关闭报告" }));
  assert.deepEqual(app.failures(), []);
  assert.equal(screen.queryByRole("alert", { name: "Worker 创建失败报告" }), null);
});


test("启动选择切换模式和编辑地址不建立连接，提交一次并阻止页面刷新", () => {
  const modes: string[] = [];
  const addresses: string[] = [];
  const start = vi.fn();
  const element = (mode: "local" | "remote") => createElement(StartupScreen, {
    mode, remoteAddress: "", developmentHint: false, error: null, onStart: start,
    onModeChange: value => modes.push(value), onAddressChange: address => addresses.push(address),
  });
  const view = render(element("remote"));
  fireEvent.click(screen.getByRole("radio", { name: "本地" }));
  view.rerender(element("local"));
  assert.equal(screen.queryByRole("textbox"), null);
  fireEvent.click(screen.getByRole("radio", { name: "远程 Server" }));
  view.rerender(element("remote"));
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "https://server.example/game" } });
  assert.deepEqual(modes, ["local", "remote"]);
  assert.deepEqual(addresses, ["https://server.example/game"]);
  assert.equal(start.mock.calls.length, 0);
  const form = screen.getByRole("button", { name: "启动游戏" }).closest("form");
  assert.ok(form);
  assert.equal(fireEvent.submit(form), false);
  assert.equal(start.mock.calls.length, 1);
});

function mountLocalMenu(remove = vi.fn(async () => {})) {
  let shell: AppRootShellProps | undefined;
  const archive = { has: async () => true, remove };
  const setupSchemaClient = {
    async fetchSchema() {
      return { schema_version: 1, title: "新游戏设置", description: "", groups: [] };
    },
    async resolveSetup(baseSetup: AppRootShellProps["sessionSetup"]) {
      return baseSetup;
    },
  };
  render(createElement(AppRoot, {
    startup: { selectTarget: () => ({ kind: "wasm" as const }), archive, setupSchemaClient },
    createCredentialStore: () => assert.fail("本地启动不需要凭据"),
    renderShell(props) { shell = props; return createElement("div", null, "已进入游戏"); },
  }));
  return { remove, current: () => shell };
}

test("已有日终档时先选择，继续才读档，返回后新局跳过旧档且不立即删除", async () => {
  const menu = mountLocalMenu();
  const resume = await screen.findByRole("button", { name: "继续游戏" });
  assert.equal(menu.current(), undefined);
  fireEvent.click(resume);
  const shell = menu.current()!;
  const read = vi.fn(async () => null);
  await shell.initialSaveSourceRef.current.read(read);
  assert.equal(read.mock.calls.length, 1);
  await act(() => shell.onSelectHost(async () => {}));
  fireEvent.click(await screen.findByRole("button", { name: "开始新游戏" }));
  screen.getByText(/首次日终保存成功后/);
  await screen.findByRole("region", { name: "新游戏设置" });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "确认新开局" }));
    await Promise.resolve();
  });
  assert.equal(await menu.current()!.initialSaveSourceRef.current.read(read), null);
  assert.equal(read.mock.calls.length, 1);
  assert.equal(menu.remove.mock.calls.length, 0);
});

test("删除存档可取消，确认成功才进入空档菜单", async () => {
  const menu = mountLocalMenu();
  fireEvent.click(await screen.findByRole("button", { name: "删除存档" }));
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  assert.equal(menu.remove.mock.calls.length, 0);
  fireEvent.click(screen.getByRole("button", { name: "删除存档" }));
  fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
  await screen.findByText(/暂无日终存档/);
  assert.equal(menu.remove.mock.calls.length, 1);
  assert.equal(menu.current(), undefined);
  assert.equal(screen.queryByRole("button", { name: "继续游戏" }), null);
});

test("删除失败保留继续入口并显示原始原因", async () => {
  mountLocalMenu(vi.fn(async () => { throw new Error("存储被占用"); }));
  fireEvent.click(await screen.findByRole("button", { name: "删除存档" }));
  fireEvent.click(screen.getByRole("button", { name: "确认删除" }));
  assert.match((await screen.findByRole("alert")).textContent!, /存储被占用/);
  screen.getByRole("button", { name: "继续游戏" });
});
