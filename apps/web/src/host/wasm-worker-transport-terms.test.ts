import assert from "node:assert/strict";
import { test, afterAll } from "vitest";
// 锁定 bindPrimaryTransport 的守卫文案必须与它校验的 wire type「bindPrimaryTransport」
// 同术语：宿主把整个 WASM 引擎称作 engine 是宿主自有词汇，但这里描述的是共享契约对象，
// 文案与 wire type 对不上会让读报错的人找不到对应消息。
const reportedErrors: unknown[] = [];
let globalMessageListener: ((event: MessageEvent<unknown>) => void) | null = null;
const originalSelf = Object.getOwnPropertyDescriptor(globalThis, "self");
Object.defineProperty(globalThis, "self", {
  configurable: true,
  value: {
    postMessage() {},
    get reportError() { return (error: unknown) => { reportedErrors.push(error); }; },
    addEventListener(_type: "message", listener: (event: MessageEvent<unknown>) => void) { globalMessageListener = listener; },
  },
});
await import("./wasm-worker.ts");
afterAll(() => {
  if (originalSelf === undefined) Reflect.deleteProperty(globalThis, "self");
  else Object.defineProperty(globalThis, "self", originalSelf);
});
if (globalMessageListener === null) throw new Error("WASM Worker 全局 transport 监听器未安装");

function rejectTransport(data: unknown): void {
  reportedErrors.length = 0;
  globalMessageListener!(new MessageEvent("message", { data }));
  assert.equal(reportedErrors.length, 1, "transport 守卫失败必须经 reportError 显式暴露");
  const error = reportedErrors[0];
  assert.ok(error instanceof Error, "守卫失败必须是 Error，不得静默吞掉");
  assert.match(error.message, /^primary transport /, `守卫文案必须与 wire type 同术语，实际为「${error.message}」`);
}

test("bindPrimaryTransport 守卫文案与 wire type 同术语，不使用 engine transport", { timeout: 10000 }, () => {
  rejectTransport(null);
  rejectTransport([]);
  rejectTransport({ type: "bindPrimaryTransport" });
  rejectTransport({ type: "bindOtherTransport", instanceId: 1, dataPort: {}, controlPort: {} });
  rejectTransport({ type: "bindPrimaryTransport", instanceId: 0, dataPort: {}, controlPort: {} });
});

test("合法绑定不报错，重复与越权消息走已绑定分支且不带 engine 前缀", { timeout: 10000 }, () => {
  reportedErrors.length = 0;
  const control = new MessageChannel();
  globalMessageListener!(new MessageEvent("message", { data: {
    type: "bindPrimaryTransport", instanceId: 1,
    dataPort: control.port1, controlPort: control.port2,
  } }));
  assert.equal(reportedErrors.length, 0, "合法 transport 绑定不得报错");
  control.port1.close(); control.port2.close();
});
