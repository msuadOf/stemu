import assert from "node:assert/strict";
import { test } from "vitest";
import { WasmDocumentMemoryOwner, getDocumentWasmMemoryOwner } from "./wasm-document-memory-owner.ts";
import type { WasmFinalRelease, WasmMemoryAdmissionTicket } from "./wasm-document-memory-owner.ts";

function deferred<Value>() {
  let resolve!: (value: Value) => void, reject!: (error: unknown) => void;
  const promise = new Promise<Value>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
const MiB = 1024 ** 2;
function setup(globalMax: number | null = 256 * MiB) {
  const readCapacity = () => globalMax === null ? null : ({ kind: "enforced-capacity" as const, initialPages: 1024, maximumPages: globalMax / 65536, liveUpperBoundBytes: globalMax });
  const owner = new WasmDocumentMemoryOwner({ readCapacity });
  return { owner, admit: () => owner.admit(), setGlobal(value: number | null) { globalMax = value; } };
}
function released(finalBytes: number): WasmFinalRelease {
  return { kind: "released", finalBytes, growthStopped: true, referencesDropped: true };
}

test("同一个 document 只拥有一个 owner", () => {
  const s = setup(), documentKey = {};
  assert.equal(getDocumentWasmMemoryOwner(documentKey, () => s.owner), s.owner);
  assert.equal(getDocumentWasmMemoryOwner(documentKey, () => { throw new Error("禁止第二owner"); }), s.owner);
});

test("未知构造上界不分配，可信capacity后到可重试", { timeout: 10000 }, () => {
  const s = setup(null);
  assert.throws(() => s.owner.admit(), (error: unknown) => (error as { code: string }).code === "MEMORY_MEASUREMENT_NOT_READY");
  s.setGlobal(256 * MiB); assert.doesNotThrow(() => s.owner.admit());
});

test("释放前禁止下一票，重复 finish 幂等", { timeout: 10000 }, async () => {
  const s = setup(), completion = deferred<WasmFinalRelease>(), ticket = s.admit();
  ticket.registerRelease(completion.promise);
  assert.throws(() => ticket.registerRelease(completion.promise), /一次/);
  const finishing = s.owner.finish(ticket);
  assert.throws(() => s.owner.admit(), /上一/);
  completion.resolve(released(128 * MiB)); await finishing; await s.owner.finish(ticket);
  s.admit();
});

test("create失败无release注册或receipt拒绝，保留原始错误并锁存", { timeout: 10000 }, async () => {
  const missing = setup(), ticket = missing.admit();
  await assert.rejects(missing.owner.finish(ticket), /登记/);
  assert.throws(() => missing.owner.admit(), /登记/);
  const s = setup(), failedTicket = s.admit(), cause = new Error("Memory未知，无法确认终值");
  failedTicket.registerRelease(Promise.reject(cause));
  await assert.rejects(s.owner.finish(failedTicket), (error) => error === cause);
  assert.throws(() => s.owner.admit(), (error) => error === cause);
});
test("真实final超过构造上界时锁存，不能将current长度冒作下一局上界", { timeout: 10000 }, async () => {
  const s = setup(), ticket: WasmMemoryAdmissionTicket = s.admit();
  ticket.registerRelease(Promise.resolve(released(320 * MiB)));
  await assert.rejects(s.owner.finish(ticket), (error: unknown) => (error as { code: string }).code === "MEMORY_CAPACITY_BOUND_EXCEEDED");
  assert.throws(() => s.owner.admit(), (error: unknown) => (error as { code: string }).code === "MEMORY_CAPACITY_BOUND_EXCEEDED");
});
