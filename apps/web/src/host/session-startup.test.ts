// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test, vi } from "vitest";
import { createSessionHost, createSessionStartup } from "./session-startup.ts";
import { readDesktopStartupSave } from "./startup-save-storage.ts";
import { QUICK_SAVE_KEY } from "../save/save-storage-keys.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { commandHostFixture } from "../app/command-host-test-fixture.ts";

const { desktop, remote, worker } = vi.hoisted(() => ({
  desktop: vi.fn(), remote: vi.fn(), worker: vi.fn(),
}));
vi.mock("./tauri-host.ts", () => ({ createTauriHost: desktop }));
vi.mock("./remote-host.ts", () => ({ attachRemoteHost: remote }));
vi.mock("./worker-host.ts", () => ({ createWorkerHost: worker }));
afterEach(() => vi.resetAllMocks());

test("只有桌面启动读取桌面快速槽，并将原始 seed 交给 Tauri", async () => {
  const { startupArchiveReader } = createSessionStartup(false);
  assert.equal(startupArchiveReader({ kind: "tauri" }), readDesktopStartupSave);
  assert.equal(startupArchiveReader({ kind: "wasm" }), undefined);
  assert.equal(startupArchiveReader({ kind: "remote", baseUrl: "http://localhost" }), undefined);
  const host = commandHostFixture();
  desktop.mockResolvedValue(host);
  const seed = 9007199254740993n;
  assert.equal(await createSessionHost(DEFAULT_SETUP, seed, { kind: "tauri" }, false, vi.fn(), null), host);
  assert.deepEqual(desktop.mock.calls, [[DEFAULT_SETUP, seed]]);
  assert.equal(worker.mock.calls.length + remote.mock.calls.length, 0);
});

test("共享市场必须登录，连接时使用选定地址、票据和服务端上下文", async () => {
  const target = { kind: "remote" as const, baseUrl: "https://game.example/market" };
  const context = { session_id: "existing", setup: DEFAULT_SETUP, seed: "99", resumed: true,
    generation: "3", member: null, needs_rejoin: true, can_control: false };
  const host = commandHostFixture();
  remote.mockResolvedValue(host);
  assert.throws(() => createSessionHost(DEFAULT_SETUP, 1n, target, false, vi.fn(), null), /尚未登录/);
  const market = { context, token: "fixture", created: false };
  assert.equal(await createSessionHost(DEFAULT_SETUP, 1n, { ...target, market }, false, vi.fn(), null), host);
  assert.deepEqual(remote.mock.calls, [[target.baseUrl, market.token, context]]);
  assert.equal(worker.mock.calls.length + desktop.mock.calls.length, 0);
});

for (const controlled of [false, true]) {
  test(`WASM 仅在受控验收开启单步，受控模式为 ${controlled}`, async () => {
    const host = commandHostFixture();
    worker.mockResolvedValue(host);
    const failure = vi.fn();
    const progress = vi.fn();
    assert.equal(await createSessionHost(DEFAULT_SETUP, 2n, { kind: "wasm" }, controlled, failure, null, undefined, progress), host);
    assert.equal(worker.mock.calls.length, 1);
    const [setup, seed, options] = worker.mock.calls[0];
    assert.equal(setup, DEFAULT_SETUP);
    assert.equal(seed, 2n);
    assert.equal(options.enableE2EStepping, controlled);
    assert.equal(options.onSpawnFailure, failure);
    assert.equal(options.onInitializationProgress, progress);
    assert.equal("threadCount" in options, false);
    assert.equal(desktop.mock.calls.length + remote.mock.calls.length, 0);
  });
}

test("启动菜单检查旧快速槽时保持原值，显式删除后才移除", async () => {
  vi.stubGlobal("indexedDB", { databases: async () => [] });
  try {
    const { archive } = createSessionStartup(false);
    window.localStorage.setItem(QUICK_SAVE_KEY, "旧档已损坏");
    assert.equal(await archive.has(), true);
    assert.equal(window.localStorage.getItem(QUICK_SAVE_KEY), "旧档已损坏");
    await archive.remove();
    assert.equal(await archive.has(), false);
  } finally {
    window.localStorage.removeItem(QUICK_SAVE_KEY);
    vi.unstubAllGlobals();
  }
});
