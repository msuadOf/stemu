import assert from "node:assert/strict";
import { test, vi, afterEach } from "vitest";
import * as requests from "./worker-request.ts";
import type { WorkerRequestPort } from "./worker-request.ts";

class Port implements WorkerRequestPort {
  readonly listeners = new Set<(event: MessageEvent) => void>();
  readonly sent: unknown[] = [];
  addEventListener(_type: "message", listener: (event: MessageEvent) => void) { this.listeners.add(listener); }
  removeEventListener(_type: "message", listener: (event: MessageEvent) => void) { this.listeners.delete(listener); }
  postMessage(message: unknown) { this.sent.push(message); }
  emit(data: unknown) { for (const listener of this.listeners) listener({ data } as MessageEvent); }
}

test("WorkerRequestScope 普通并发查询分配连续 ID，逆序完成只清理对应资源", async () => {
  assert.equal(typeof requests.WorkerRequestScope, "function", "请求资源应由 WorkerRequestScope 统一拥有");
  const port = new Port();
  const scope = new requests.WorkerRequestScope(port);
  const firstId = scope.nextRequestId();
  const first = scope.request({ type: "speedMetrics", requestId: firstId, generation: 1 }, "speedMetrics");
  const secondId = scope.nextRequestId();
  const second = scope.request({ type: "civilDate", requestId: secondId, generation: 2 }, "civilDate");
  assert.deepEqual([firstId, secondId], [1, 2]);
  assert.equal(scope.pendingCount(), 2);
  port.emit({ type: "speedMetrics", requestId: firstId, generation: 2 });
  assert.equal(scope.pendingCount(), 2);
  port.emit({ type: "civilDate", requestId: secondId, generation: 2, date: "2030-01-02" });
  assert.equal((await second).date, "2030-01-02");
  assert.equal(scope.pendingCount(), 1);
  assert.equal(port.listeners.size, 1);
  port.emit({ type: "speedMetrics", requestId: firstId, generation: 1, metrics: { running: false } });
  assert.deepEqual((await first).metrics, { running: false });
  port.emit({ type: "speedMetrics", requestId: firstId, generation: 1, metrics: { running: true } });
  assert.equal(scope.pendingCount(), 0);
  assert.equal(port.listeners.size, 0);
  assert.equal(scope.nextRequestId(), 3);
});

test("WorkerRequestScope 的 operationError 与 timeout 回收 listener 和登记", async () => {
  assert.equal(typeof requests.WorkerRequestScope, "function", "请求资源应由 WorkerRequestScope 统一拥有");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const port = new Port();
  const scope = new requests.WorkerRequestScope(port);
  const failed = scope.request({ type: "restore", requestId: scope.nextRequestId(), generation: 1 }, "restored", 20);
  const failedAssertion = assert.rejects(failed, /存档校验失败/);
  port.emit({ type: "operationError", requestId: 1, generation: 1, message: "存档校验失败" });
  await failedAssertion;
  const timedOut = scope.request({ type: "save", requestId: scope.nextRequestId(), generation: 1 }, "saved", 20);
  const timeoutAssertion = assert.rejects(timedOut, /Worker save 操作超时（20ms）/);
  vi.advanceTimersByTime(20);
  await timeoutAssertion;
  assert.equal(scope.pendingCount(), 0);
  assert.equal(port.listeners.size, 0);
});

test("WorkerRequestScope postMessage 同步抛错立即释放资源，晚到 timeout 不影响后续请求", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const sendFailure = new Error("postMessage 失败");
  class ThrowingPort extends Port {
    failing = true;
    postMessage(message: unknown) {
      if (this.failing) throw sendFailure;
      super.postMessage(message);
    }
  }
  const port = new ThrowingPort();
  const scope = new requests.WorkerRequestScope(port);
  await assert.rejects(scope.request({ type: "save", requestId: scope.nextRequestId(), generation: 1 }, "saved", 20), (error) => error === sendFailure);
  assert.equal(scope.pendingCount(), 0);
  assert.equal(port.listeners.size, 0);
  port.failing = false;
  const retryId = scope.nextRequestId();
  const retry = scope.request({ type: "save", requestId: retryId, generation: 1 }, "saved", 40);
  vi.advanceTimersByTime(20);
  assert.equal(scope.pendingCount(), 1);
  assert.equal(port.listeners.size, 1);
  port.emit({ type: "saved", requestId: retryId, generation: 1, slot: "retried" });
  assert.equal((await retry).slot, "retried");
  assert.equal(scope.pendingCount(), 0);
  assert.equal(port.listeners.size, 0);
});

afterEach(() => { vi.useRealTimers(); });

test("archiveFence 等待真实写入，换代时取消并回收监听器", async () => {
  vi.useFakeTimers();
  const port = new Port();
  const scope = new requests.WorkerRequestScope(port);
  const pending = scope.request({ type: "archiveFence", generation: 1, requestId: scope.nextRequestId() }, "archiveFenced")
    .then(() => "已确认", error => String(error));
  await vi.advanceTimersByTimeAsync(61_000);
  assert.equal(scope.pendingCount(), 1);
  scope.cancelGeneration(1, new Error("已换代"));
  assert.match(await pending, /已换代/);
  assert.equal(port.listeners.size, 0);
});

test("首拍繁忙时改倍速只报告延迟，迟到的回执、真实错误和换代分别结束等待", async () => {
  vi.useFakeTimers();
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  try {
    const port = new Port();
    const scope = new requests.WorkerRequestScope(port);
    const change = () => scope.request({ type: "setSpeed", requestId: scope.nextRequestId(), generation: 1, speed: Infinity }, "speedSet");
    const pending = change().then(reply => reply.type, error => String(error));
    await vi.advanceTimersByTimeAsync(15_000);
    assert.equal(scope.pendingCount(), 1);
    assert.match(String(warn.mock.calls[0]), /setSpeed/);
    port.emit({ type: "speedSet", requestId: 1, generation: 1 });
    assert.equal(await pending, "speedSet");
    const rejected = assert.rejects(change(), /市场已停止/);
    port.emit({ type: "operationError", requestId: 2, generation: 1, message: "市场已停止" });
    await rejected;
    const cancelled = assert.rejects(change(), /已换代/);
    scope.cancelGeneration(1, new Error("已换代"));
    await cancelled;
    assert.equal(scope.pendingCount(), 0);
    assert.equal(port.listeners.size, 0);
    assert.equal(vi.getTimerCount(), 0);
  } finally {
    warn.mockRestore();
  }
});
