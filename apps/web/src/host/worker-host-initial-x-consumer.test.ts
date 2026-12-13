import { WASM_SHUTDOWN_BUDGET_MS } from "./wasm-shutdown-budget.ts";
import assert from "node:assert/strict";
import { test } from "vitest";
import { fixture, drain } from "./worker-host-w1.test-support.ts";
import { commandDayEndArchiveFixture } from "../app/command-host-test-fixture.ts";
import { WasmDocumentMemoryOwner } from "./wasm-document-memory-owner.ts";
const MiB = 1024 ** 2;

test("直接传入日终存档，ready 后仅 restoreInitial", { timeout: 10000 }, async () => {
  const f = fixture();
  const owner = new WasmDocumentMemoryOwner({
    readCapacity: () => ({ kind: "enforced-capacity", initialPages: 1024, maximumPages: 4096, liveUpperBoundBytes: 256 * MiB }),
  });
  const archive = commandDayEndArchiveFixture();
  const ticket = owner.admit();
  try {
    f.launch({ onSpawnFailure() {}, initialArchive: archive, memoryAdmissionTicket: ticket });
    await drain();
    assert.equal(f.workers.length, 1, "读档必须启动 Worker");
    const init = f.workers[0].sent.find((message) => message.type === "init");
    assert.ok(init);
    assert.equal(Object.hasOwn(init, "setup"), false); assert.deepEqual(init.initialArchive, archive); assert.equal(Object.hasOwn(init, "restoreCapability"), false);
    assert.deepEqual(f.workers[0].sent.find((message) => message.type === "restoreInitial"), { type: "restoreInitial" });
    assert.equal(f.workers[0].sent.some((message) => message.type === "create" || message.type === "restore"), false);
    f.workers[0].error(new Error("只验证启动传输，缺少真实 quiescence")); await drain();
    f.clock.advance(WASM_SHUTDOWN_BUDGET_MS + 1); await drain();
    await assert.rejects(owner.finish(ticket), /quiescence|停止 grow/);
  } finally { await f.cleanup(); }
});

for (const contradictory of [false, true]) {
  test(`主侧 pre-Memory 未分配证明 ${contradictory ? "与 early Memory 矛盾必须锁票" : "有实际关闭阶段才可结 not-allocated"}`, { timeout: 10000 }, async () => {
    const f = fixture(contradictory ? { initAfterMemoryFailure: "矛盾 fixture", claimUnallocatedAfterMemory: true } : { initBeforeMemoryFailure: "真实 pre-Memory fixture" });
    let release!: Promise<unknown>;
    try {
      const creating = f.launch({ onSpawnFailure() {}, memoryAdmissionTicket: { registerRelease(value: Promise<unknown>) { release = value; } } });
      const settled = contradictory ? assert.rejects(release, /quiescence|停止 grow/) : release.then((result) => { assert.deepEqual(result, { kind: "not-allocated" }); });
      await assert.rejects(creating); await settled;
      assert.equal(f.workers[0].terminations, 1);
    } finally { await f.cleanup(); }
  });
}

test("初始化进度回调抛错时仍结束 admission release", { timeout: 10000 }, async () => {
  const f = fixture(); let release!: Promise<unknown>;
  try {
    const result = f.launch({ onSpawnFailure() {}, onInitializationProgress() { throw new Error("进度回调故障"); },
      memoryAdmissionTicket: { registerRelease(value: Promise<unknown>) { release = value; } } });
    const releaseFailure = assert.rejects(release, /quiescence|停止 grow|unknown/);
    await assert.rejects(result, /进度回调故障/);
    await drain(); f.clock.advance(WASM_SHUTDOWN_BUDGET_MS + 1); await drain();
    await releaseFailure;
  } finally { await f.cleanup(); }
});

test("网页引擎准备完成前不发送 init，读档复用编译结果", async () => {
  const f = fixture();
  try {
    const module = new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0]));
    let finish!: (module: WebAssembly.Module) => void;
    const pageModule = new Promise<WebAssembly.Module>(resolve => { finish = resolve; });
    const progress: string[] = [];
    f.launch({ onSpawnFailure() {}, initialArchive: commandDayEndArchiveFixture(), pageModule,
      onInitializationProgress: (text: string) => progress.push(text) });
    await drain();
    assert.equal(f.workers.length, 0, "WASM 未就绪时无需启动 Worker");
    finish(module);
    await drain();
    const init = f.workers[0].sent.filter(message => message.type === "init");
    assert.equal(init.length, 1);
    assert.ok(init[0].pageModule instanceof WebAssembly.Module);
    assert.equal(progress.at(-1), "正在恢复日终存档");
  } finally { await f.cleanup(); }
});

test("下载失败不会启动 Worker，也不会误报共享内存释放失败", async () => {
  const f = fixture();
  try {
    let release!: Promise<unknown>;
    const result = f.launch({ onSpawnFailure() {}, pageModule: Promise.reject(new Error("HTTP 404")),
      memoryAdmissionTicket: { registerRelease(value: Promise<unknown>) { release = value; } } });
    await assert.rejects(result, /WASM_MODULE_LOAD.*HTTP 404/);
    assert.equal(f.workers.length, 0);
    assert.deepEqual(await release, { kind: "not-allocated" });
  } finally { await f.cleanup(); }
});
