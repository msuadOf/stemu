// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { simpleBaseSetup } from "./new-game-strategy.ts";
import { RemoteLoginScreen } from "./RemoteLoginScreen.tsx";
import { createBrowserCredentialStore } from "../host/credential-storage.ts";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

function harness(seed = "18446744073709551615", setup = DEFAULT_SETUP) {
  const connected = vi.fn();
  const back = vi.fn();
  const view = render(<RemoteLoginScreen
    baseUrl="https://example.test" setup={setup} seed={seed}
    createCredentialStore={createBrowserCredentialStore}
    onConnected={connected} onBack={back}
  />);
  const button = (text: string) => view.getByRole("button", { name: new RegExp(text) }) as HTMLButtonElement;
  return {
    button, connected: connected.mock.calls, backs: () => back.mock.calls.length,
    dispose: view.unmount, text: () => view.container.textContent,
    click: (text: string) => fireEvent.click(button(text)),
    check: (text: string) => fireEvent.click(view.getByRole("checkbox", { name: new RegExp(text) })),
  };
}

const token = "a".repeat(64);
const subject = { subject_id: "subject", username: null };
const context = { session_id: "market", setup: DEFAULT_SETUP, seed: "1", resumed: false, generation: "2", member: null, can_control: true, needs_rejoin: true };
async function settle() { await act(async () => {}); }

test("Controller 无资金账户可只进入公共控制；重入按钮待本人确认", { timeout: 10000 }, async () => {
  const previous = globalThis.fetch;
  const calls: string[] = [];
  globalThis.fetch = async (input) => { calls.push(String(input)); return Response.json(String(input).endsWith("guest") ? { subject, token } : { markets: [context] }, { status: String(input).endsWith("guest") ? 201 : 200 }); };
  const ui = harness();
  try {
    await settle();
    ui.click("明确创建匿名");
    await settle();
    assert.equal(ui.button("确认重新加入并进入").disabled, true);
    ui.click("仅进入公共市场");
    assert.equal(ui.connected.length, 1);
    assert.equal(calls.length, 2);
    assert.ok(!ui.text().includes("此身份不在当前加载的日终存档中"));
  } finally { ui.dispose(); globalThis.fetch = previous; }
});

test("重复登录只发一次；返回后旧认证响应不得查询市场或连接", { timeout: 10000 }, async () => {
  const previous = globalThis.fetch;
  let resolve: (response: Response) => void = () => { throw new Error("请求未开始"); };
  const calls: string[] = [];
  globalThis.fetch = async (input) => { calls.push(String(input)); return new Promise((finish) => { resolve = finish; }); };
  const ui = harness();
  try {
    await settle();
    ui.click("明确创建匿名");
    ui.click("明确创建匿名");
    assert.equal(calls.length, 1);
    ui.click("返回启动选择");
    resolve(Response.json({ subject, token }, { status: 201 }));
    await settle();
    assert.equal(calls.length, 1);
    assert.equal(ui.connected.length, 0);
    assert.equal(ui.backs(), 1);
  } finally { ui.dispose(); globalThis.fetch = previous; }
});

test("启动自动验证记住的身份，失效 credential 显式错误且不创建 guest", { timeout: 10000 }, async () => {
  const previousFetch = globalThis.fetch;
  const previousFactory = globalThis.indexedDB;
  const { IndexedDbCredentialStore } = await import("../auth/credential-store.ts") as typeof import("../auth/credential-store.ts");
  const previousLoad = IndexedDbCredentialStore.prototype.load;
  globalThis.indexedDB = {} as IDBFactory;
  IndexedDbCredentialStore.prototype.load = async () => ({ server: "https://example.test", token, subject });
  const calls: string[] = [];
  globalThis.fetch = async (input) => { calls.push(String(input)); return new Response(token, { status: 401 }); };
  const ui = harness();
  try {
    await settle();
    assert.deepEqual(calls, ["https://example.test/api/auth/me"]);
    assert.match(ui.text(), /凭据失效/);
    assert.ok(!ui.text().includes(token));
    assert.equal(ui.connected.length, 0);
  } finally {
    ui.dispose(); globalThis.fetch = previousFetch; globalThis.indexedDB = previousFactory; IndexedDbCredentialStore.prototype.load = previousLoad;
  }
});

for (const boundary of ["markets", "join", "create"] as const) {
  test(`返回后旧 ${boundary} 响应不连接新页面`, { timeout: 10000 }, async () => {
    const previous = globalThis.fetch;
    const member = { account_id: "1", admission_funding: { external_cash: "1000000000000" } };
    const joined = { ...context, member, needs_rejoin: false };
    let resolve: (response: Response) => void = () => { throw new Error("延迟请求未开始"); };
    globalThis.fetch = async (input) => {
      const url = String(input);
      if (url.endsWith("guest")) return Response.json({ subject, token }, { status: 201 });
      if (boundary === "markets" || url.endsWith("/join") || url.endsWith("/new")) return new Promise((finish) => { resolve = finish; });
      return Response.json({ markets: boundary === "create" ? [] : [joined] });
    };
    const ui = harness();
    try {
      await settle();
      ui.click("明确创建匿名");
      await settle();
      if (boundary === "join") ui.click("进入已有账户");
      if (boundary === "create") { ui.check("确认创建共享市场"); ui.click("创建共享市场"); }
      ui.click("返回启动选择");
      resolve(Response.json(boundary === "markets" ? { markets: [joined] } : joined));
      await settle();
      assert.equal(ui.connected.length, 0);
    } finally { ui.dispose(); globalThis.fetch = previous; }
  });
}

test("远程新市场直接使用展示 seed 与配置，不再抽熵；非法 seed 不发创建请求", { timeout: 10000 }, async () => {
  const previousFetch = globalThis.fetch;
  const previousEntropy = globalThis.crypto.getRandomValues;
  const creations: { seed: string; setup: unknown }[] = [];
  globalThis.crypto.getRandomValues = () => { throw new Error("新市场不能在创建时抽第二个 seed"); };
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith("guest")) return Response.json({ subject, token }, { status: 201 });
    if (url.endsWith("/new")) {
      const request = JSON.parse(String(init!.body)); creations.push(request);
      return Response.json({ ...context, setup: request.setup, seed: request.seed, member: { account_id: "1", admission_funding: { external_cash: "1000000000000" } }, needs_rejoin: false });
    }
    return Response.json({ markets: [] });
  };
  try {
    for (const seed of ["18446744073709551615", "01"]) {
      const ui = harness(seed);
      try {
        await settle(); ui.click("明确创建匿名");
        await settle(); ui.check("确认创建共享市场"); ui.click("创建共享市场");
        await settle();
        if (seed === "01") { assert.equal(ui.connected.length, 0); assert.match(ui.text(), /seed 必须/); }
        else assert.equal(ui.connected.length, 1, ui.text());
      } finally { ui.dispose(); }
    }
    assert.deepEqual(creations, [{ setup: DEFAULT_SETUP, seed: "18446744073709551615" }]);
  } finally { globalThis.fetch = previousFetch; globalThis.crypto.getRandomValues = previousEntropy; }
});

for (const action of ["login", "register"] as const) {
  test(`明确选择 ${action} 才认证，退出撤销登录，不自动创建身份或市场`, async () => {
    const routes: string[] = [];
    const user = userEvent.setup();
    vi.stubEnv("VITE_REMOTE_TOKEN", "ignored-test-token");
    const storage = vi.spyOn(Storage.prototype, "setItem");
    vi.stubGlobal("fetch", async (input: string, init: RequestInit) => {
      const path = new URL(input).pathname;
      routes.push(path);
      if (path === "/api/markets") return Response.json({ markets: [] });
      if (path === "/api/auth/logout") return new Response(null, { status: 204 });
      assert.deepEqual(JSON.parse(String(init.body)), { username: "tester", password: "example-password" });
      return Response.json({ token, subject: { ...subject, username: "tester" } }, { status: action === "login" ? 200 : 201 });
    });
    const ui = harness();
    try {
      await settle();
      assert.deepEqual(routes, []);
      assert.match(ui.text(), /无法恢复/);
      assert.equal(screen.getByRole<HTMLInputElement>("checkbox", { name: "记住登录" }).checked, false);
      await user.type(screen.getByLabelText("用户名"), "tester");
      await user.type(screen.getByLabelText("密码"), "example-password");
      await user.click(screen.getByRole("button", { name: action === "login" ? "登录" : "注册并登录" }));
      assert.match(ui.text(), /无需邀请码/);
      assert.match(ui.text(), /整个共享市场/);
      assert.equal(ui.button("创建共享市场").disabled, true);
      await user.click(ui.button("退出当前登录"));
      assert.deepEqual(routes, [`/api/auth/${action}`, "/api/markets", "/api/auth/logout"]);
      assert.equal(ui.connected.length, 0);
      assert.equal(storage.mock.calls.length, 0);
      assert.ok(screen.getByLabelText("用户名"));
    } finally { storage.mockRestore(); }
  });
}

test("创建共享市场时核对 Server 最终返回的策略，禁止 Simple 被替换成 Real", async () => {
  const simple = simpleBaseSetup(DEFAULT_SETUP);
  for (const returned of [simple, DEFAULT_SETUP]) {
    const requests: unknown[] = [];
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("guest")) return Response.json({ subject, token }, { status: 201 });
      if (url.endsWith("/new")) {
        requests.push(JSON.parse(String(init?.body)).setup);
        return Response.json({ ...context, setup: returned, needs_rejoin: false,
          member: { account_id: "1", admission_funding: { external_cash: "1000000000000" } } });
      }
      return Response.json({ markets: [] });
    });
    const ui = harness("1", simple);
    await settle();
    ui.click("明确创建匿名");
    await settle();
    ui.check("确认创建共享市场");
    ui.click("创建共享市场");
    await settle();
    assert.deepEqual(requests, [simple]);
    assert.equal(ui.connected.length, returned === simple ? 1 : 0, ui.text());
    if (returned !== simple) {
      assert.match(ui.text(), /Simple.*刷新市场列表/);
      assert.ok(screen.queryByRole("button", { name: "创建共享市场" }) === null);
    }
    ui.dispose();
  }
});
