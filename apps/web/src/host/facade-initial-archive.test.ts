import assert from "node:assert/strict";
import { test } from "vitest";
import { createFacadeEngineInitializer } from "./facade-engine-initialize.ts";
import { currentSaveFixture } from "../save/current-save-fixture.ts";
import { HEADER_WORDS, SLOT_STRIDE, JOIN_STRIDE } from "./facade-slot-protocol.ts";

function dayEndArchive(): Record<string, unknown> {
  const raw = currentSaveFixture();
  return { ...raw, civil_clock: { ...(raw.civil_clock as Record<string, unknown>), settled_through: "2029-12-31" } };
}

type FixtureOptions = {
  readonly hasRestore?: boolean;
  readonly clear?: () => void;
  readonly ownsIncomingArchive?: boolean;
  readonly gzip?: (bytes: Uint8Array) => void;
  readonly restore?: (json: string) => void;
  readonly setup?: (setup: unknown) => void;
};
function fixture(options: FixtureOptions = {}) {
  const channel = new MessageChannel(); const calls: string[] = []; const setups: unknown[] = []; const archives: string[] = [];
  const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true });
  const layout = { baseAddr: 0, headerWords: HEADER_WORDS, slotStride: SLOT_STRIDE, joinStride: JOIN_STRIDE, capacity: 4, genBits: 29 };
  const initializer = createFacadeEngineInitializer({
    ownsIncomingArchive: options.ownsIncomingArchive,
    isolated: () => true, createMemory: () => { calls.push("allocate"); return memory; },
    environment: {
      bindFacadeThreadEnvironment() { calls.push("bind"); },
      installFacadeSlotLayout() { calls.push("install"); },
      getArenaView: () => { calls.push("arena"); return { words: new Int32Array(memory.buffer), capacity: 4, genBits: 29 }; },
    },
    load: async () => { calls.push("load"); return { module: new WebAssembly.Module(new Uint8Array([0,97,115,109,1,0,0,0])), diagnostics: false, glue: {
      wasm_tombstone_init_primary: () => ({ primary: { workerId: 0, address: 60000 }, ingress: { workerId: 0xffffffff, address: 60256 }, publisher: { workerId: 0xfffffffe, address: 60512 }, death: { address: 65004, bytes: 4 } }),
      initSync: ({ memory: shared }: { memory: WebAssembly.Memory }) => { calls.push("instantiate"); return { memory: shared, __wbindgen_thread_destroy() {} }; },
      facade_slot_init_for_setup: (setup: unknown) => { calls.push("setup-init"); setups.push(setup); options.setup?.(setup); },
      ...(options.hasRestore === false ? {} : { facade_slot_init_for_restore_json: (json: string) => { calls.push("restore-string-init"); archives.push(json); options.restore?.(json); } }),
      facade_slot_init_for_restore_gzip: options.gzip,
      clear_prepared_restore: () => options.clear?.(),
      facade_slot_layout: () => { calls.push("layout"); return layout; },
    } }; }, onFailure: (error) => { throw error; },
  });
  channel.port1.addEventListener("message", (event) => channel.port1.postMessage(event.data.type === "facadePrimaryMemory" ? { type: "facadePrimaryMemoryRegistered", allocationId: 1 } : event.data.type === "facadePrimaryDeath" ? { type: "facadePrimaryDeathRegistered", allocationId: 1 } : { type: "facadePrimaryConfigured" })); channel.port1.start();
  return { initializer, channel, calls, setups, archives, close() { initializer.dispose(); channel.port1.close(); channel.port2.close(); } };
}
test("初始档沿String ABI合同消费同一完整X，绝不调用default-new initializer", async () => {
  const f = fixture(); const archive = dayEndArchive(); const expected = structuredClone(archive);
  try {
    const pending = f.initializer.initialize({ type: "init", initialArchive: archive, controlPort: f.channel.port2 });
    archive.seed = "999";
    (((archive.civil_clock as Record<string, any>).policy.simulated_fallback.lunar_facts) as Record<string, unknown>).digest = "已修改";
    await pending;
    const configured = f.initializer.requireConfigured();
    assert.deepEqual(f.archives.map(text => JSON.parse(text)), [expected]); assert.deepEqual(configured.setup, expected.setup);
    assert.equal(configured.restoring, true); assert.equal("initialArchive" in configured, false);
    assert.deepEqual(f.calls, ["allocate", "bind", "load", "instantiate", "restore-string-init", "layout", "install", "arena"]);
    assert.deepEqual(f.setups, []);
  } finally { f.close(); }
});
test("初始档缺少String ABI时在实例化后显式拒绝，且不layout/configure或调用new initializer", async () => {
  const f = fixture({ hasRestore: false });
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), controlPort: f.channel.port2 }), (error: unknown) => {
      assert.equal((error as { code: string }).code, "WASM_RESTORE_TOPOLOGY_NOT_READY");
      assert.equal((error as { where: string }).where, "facade-engine-initialize.initial-archive"); return true;
    });
    assert.deepEqual(f.calls, ["allocate", "bind", "load", "instantiate"]); assert.deepEqual(f.setups, []); assert.deepEqual(f.archives, []);
    assert.throws(() => f.initializer.requireConfigured(), /尚未 configured/);
  } finally { f.close(); }
});
test("String ABI原样抛出JsValue错误并清理，不切换到new initializer", async () => {
  const original = "OperationError: restore topology rejected"; const f = fixture({ restore: () => { throw original; } });
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), controlPort: f.channel.port2 }), (error) => error === original);
    await assert.rejects(f.initializer.initialize({ type: "init", setup: { retry: true }, controlPort: f.channel.port2 }), /重复|dispose/);
    assert.deepEqual(f.calls, ["allocate", "bind", "load", "instantiate", "restore-string-init"]); assert.deepEqual(f.setups, []);
    assert.throws(() => f.initializer.requireConfigured(), /尚未 configured/);
  } finally { f.close(); }
});
test("String ABI结构化错误保留原字段，且不切换到new initializer", async () => {
  const original = Object.assign(new Error("prefix failed"), { code: "RESTORE_PREFIX", where: "restore_runtime_topology", context: { stocks: 3 } });
  const f = fixture({ restore: () => { throw original; } });
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), controlPort: f.channel.port2 }), (error) => {
      assert.equal(error, original); assert.equal((error as typeof original).code, "RESTORE_PREFIX");
      assert.equal((error as typeof original).where, "restore_runtime_topology"); assert.deepEqual((error as typeof original).context, { stocks: 3 }); return true;
    });
    assert.deepEqual(f.setups, []); assert.deepEqual(f.calls, ["allocate", "bind", "load", "instantiate", "restore-string-init"]);
  } finally { f.close(); }
});
test("初始档与setup并存必须在新memory分配前拒绝", async () => {
  const f = fixture();
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), setup: {}, controlPort: f.channel.port2 }), /互斥|唯一/);
    assert.deepEqual(f.calls, []); assert.deepEqual(f.setups, []);
  } finally { f.close(); }
});
test("非法初始档保留校验原因，拒绝发生于新memory分配之前", async () => {
  const f = fixture();
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: { ...dayEndArchive(), seed: "坏seed" }, controlPort: f.channel.port2 }), /seed/);
    assert.deepEqual(f.calls, []); assert.deepEqual(f.setups, []);
  } finally { f.close(); }
});
test("普通新局仍只用原setup，配置结果明确无初始档", async () => {
  const f = fixture(); const setup = { stocks: ["synthetic"] };
  try {
    await f.initializer.initialize({ type: "init", setup, controlPort: f.channel.port2 });
    const configured = f.initializer.requireConfigured();
    assert.equal(configured.restoring, false); assert.deepEqual(configured.setup, setup);
    assert.deepEqual(f.calls, ["allocate", "bind", "load", "instantiate", "setup-init", "layout", "install", "arena"]);
  } finally { f.close(); }
});
test("初始档必须是日终静点，schema合法的日内档也在memory前拒绝", async () => {
  const f = fixture();
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: currentSaveFixture(), controlPort: f.channel.port2 }), /日终/);
    assert.deepEqual(f.calls, []); assert.deepEqual(f.setups, []);
  } finally { f.close(); }
});
test("初始化完成但未消费时 dispose 会释放 Rust 预检档", { timeout: 10000 }, async () => {
  let cleared = 0;
  const f = fixture({ clear: () => { cleared += 1; } });
  try {
    await f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), controlPort: f.channel.port2 });
    f.initializer.dispose();
    assert.equal(cleared, 1);
  } finally { f.close(); }
});

test("MessagePort 已隔离的初始档使用共用日终检查且无需再次克隆", { timeout: 10000 }, async () => {
  const source = dayEndArchive();
  const channel = new MessageChannel();
  const received = new Promise<unknown>((resolve) => { channel.port2.onmessage = (event) => resolve(event.data); });
  const expected = structuredClone(source);
  channel.port1.postMessage(source);
  (((source.civil_clock as Record<string, any>).policy.simulated_fallback.lunar_facts) as Record<string, unknown>).digest = "已修改";
  const archive = await received as Record<string, unknown>;
  source.seed = "999";
  const f = fixture({ ownsIncomingArchive: true });
  const clone = globalThis.structuredClone;
  globalThis.structuredClone = (() => { throw new Error("重复克隆"); }) as typeof structuredClone;
  try {
    await f.initializer.initialize({ type: "init", initialArchive: archive, controlPort: f.channel.port2 });
    assert.equal("initialArchive" in f.initializer.requireConfigured(), false);
    assert.deepEqual(f.archives.map(text => JSON.parse(text)), [expected]);
  } finally { globalThis.structuredClone = clone; f.close(); channel.port1.close(); channel.port2.close(); }
});

test("MessagePort 初始档无效时仍在 Memory 分配前拒绝", { timeout: 10000 }, async () => {
  const f = fixture({ ownsIncomingArchive: true });
  try {
    await assert.rejects(f.initializer.initialize({ type: "init", initialArchive: { ...dayEndArchive(), seed: "坏seed" }, controlPort: f.channel.port2 }), /seed/);
    assert.deepEqual(f.calls, []);
  } finally { f.close(); }
});

test("快速槽只把原始 JSON 和开局参数交给 Worker，Rust 收到相同文本", async () => {
  const value = dayEndArchive();
  const json = JSON.stringify(value, null, 2);
  const { decodeQuickStart } = await import("../save/quick-start.ts");
  const archive = decodeQuickStart(json);
  assert.deepEqual(Object.keys(archive).sort(), ["json", "seed", "setup"]);
  assert.throws(() => decodeQuickStart(JSON.stringify(currentSaveFixture())), /日终/);
  assert.throws(() => decodeQuickStart(JSON.stringify({ ...value, seed: "错误" })), /seed/);
  let raw;
  const f = fixture({ restore: text => { raw = text; } });
  try {
    await f.initializer.initialize({ type: "init", initialArchive: archive, controlPort: f.channel.port2 });
    assert.equal(raw, json);
    assert.deepEqual(f.initializer.requireConfigured().setup, value.setup);
    assert.deepEqual(f.setups, []);
  } finally { f.close(); }
});

test("快速槽 gzip Blob 跨线程后直接解压交给 Rust，JS 不解析完整行情存档", async () => {
  const slot = dayEndArchive();
  const json = JSON.stringify(slot, null, 2);
  const compressed = await new Response(new Blob([json]).stream().pipeThrough(new CompressionStream("gzip"))).blob();
  const archive = { compressed, setup: slot.setup, seed: slot.seed };
  let raw;
  const f = fixture({ restore: text => { raw = text; } });
  const parse = JSON.parse;
  try {
    JSON.parse = (text, reviver) => { assert.notEqual(text, json); return parse(text, reviver); };
    await f.initializer.initialize({ type: "init", initialArchive: archive, controlPort: f.channel.port2 });
    assert.equal(raw, json);
    assert.deepEqual(f.initializer.requireConfigured().setup, slot.setup);
  } finally { JSON.parse = parse; f.close(); }
});

test("崩溃诊断从共享内存读取主线程 panic，释放后不保留旧实例", async () => {
  const f = fixture();
  try {
    const { memory } = await f.initializer.initialize({ type: "init", initialArchive: dayEndArchive(), controlPort: f.channel.port2 });
    assert.deepEqual(f.initializer.crashContext(), { memoryBytes: 65536, tombstone: { state: "absent" } });
    const bytes = new Uint8Array(memory.buffer, 60000, 256);
    bytes[10] = 1;
    const message = new TextEncoder().encode("engine.rs:71");
    bytes[12] = message.length;
    bytes.set(message, 16);
    Atomics.store(new Uint32Array(memory.buffer, 60000, 1), 0, 2);
    assert.deepEqual(f.initializer.crashContext().tombstone, { state: "live", kind: "panic", message: "engine.rs:71", phase: 0, truncated: false });
    f.initializer.dispose();
    assert.deepEqual(f.initializer.crashContext(), {});
  } finally { f.close(); }
});


test("压缩快速槽直接传递 gzip 字节，恢复过程不构造整档 JS 字符串", async () => {
  const slot = dayEndArchive();
  const data = new Blob([JSON.stringify(slot)]).stream().pipeThrough(new CompressionStream("gzip"));
  const compressed = await new Response(data).blob();
  let received: Uint8Array | undefined;
  const f = fixture({ gzip: bytes => { received = bytes; } });
  try {
    await f.initializer.initialize({ type: "init", initialArchive: { compressed, setup: slot.setup, seed: slot.seed }, controlPort: f.channel.port2 });
    assert.deepEqual(received, new Uint8Array(await compressed.arrayBuffer()));
    assert.deepEqual(f.archives, []);
  } finally { f.close(); }
});
