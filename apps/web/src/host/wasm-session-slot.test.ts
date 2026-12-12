import assert from "node:assert/strict";
import { test } from "vitest";
import { WasmSessionSlot } from "./wasm-session-slot.ts";

async function fixture() {
  const calls: string[] = [];
  let candidate = 7;
  let failure: "create" | "snapshot" | "drop" | "prepare" | null = null;
  const bindings = {
    create_session: (_setup: unknown, seed: bigint) => { calls.push(`create:${seed}`); if (failure === "create") throw new Error("create failed"); return candidate; },
    fence_session_replacement: (previous: number, candidate: number, generation: bigint) => { calls.push(`fence:${previous}:${candidate}:${generation}`); },
    prepare_session_replacement: (_previous: number, _candidate: number, _generation: bigint) => {},
    commit_session_replacement: (_previous: number, _candidate: number, generation: bigint) => generation + 1n,
    restore_json: (encoded: string) => { calls.push(`restore:${encoded}`); return candidate; },
    snapshot: (handle: number) => { calls.push(`snapshot:${handle}`); if (failure === "snapshot") throw new Error("snapshot failed"); return { handle }; },
    drop_session: (handle: number) => { calls.push(`drop:${handle}`); if (failure === "drop") throw new Error("drop failed"); },
    prepare_public_baseline: (handle: number) => { calls.push(`prepare:${handle}`); if (failure === "prepare") throw new Error("prepare failed"); },
  };
  const slot = new WasmSessionSlot(() => bindings);
  const hooks = {
    wasRunning: true,
    stop: () => { calls.push("stop"); },
    restart: () => { calls.push("restart"); },
  };
  return { slot, bindings, calls, hooks, candidate: (next: number) => { candidate = next; }, fail: (next: typeof failure) => { failure = next; } };
}

test("WasmSessionSlot 维持未就绪、generation 校验并显式拒绝重复 create", { timeout: 10000 }, async () => {
  const f = await fixture();
  assert.equal(f.slot.readGeneration(), 0);
  assert.throws(() => f.slot.requireHandle(), /会话尚未就绪/);
  assert.throws(() => f.slot.requireGeneration(1), /已过期会话/);
  f.slot.create({}, 1n);
  assert.deepEqual(f.slot.requireHandle(), [7, f.bindings]);
  assert.equal(f.slot.requireGeneration(1), 1);
  f.candidate(9);
  assert.throws(() => f.slot.create({}, 2n), /只能初始化一次/);
  assert.equal(f.slot.readGeneration(), 1);
  assert.equal(f.slot.requireHandle()[0], 7);
  assert.deepEqual(f.calls, ["create:1"]);
});

test("WasmSessionSlot 首次 create FFI 失败后保持不可复用", { timeout: 10000 }, async () => {
  const f = await fixture();
  f.fail("create");
  assert.throws(() => f.slot.create({}, 1n), /create failed/);
  f.fail(null);
  assert.throws(() => f.slot.create({}, 2n), /只能初始化一次/);
  assert.deepEqual(f.calls, ["create:1"]);
  assert.throws(() => f.slot.requireHandle(), /会话尚未就绪/);
  assert.equal(f.slot.readGeneration(), 0);
});

test("WasmSessionSlot restoreInitial 安装的会话不允许被 create 覆盖", { timeout: 10000 }, () => {
  const calls: string[] = [];
  const slot = new WasmSessionSlot(() => ({
    create_session() { calls.push("create"); return 9; },
    restore_json() { throw new Error("不可重复解码"); },
    restore_prepared() { calls.push("restore"); return 7; },
    snapshot: () => ({}),
    drop_session() { calls.push("drop"); },
  }));
  slot.restoreInitial();
  assert.throws(() => slot.create({}, 1n), /只能初始化一次/);
  assert.deepEqual(calls, ["restore"]);
  assert.equal(slot.requireHandle()[0], 7);
  assert.equal(slot.readGeneration(), 1);
});

test("WasmSessionSlot create 的未初始化和 seed 校验保持原错误顺序", { timeout: 10000 }, async () => {
  const slot = new WasmSessionSlot(() => null);
  assert.throws(() => slot.create({}, 1), /wasm 未初始化/);
  const f = await fixture();
  assert.throws(() => f.slot.create({}, 1), /seed 必须是 bigint/);
  assert.equal(f.slot.readGeneration(), 0);
  f.slot.create({}, 1n);
  assert.deepEqual(f.calls, ["create:1"], "seed 参数错误不得消耗唯一 create 机会");
  assert.equal(f.slot.readGeneration(), 1);
});

test("WasmSessionSlot restore snapshot 失败清 candidate 并恢复运行意图", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.calls.length = 0;
  f.candidate(9);
  f.fail("snapshot");
  assert.throws(() => f.slot.restore({ saved: true }, f.hooks), /snapshot failed/);
  assert.equal(f.slot.requireHandle()[0], 7);
  assert.equal(f.slot.readGeneration(), 1);
  assert.deepEqual(f.calls, ['stop', 'restore:{"saved":true}', 'snapshot:9', 'drop:9', 'restart']);
});

test("WasmSessionSlot restore 先 snapshot、交换 authority 并推进 generation，再 drop 旧句柄", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.calls.length = 0;
  f.candidate(9);
  const restored = f.slot.restore({ saved: true }, f.hooks);
  assert.deepEqual(restored, { handle: 9 });
  assert.equal(f.slot.requireHandle()[0], 9);
  assert.equal(f.slot.readGeneration(), 2);
  assert.deepEqual(f.calls, ['stop', 'restore:{"saved":true}', 'snapshot:9', 'drop:7', 'prepare:9', 'restart']);
});

test("WasmSessionSlot restore 旧 drop 失败仍保留已提交新 handle 与新 generation", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.calls.length = 0;
  f.candidate(9);
  f.fail("drop");
  assert.throws(() => f.slot.restore({}, f.hooks), /drop failed/);
  assert.equal(f.slot.requireHandle()[0], 9);
  assert.equal(f.slot.readGeneration(), 2);
  assert.deepEqual(f.calls, ['stop', 'restore:{}', 'snapshot:9', 'drop:7']);
});

test("WasmSessionSlot restore prepare 失败保留新 handle 与新 generation", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.candidate(9);
  f.fail("prepare");
  assert.throws(() => f.slot.restore({}, { ...f.hooks, wasRunning: false }), /prepare failed/);
  assert.equal(f.slot.requireHandle()[0], 9);
  assert.equal(f.slot.readGeneration(), 2);
  assert.ok(!f.calls.includes("restart"));
});

test("WasmSessionSlot drop 失败保留句柄，成功才清空且不改变 generation", async () => {
  const f = await fixture();
  f.slot.drop();
  f.slot.create({}, 1n);
  f.fail("drop");
  assert.throws(() => f.slot.drop(), /drop failed/);
  assert.equal(f.slot.requireHandle()[0], 7);
  f.fail(null);
  f.slot.drop();
  assert.throws(() => f.slot.requireHandle(), /会话尚未就绪/);
  assert.equal(f.slot.readGeneration(), 1);
  const count = f.calls.length;
  f.slot.drop();
  assert.equal(f.calls.length, count);
});

test("WasmSessionSlot candidate 清理失败保留原 handle，仍恢复运行意图并保留双错", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.calls.length = 0;
  f.candidate(9);
  f.fail("snapshot");
  f.bindings.drop_session = (handle: number) => { f.calls.push(`drop:${handle}`); throw new Error("candidate cleanup failed"); };
  assert.throws(() => f.slot.restore({}, f.hooks), /candidate cleanup failed/);
  assert.equal(f.slot.requireHandle()[0], 7);
  assert.equal(f.slot.readGeneration(), 1);
  assert.deepEqual(f.calls, ["stop", "restore:{}", "snapshot:9", "drop:9", "restart"]);
});

test("WasmSessionSlot restore 构造失败不清未创建的 candidate，仍恢复运行意图", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.calls.length = 0;
  f.bindings.restore_json = () => { throw new Error("restore failed"); };
  assert.throws(() => f.slot.restore({}, f.hooks), /restore failed/);
  assert.equal(f.slot.requireHandle()[0], 7);
  assert.equal(f.slot.readGeneration(), 1);
  assert.deepEqual(f.calls, ["stop", "restart"]);
});

test("恢复 fence 在候选准备后才撤旧 ingress，且不冒充 generation commit", async () => {
  const f = await fixture();
  f.slot.create({}, 1n);
  f.candidate(9);
  const prepared = f.slot.prepareRestore({});
  assert.equal(f.calls.some(call => call.startsWith("fence:")), false);
  f.slot.fencePreparedRestore(prepared);
  assert.ok(f.calls.includes("fence:7:9:1"));
  assert.equal(f.slot.readGeneration(), 1);
  assert.equal(f.slot.requireHandle()[0], 7);
  assert.throws(() => f.slot.fencePreparedRestore(prepared), /已经封口/);
});
