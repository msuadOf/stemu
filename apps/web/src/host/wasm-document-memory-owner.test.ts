import assert from "node:assert/strict";
import { test } from "vitest";
import { WasmDocumentMemoryOwner, getDocumentWasmMemoryOwner, requireAdmittedLoadArchive } from "./wasm-document-memory-owner.ts";
import type { WasmFinalRelease, WasmMemoryAdmissionTicket } from "./wasm-document-memory-owner.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { commandDayEndArchiveFixture } from "../app/command-host-test-fixture.ts";

function deferred<Value>() {
  let resolve!: (value: Value) => void, reject!: (error: unknown) => void;
  const promise = new Promise<Value>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
const verified = { kind: "verified-package" as const, wasmSha256: "a".repeat(64), glueSha256: "b".repeat(64), sourceSha256: "c".repeat(64), buildManifestSha256: "d".repeat(64), exports: ["restore_json", "facade_slot_init_for_restore_json", "restore_prepared", "clear_prepared_restore", "commit_session_replacement", "prepare_session_replacement", "fence_session_replacement", "wasm_tombstone_init_primary", "wasm_tombstone_bind_ingress", "start_wasm_reclaimer", "close_wasm_reclaimer"] };
const intent = () => ({ kind: "new" as const, setup: structuredClone(DEFAULT_SETUP), seed: "42" });
const MiB = 1024 ** 2;
function setup(globalMax: number | null = 256 * MiB) {
  const readCapacity = () => globalMax === null ? null : ({ kind: "enforced-capacity" as const, initialPages: 1024, maximumPages: globalMax / 65536, liveUpperBoundBytes: globalMax });
  const restoreCapabilities = { forArchive: () => verified };
  const owner = new WasmDocumentMemoryOwner({ readCapacity, restoreCapabilities });
  return { owner, admit: () => owner.admit(intent()).ticket, setGlobal(value: number | null) { globalMax = value; } };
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
  assert.throws(() => s.owner.admit(intent()), (error: unknown) => (error as { code: string }).code === "MEMORY_MEASUREMENT_NOT_READY");
  s.setGlobal(256 * MiB); assert.equal(s.owner.admit(intent()).kind, "admitted");
});

test("释放前禁止下一票，重复 finish 幂等", { timeout: 10000 }, async () => {
  const s = setup(), completion = deferred<WasmFinalRelease>(), ticket = s.admit();
  ticket.registerRelease(completion.promise);
  assert.throws(() => ticket.registerRelease(completion.promise), /一次/);
  const finishing = s.owner.finish(ticket);
  assert.throws(() => s.owner.admit(intent()), /上一/);
  completion.resolve(released(128 * MiB)); await finishing; await s.owner.finish(ticket);
  s.admit();
});

test("create失败无release注册或receipt拒绝，保留原始错误并锁存", { timeout: 10000 }, async () => {
  const missing = setup(), ticket = missing.admit();
  await assert.rejects(missing.owner.finish(ticket), /登记/);
  assert.throws(() => missing.owner.admit(intent()), /登记/);
  const s = setup(), failedTicket = s.admit(), cause = new Error("Memory未知，无法确认终值");
  failedTicket.registerRelease(Promise.reject(cause));
  await assert.rejects(s.owner.finish(failedTicket), (error) => error === cause);
  assert.throws(() => s.owner.admit(intent()), (error) => error === cause);
});
test("真实final超过构造上界时锁存，不能将current长度冒作下一局上界", { timeout: 10000 }, async () => {
  const s = setup(), ticket: WasmMemoryAdmissionTicket = s.admit();
  ticket.registerRelease(Promise.resolve(released(320 * MiB)));
  await assert.rejects(s.owner.finish(ticket), (error: unknown) => (error as { code: string }).code === "MEMORY_CAPACITY_BOUND_EXCEEDED");
  assert.throws(() => s.owner.admit(intent()), (error: unknown) => (error as { code: string }).code === "MEMORY_CAPACITY_BOUND_EXCEEDED");
});

test("已验证载入票只能取唯一冻结档，伪造票与不同对象被拒绝", { timeout: 10000 }, () => {
  const s = setup(); const original = commandDayEndArchiveFixture();
  const admitted = s.owner.admit({ kind: "load", archive: original });
  assert.equal(admitted.kind, "admitted");
  if (admitted.kind !== "admitted" || admitted.intent.kind !== "load") throw new Error("需要载入票");
  const archive = admitted.intent.archive;
  Object.assign(original, { seed: "999" });
  assert.notEqual(archive.seed, "999");
  assert.equal(requireAdmittedLoadArchive(admitted.ticket, archive), archive);
  assert.throws(() => requireAdmittedLoadArchive(admitted.ticket, structuredClone(archive)), /不一致/);
  assert.throws(() => requireAdmittedLoadArchive({ ...admitted.ticket }, archive), /票|ticket/);
});

test("发布包缺少消费导出或身份无效在准入时明确拒绝", { timeout: 10000 }, () => {
  for (const invalid of [
    { ...verified, exports: ["restore_json", "facade_slot_init_for_restore_json"] },
    { ...verified, wasmSha256: "坏hash" },
  ]) {
    const owner = new WasmDocumentMemoryOwner({
      readCapacity: () => ({ kind: "enforced-capacity", initialPages: 1024, maximumPages: 4096, liveUpperBoundBytes: 256 * MiB }),
      restoreCapabilities: { forArchive: () => invalid } });
    assert.throws(() => owner.admit({ kind: "load", archive: commandDayEndArchiveFixture() }), (error: unknown) => (error as { code?: string }).code === "WASM_RESTORE_TOPOLOGY_NOT_READY");
  }
});
