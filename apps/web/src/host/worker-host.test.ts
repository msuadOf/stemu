import { WASM_SHUTDOWN_BUDGET_MS } from "./wasm-shutdown-budget.ts";
import { defaultCatalogFixture, catalogWorkerFixture } from "./catalog-test-fixture.ts";
import assert from "node:assert/strict";
import { test, vi, afterEach } from "vitest";
import { bootstrapLegacy, createLegacyHost, drainLegacyPorts, LegacyWorker } from "./worker-host-legacy.test-support.ts";
import { parseProtocolSnapshot } from "./protocol/index.ts";
import { assertWorkerE2EStepAllowed, createWorkerHost, parseWorkerFailure, readWorkerPlayerWorkingOrders, readWorkerStockHistory, readWorkerSpeedMetrics, refreshWorkerBaseline, requestWorkerIndicators, restoreWorkerSlot, stepWorkerOnce, workerPausePreferenceRequest } from "./worker-host.ts";
import { WorkerRequestScope, type WorkerRequestPort } from "./worker-request.ts";
import { ProtocolCoordinator } from "./protocol-coordinator.ts";
import { frame, snapshot as protocolSnapshot, tickBatch, market, dailyCandle, mirrorOrigin } from "./protocol-test-fixtures.ts";
import { currentSaveFixture } from "../save/current-save-fixture.ts";
import { drain as drainW1, fixture as fixtureW1 } from "./worker-host-w1.test-support.ts";


class FakeWorker implements WorkerRequestPort {
  readonly listeners = new Set<(event: MessageEvent) => void>();
  readonly sent: unknown[] = [];
  addEventListener(_type: "message", listener: (event: MessageEvent) => void): void { this.listeners.add(listener); }
  removeEventListener(_type: "message", listener: (event: MessageEvent) => void): void { this.listeners.delete(listener); }
  postMessage(message: unknown): void { this.sent.push(message); }
  emit(value: unknown): void { for (const listener of this.listeners) listener({ data: value } as MessageEvent); }
}

test("非共享 substrate 显式失败，不生成 intake、不通过 engine enqueue 静默降级", { timeout: 10000 }, async () => {
  const f = fixtureW1();
  try {
    f.launch(); await drainW1();
    f.ingress(1, 1, { shared: false }); f.baseline(); await drainW1();
    assert.equal(f.outcome.status, "rejected", "不支持共享线程时必须显式失败，不能确认未执行的命令");
    assert.equal(f.workers.length, 1, "非共享 substrate 不得 spawn intake worker");
    assert.equal(f.workers[0].sent.some((request) => request.type === "enqueue"), false);
    assert.equal(f.workers[0].terminations, 1);
  } finally { await f.cleanup(); }
});

test("Browser engine worker 忙碌时 submitIntent 由独立 intake worker 确认，dispose 同时关闭两者", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class IntakeWorker extends LegacyWorker {
    static readonly instances: IntakeWorker[] = [];
    readonly sent: Record<string, unknown>[] = [];
    terminations = 0;
    constructor() { super(); IntakeWorker.instances.push(this); }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() { this.terminations++; }
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: IntakeWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const engine = IntakeWorker.instances[0];
    await bootstrapLegacy(engine, false);
    engine.emit({ type: "ingress", generation: 1, token: 42, shared: true });
    await drainLegacyPorts();
    const intake = IntakeWorker.instances[1];
    const binding = intake.sent[0];
    assert.equal(binding.type, "bindIngress");
    intake.emit({ type: "ingressBound", requestId: binding.requestId, generation: 1 });
    await drainLegacyPorts();
    // ADR 0041: baseline wire 契约携带 civilDate，E8 改写时遗漏导致协议解析失败
    engine.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-02", generation: 1, snapshot: protocolSnapshot(0, 0) });
    host = await creating;
    const intent = { Cancel: { code: "000812", id: 7 } } as Parameters<typeof host.submitIntent>[0];
    const submitting = host.submitIntent(intent);
    await drainLegacyPorts();
    const request = intake.sent.at(-1)!;
    assert.equal(request.type, "enqueue");
    // 公共 Intent（代码串）入队前已译为 wire 数值 StockId（ADR 0041）。
    assert.deepEqual(request.intent, { Cancel: { code: 0, id: 7 } });
    assert.equal(engine.sent.some((message) => message.type === "enqueue"), false);
    intake.emit({ type: "enqueued", requestId: request.requestId, generation: 1 });
    await submitting;
    await host.dispose();
    assert.equal(engine.terminations, 1);
    assert.equal(intake.terminations, 1);
    await assert.rejects(host.submitIntent(intent), /已过期|已关闭/);
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

for (const scenario of ["consumerReject", "initializationTimeout", "staleEnqueued", "disposedEnqueued"] as const) {
  test(`Browser ingress ${scenario} 不泄漏 intake worker 或误报旧代成功`, { timeout: 10000 }, async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    class IntakeWorker extends LegacyWorker {
      static readonly instances: IntakeWorker[] = [];
      readonly sent: Record<string, unknown>[] = [];
      terminations = 0;
      constructor() { super(); IntakeWorker.instances.push(this); }
      postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
      terminate() { this.terminations++; }
      emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
    }
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: IntakeWorker });
    let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
    try {
      const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
      const engine = IntakeWorker.instances[0];
      await bootstrapLegacy(engine, false);
      engine.emit({ type: "ingress", generation: 1, token: 42, shared: true });
      await drainLegacyPorts();
      const intake = IntakeWorker.instances[1];
      if (scenario === "initializationTimeout") {
        const rejected = assert.rejects(creating, /WASM_WORKER_INIT_TIMEOUT.*启动超时.*正在等待首帧行情和交易通道/);
        intake.emit({ type: "ingressBound", requestId: intake.sent[0].requestId, generation: 1 });
        await drainLegacyPorts();
        vi.advanceTimersByTime(30_000);
        await drainLegacyPorts();
        assert.equal(engine.terminations, 0);
        assert.equal(intake.terminations, 0);
        vi.advanceTimersByTime(90_000);
        await drainLegacyPorts();
        vi.advanceTimersByTime(2_001);
        await drainLegacyPorts();
        await rejected;
        assert.equal(engine.terminations, 1);
        assert.equal(intake.terminations, 1);
        return;
      }
      intake.emit({ type: "ingressBound", requestId: intake.sent[0].requestId, generation: 1 });
      // ADR 0041: baseline wire 契约携带 civilDate，E8 改写时遗漏导致协议解析失败
      engine.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-02", generation: 1, snapshot: protocolSnapshot(0, 0) });
      host = await creating;
      const intent = { Cancel: { code: "000812", id: 7 } } as Parameters<typeof host.submitIntent>[0];
      const pending = host.submitIntent(intent);
      await Promise.resolve();
      const rejected = scenario === "consumerReject" ? null : assert.rejects(pending, /消费者拒绝|已过期/);
      if (scenario === "consumerReject") {
        let accept = true;
        const starting = host.start(() => accept);
        await drainLegacyPorts();
        engine.emit({ type: "started", generation: 1, requestId: engine.sent.at(-1)!.requestId });
        await starting;
        accept = false;
        engine.emit({ type: "protocol", generation: 1, deliveryId: 1, update: tickBatch([frame(1, 0, [0])], protocolSnapshot(1, 1)) });
      } else {
        await drainLegacyPorts();
        const request = intake.sent.at(-1)!;
        intake.emitRaw({ type: "enqueued", generation: 1, requestId: request.requestId });
        if (scenario === "disposedEnqueued") await host.dispose();
        else engine.emitRaw({ ...catalogWorkerFixture(protocolSnapshot(1, 1)), type: "baseline", civilDate: "2030-01-02", generation: 2, snapshot: protocolSnapshot(1, 1) });
      }
      if (scenario === "consumerReject") {
        await drainLegacyPorts();
        assert.equal(intake.terminations, 0, "观察者拒绝不能关闭权威入队端");
        const request = intake.sent.findLast((entry) => entry.type === "enqueue")!;
        intake.emit({ type: "enqueued", generation: 1, requestId: request.requestId });
        await pending;
      } else await rejected;
      await host.dispose();
      assert.equal(engine.terminations, 1);
      assert.equal(intake.terminations, 1);
    } finally {
      await host?.dispose();
      if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
      else Object.defineProperty(globalThis, "Worker", original);
    }
  });
}

test("Worker 股票历史请求绑定 requestId 与 generation，且不携带可指定账户", { timeout: 10000 }, async () => {
  const worker = new FakeWorker();
  const requests = new WorkerRequestScope(worker);
  const pending = readWorkerStockHistory(requests, 12, 3, "000812", defaultCatalogFixture);
  assert.deepEqual(worker.sent, [{ type: "stockHistory", requestId: 12, generation: 3, code: 0 }]);
  worker.emit({ type: "stockHistory", requestId: 12, generation: 3, data: { code: 0, daily_candles: [], active_daily_candle: null } });
  assert.deepEqual(await pending, { code: "000812", daily_candles: [], active_daily_candle: null });
  assert.equal(requests.pendingCount(), 0);
});

for (const operation of ["baseline", "refreshBaseline", "load"] as const) {
  test(`Worker ${operation} baseline 被拒绝时明确隔离受影响的通道`, { timeout: 10000 }, async () => {
    const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    class BaselineRejectingWorker extends LegacyWorker {
      static current: BaselineRejectingWorker;
      readonly sent: Record<string, unknown>[] = [];
      terminations = 0;
      constructor() { super(); BaselineRejectingWorker.current = this; }
      postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
      terminate() { this.terminations++; }
      emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
    }
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: BaselineRejectingWorker });
    let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
    try {
      const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
      const worker = BaselineRejectingWorker.current;
      await bootstrapLegacy(worker);
      worker.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot: protocolSnapshot(0, 0) });
      host = await creating;
      let accept = true;
      const failures: unknown[] = [];
      const starting = host.start(() => accept, (failure) => { failures.push(failure); });
      await drainLegacyPorts();
      worker.emit({ type: "started", generation: 1, requestId: worker.sent.at(-1)!.requestId });
      await starting;
      accept = false;
      const pendingQuery = host.civilDate!().then(() => null, (error: unknown) => error);
      if (operation === "baseline") {
        worker.emit({ ...catalogWorkerFixture(protocolSnapshot(1, 1)), type: "baseline", civilDate: "2030-01-01", generation: 2, snapshot: protocolSnapshot(1, 1) });
      } else {
        const pending = operation === "load" ? host.load(currentSaveFixture()) : host.refreshBaseline();
        const rejected = assert.rejects(pending, /消费者拒绝.*baseline/);
        await drainLegacyPorts();
        const requestId = worker.sent.at(-1)!.requestId;
        worker.emit(operation === "load"
          ? { ...catalogWorkerFixture(protocolSnapshot(1, 1)), type: "restored", civilDate: "2030-01-01", generation: 1, nextGeneration: 2, requestId, snapshot: protocolSnapshot(1, 1) }
          : { ...catalogWorkerFixture(protocolSnapshot(1, 1)), type: "refreshed", civilDate: "2030-01-01", generation: 1, requestId, snapshot: protocolSnapshot(1, 1) });
        await rejected;
      }
      await drainLegacyPorts();
      if (operation === "refreshBaseline") {
        assert.equal(worker.terminations, 0, "同代观察者拒绝切面不能终止权威");
        const query = worker.sent.findLast((item) => item.type === "civilDate")!;
        worker.emit({ type: "civilDate", generation: 1, requestId: query.requestId, date: "2030-01-01" });
        assert.equal(await pendingQuery, null, "同代观察失败不得取消在途权威查询");
      } else {
        assert.equal(worker.terminations, 1);
        assert.match(String(await pendingQuery), /消费者拒绝/);
        await assert.rejects(host.start(() => true), /已被销毁/);
      }
      assert.equal(failures.length, 1);
      assert.equal(worker.sent.filter((item) => item.type === "uiFrame").length, 0);
    } finally {
      await host?.dispose();
      if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
      else Object.defineProperty(globalThis, "Worker", original);
    }
  });
}

test("审计G53：Worker恢复必须推进generation，不能接受相同或更小代", async () => {
  for (const nextGeneration of [1, 2, 3]) {
    const worker = new FakeWorker();
    const requests = new WorkerRequestScope(worker);
    const pending = restoreWorkerSlot(requests, {}, 1, 2);
    worker.emit({ ...catalogWorkerFixture({ seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} }), type: "restored", civilDate: "2030-01-01", requestId: 1, generation: 2, nextGeneration,
      snapshot: { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} } });
    if (nextGeneration <= 2) await assert.rejects(pending, /generation.*2.*[12]|[12].*generation.*2/);
    else assert.equal((await pending).nextGeneration, 3);
    assert.equal(requests.pendingCount(), 0);
  }
});

test("审计G53：恢复代次拒绝零、负数、非安全整数和字符串", async () => {
  for (const nextGeneration of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1, "3"]) {
    const worker = new FakeWorker();
    const requests = new WorkerRequestScope(worker);
    const pending = restoreWorkerSlot(requests, {}, 1, 2);
    worker.emit({ ...catalogWorkerFixture({ seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} }), type: "restored", civilDate: "2030-01-01", requestId: 1, generation: 2, nextGeneration,
      snapshot: { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} } });
    await assert.rejects(pending, /正安全整数/);
    assert.equal(requests.pendingCount(), 0);
  }
});

test("Worker refresh 已回包但 continuation 前 dispose 不得复活 baseline", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class DisposedRefreshWorker extends LegacyWorker {
    static current: DisposedRefreshWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); DisposedRefreshWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() {}
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: DisposedRefreshWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = DisposedRefreshWorker.current;
    await bootstrapLegacy(worker);
    worker.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot: protocolSnapshot(0, 0) });
    host = await creating;
    const pending = host.refreshBaseline();
    const rejected = assert.rejects(pending, /已过期会话 generation/);
    await drainLegacyPorts();
    worker.emitRaw({ ...catalogWorkerFixture(protocolSnapshot(1, 1)), type: "refreshed", civilDate: "2030-01-01", generation: 1, requestId: worker.sent.at(-1)!.requestId, snapshot: protocolSnapshot(1, 1) });
    await host.dispose();
    await rejected;
    assert.throws(() => host!.snapshot(), /快照尚未就绪/);
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker save pins candidate generation and rejects an old saved response after baseline replacement", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class SaveWorker extends LegacyWorker {
    static current: SaveWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); SaveWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() {}
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: SaveWorker });
  try {
    const ready = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = SaveWorker.current;
    await bootstrapLegacy(worker);
    const snapshot = { seq: 42, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
    worker.emit({ type: "created", generation: 1, capabilities: { npcDecisionDiagnostics: false, indicatorCapabilities: { intradayAverage: false, macd: false, priceKdj: false, candleKdj: false }, personalTradeHistory: false } });
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    const host = await ready;
    const candidate = { seq: 42, settledDate: "2030-01-05" };
    const pending = host.save(candidate);
    await drainLegacyPorts();
    const request = worker.sent.at(-1)!;
    assert.deepEqual(request, { type: "save", requestId: 1, generation: 1, candidate });
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 2, snapshot });
    worker.emit({ type: "saved", requestId: request.requestId, generation: 1, slot: { old: true } });
    await assert.rejects(pending, /generation/);
    await host.dispose();
  } finally {
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Given a generation-correlated Worker metrics response, when read, then it validates the shared speed contract", async () => {
  const worker = new FakeWorker();
  const pending = readWorkerSpeedMetrics(new WorkerRequestScope(worker), 1, 2);
  worker.emit({ type: "speedMetrics", requestId: 1, generation: 2, metrics: {
    requested: { mode: "fixed", multiplier: 60 }, actual_multiplier: 60, sample_duration_ms: 1_000, sample_ticks: 60, running: true,
  } });
  assert.equal((await pending).actual_multiplier, 60);
});

test("Given a generation-correlated Worker order response, when read, then it preserves Money cents", async () => {
  const worker = new FakeWorker();
  const pending = readWorkerPlayerWorkingOrders(new WorkerRequestScope(worker), 5, 2, defaultCatalogFixture);
  worker.emit({ type: "playerWorkingOrders", requestId: 5, generation: 2, orders: [{
    id: 7, code: 0, side: "Buy", price: "1234", remainingQty: 200, venue: "Auction", frozen: "Cash",
  }] });
  assert.deepEqual(await pending, [{
    id: 7, code: "000812", side: "Buy", price: "1234", remainingQty: 200, venue: "Auction", frozen: "Cash",
  }]);
});

test("Given a typed WASM indicator input error, when returned through the Worker, then calculation rejects", async () => {
  const worker = new FakeWorker();
  const pending = requestWorkerIndicators(new WorkerRequestScope(worker), 6, 2, { prices: [10] });
  worker.emit({ type: "operationError", requestId: 6, generation: 2, message: "non-finite price at index 0" });
  await assert.rejects(pending, /non-finite price at index 0/);
});

test("Given an enriched Worker failure, when parsed, then cause and recovery actions survive", () => {
  assert.deepEqual(parseWorkerFailure({
    type: "failure",
    generation: 1,
    code: "STEP_FATAL",
    where: "wasm-worker.step",
    message: "broken",
    cause: { id: 4 },
    context: { tick: 8 },
    recoverable: true,
    recoveryActions: ["restore"],
  }), {
    code: "STEP_FATAL",
    where: "wasm-worker.step",
    message: "broken",
    cause: { id: 4 },
    context: { tick: 8 },
    recoverable: true,
    recoveryActions: ["restore"],
  });
});

test("Given a restore response from the old request generation, when read, then it yields the new authority before load completes", async () => {
  const worker = new FakeWorker();
  const pending = restoreWorkerSlot(new WorkerRequestScope(worker), { valid: "already-parsed" }, 2, 1);
  worker.emit({ ...catalogWorkerFixture({ seq: 4, tick: 4, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(4), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} }),
    type: "restored", civilDate: "2030-01-01",
    requestId: 2,
    generation: 1,
    nextGeneration: 2,
    snapshot: { seq: 4, tick: 4, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(4), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} },
  });
  const restored = await pending;
  assert.equal(restored.nextGeneration, 2);
  assert.equal(restored.snapshot.seq, 4);
  assert.equal(restored.snapshot.tick, 4);
  assert.equal(worker.sent.length, 1);
});

test("Given a refresh request, when the worker reads its live session, then it returns that authoritative snapshot", async () => {
  const worker = new FakeWorker();
  const restoredSnapshot = { seq: 8, tick: 8, day: 1, phase: "Continuous", mirror_origin: mirrorOrigin(8), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
  const pending = refreshWorkerBaseline(new WorkerRequestScope(worker), 12, 4);
  worker.emit({ ...catalogWorkerFixture(restoredSnapshot), type: "refreshed", civilDate: "2030-01-01", requestId: 12, generation: 4, snapshot: restoredSnapshot });
  const baseline = await pending;
  assert.deepEqual(baseline.snapshot, parseProtocolSnapshot(restoredSnapshot, "Worker refreshed.snapshot", defaultCatalogFixture));
  assert.equal(baseline.civilDate, "2030-01-01");
  assert.deepEqual(baseline.stockCatalog, []);
  assert.deepEqual(baseline.companyCatalog, []);
  assert.deepEqual(worker.sent, [{ type: "refreshBaseline", requestId: 12, generation: 4 }]);
});

test("Given local pause preferences, when sent across the Worker boundary, then the request retains both flags and generation", () => {
  assert.deepEqual(workerPausePreferenceRequest(9, 3, {
    pause_after_close: true,
    pause_before_open: false,
  }), {
    type: "setPausePreferences",
    requestId: 9,
    generation: 3,
    preferences: { pause_after_close: true, pause_before_open: false },
  });
});

test("Given a paused Worker, the correlated single-step response exposes its committed tick", async () => {
  const worker = new FakeWorker();
  const pending = stepWorkerOnce(new WorkerRequestScope(worker), 10, 3);
  worker.emit({ type: "stepped", requestId: 10, generation: 3, tick: 8 });
  assert.equal(await pending, 8);
  assert.deepEqual(worker.sent, [{ type: "stepOnce", requestId: 10, generation: 3 }]);
});

test("Given a stepped diagnostic, when read, then the callback receives workerStepNs without changing the tick", async () => {
  const worker = new FakeWorker();
  const diagnostics: number[] = [];
  const pending = stepWorkerOnce(new WorkerRequestScope(worker), 10, 3, (value) => { diagnostics.push(value); });
  worker.emit({ type: "stepped", requestId: 10, generation: 3, tick: 8, workerStepNs: 123 });
  assert.equal(await pending, 8);
  assert.deepEqual(diagnostics, [123]);
});

test("Given an old stepped response, when read, then missing workerStepNs remains compatible", async () => {
  const worker = new FakeWorker();
  let called = false;
  const pending = stepWorkerOnce(new WorkerRequestScope(worker), 10, 3, () => { called = true; });
  worker.emit({ type: "stepped", requestId: 10, generation: 3, tick: 8 });
  assert.equal(await pending, 8);
  assert.equal(called, false);
});

test("Given an invalid workerStepNs, when read, then the response is rejected before diagnostics", async () => {
  for (const workerStepNs of [-1, 1.5, NaN, Infinity, "1"]) {
    const worker = new FakeWorker();
    let called = false;
    const pending = stepWorkerOnce(new WorkerRequestScope(worker), 10, 3, () => { called = true; });
    worker.emit({ type: "stepped", requestId: 10, generation: 3, tick: 8, workerStepNs });
    await assert.rejects(pending, /workerStepNs/);
    assert.equal(called, false);
  }
});

test("Given a throwing diagnostics callback, when read, then the tick is unchanged and the failure is reported", async () => {
  const worker = new FakeWorker();
  const previous = Object.getOwnPropertyDescriptor(globalThis, "reportError");
  const reported: unknown[] = [];
  Object.defineProperty(globalThis, "reportError", { configurable: true, value: (error: unknown) => { reported.push(error); } });
  try {
    const pending = stepWorkerOnce(new WorkerRequestScope(worker), 10, 3, () => { throw new Error("diagnostic sink failed"); });
    worker.emit({ type: "stepped", requestId: 10, generation: 3, tick: 8, workerStepNs: 123 });
    assert.equal(await pending, 8);
    assert.equal(reported.length, 1);
    assert.match(String(reported[0]), /诊断回调失败/);
  } finally {
    if (previous === undefined) Reflect.deleteProperty(globalThis, "reportError");
    else Object.defineProperty(globalThis, "reportError", previous);
  }
});

test("Given production or a missing injected capability, Worker E2E stepping is rejected", () => {
  assert.throws(() => assertWorkerE2EStepAllowed(false, true), /E2E 构建/);
  assert.throws(() => assertWorkerE2EStepAllowed(true, false), /未注入/);
  assert.doesNotThrow(() => assertWorkerE2EStepAllowed(true, true));
});

test("Worker initialization sends init without pool size and reports startup failure immediately", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class StartupWorker extends LegacyWorker {
    static current: StartupWorker;
    readonly sent: unknown[] = [];
    terminated = false;
    constructor() { super(); StartupWorker.current = this; }
    postMessage(value: unknown): void { this.prepare(value as Record<string, unknown>); this.sent.push(value); }
    terminate(): void { this.terminated = true; }
    emit(value: unknown): void {
      this.dispatchEvent(Object.assign(new Event("message"), { data: value }));
    }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: StartupWorker });
  try {
    const pending = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = StartupWorker.current;
    await drainLegacyPorts();
    const init = worker.sent[0] as Record<string, unknown>;
    assert.equal(init.type, "init");
    assert.deepEqual(init.setup, {});
    assert.ok(worker.controlPort instanceof MessagePort);
    assert.equal(Object.hasOwn(init, "controlPort"), false);
    assert.equal(Object.hasOwn(init, "poolSize"), false);
    worker.emit({ type: "failure", code: "WASM_WORKER_PROTOCOL", where: "wasm-worker.init", message: "初始化失败", engineQuiescent: "initialization-failed" });
    worker.dispatchEvent(new MessageEvent("message", { data: { type: "engineLifecycle", instanceId: worker.instanceId, state: "quiescent" } }));
    await assert.rejects(pending, /WASM_WORKER_PROTOCOL @ wasm-worker\.init: 初始化失败/);
    await drainLegacyPorts();
    assert.equal(worker.terminated, true);
  } finally {
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

for (const deferPublisherPort of [false, true]) {
  test(`首次 publisher 端口在 dispose ${deferPublisherPort ? "之后" : "之前"}交付仍获得真实 quiescence`, { timeout: 10000 }, async () => {
    const f = fixtureW1({ deferPublisherPort });
    try {
      const creating = f.launch(); await drainW1();
      f.ingress(); f.baseline(); await drainW1(); f.ack(f.workers[1], 1); await drainW1();
      const host = await creating;
      const starting = assert.rejects(host.start(() => {}), /开跑前已关闭|取消/);
      const disposing = host.dispose();
      if (deferPublisherPort) f.finishPublisherPort();
      await drainW1();
      assert.deepEqual(f.publisherWorker!.sent.filter((request) => request.type === "quiescePublisher")
        .map((request) => request.generation), [0], "已分配且未绑定的 Worker 只关停一次");
      await disposing;
      await starting;
    } finally { await f.cleanup(); }
  });
}

test("duplicate delivered baselines preserve pending order queries, while a new generation invalidates them", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class BaselineWorker extends LegacyWorker {
    static current: BaselineWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); BaselineWorker.current = this; }
    postMessage(value: Record<string, unknown>): void { this.prepare(value); this.sent.push(value); }
    terminate(): void {}
    emit(value: unknown): void {
      this.dispatchEvent(Object.assign(new Event("message"), { data: value }));
    }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: BaselineWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  const snapshot = { seq: 4, tick: 4, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(4), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = BaselineWorker.current;
    await bootstrapLegacy(worker);
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    host = await creating;
    const updates: unknown[] = [];
    const starting = host.start((update) => { updates.push(update); });
    await drainLegacyPorts();
    worker.emit({ type: "started", requestId: worker.sent.at(-1)!.requestId, generation: 1 });
    await starting;
    const refresh = host.refreshBaseline();
    await drainLegacyPorts();
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "refreshed", civilDate: "2030-01-01", requestId: worker.sent.at(-1)!.requestId, generation: 1, snapshot });
    await refresh;

    const orders = host.playerWorkingOrders();
    await drainLegacyPorts();
    const requestId = worker.sent.at(-1)!.requestId;
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    worker.emit({ type: "playerWorkingOrders", requestId, generation: 1, orders: [] });
    assert.deepEqual(await orders, []);
    assert.equal(updates.length, 2, "duplicate baseline must not be delivered again");

    const stale = host.playerWorkingOrders();
    const rejected = assert.rejects(stale, /已过期会话 generation/);
    await drainLegacyPorts();
    const staleRequestId = worker.sent.at(-1)!.requestId;
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 2, snapshot });
    worker.emit({ type: "playerWorkingOrders", requestId: staleRequestId, generation: 1, orders: [] });
    await rejected;
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker 控制等待应用回执，独立 publisher 按序投递且不确认给推进端", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class ControlledWorker extends LegacyWorker {
    static current: ControlledWorker;
    readonly sent: Record<string, unknown>[] = [];
    terminations = 0;
    constructor() { super(); ControlledWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() { this.terminations++; }
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: ControlledWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = ControlledWorker.current;
    await bootstrapLegacy(worker);
    const snapshot = { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    host = await creating;
    const updates: unknown[] = [];
    let applied = false;
    let failures = 0;
    const starting = host.start((update) => { updates.push(update); }, () => { failures++; }).then(() => { applied = true; });
    await Promise.resolve();
    assert.equal(applied, false);
    await drainLegacyPorts();
    worker.emit({ type: "started", generation: 1, requestId: worker.sent.at(-1)!.requestId });
    await starting;
    const commits = [{ TickBatch: { frames: ["完整事实一"] } }, { CivilUpdate: { facts: ["完整事实二"] } }];
    worker.emit({ type: "protocolBatch", generation: 1, deliveryId: 3, updates: commits });
    await drainLegacyPorts();
    assert.deepEqual(updates.slice(1).map((update) => (update as { update: unknown }).update), commits);
    await drainLegacyPorts();
    assert.equal(worker.sent.some((item) => item.type === "uiFrame"), false);
    worker.emit({ type: "publicationGap", generation: 1, oldestAfter: "3" });
    await drainLegacyPorts();
    const repair = worker.sent.at(-1)!;
    assert.equal(repair.type, "recoverPublisher");
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "publisherRecovered", civilDate: "2030-01-01",
      generation: 1, requestId: repair.requestId, snapshot, publicationOrdinal: "4" });
    await drainLegacyPorts();
    assert.equal((updates.at(-1) as { type: string }).type, "baseline");
    // 新的 Publisher 数据必须从刚安装基线的后继序号开始；旧 3/4 会被丢弃。
    worker.emit({ type: "protocol", generation: 1, publicationOrdinal: "5", update: commits[0] });
    await drainLegacyPorts();
    assert.deepEqual((updates.at(-1) as { update: unknown }).update, commits[0]);
    assert.equal(worker.sent.some((item) => item.type === "uiFrame"), false);
    const speedChange = assert.rejects(host.setSpeed(10), /已过期 generation/);
    await drainLegacyPorts();
    const requestId = worker.sent.at(-1)!.requestId;
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 2, snapshot });
    worker.emit({ type: "speedSet", generation: 1, requestId });
    await speedChange;
    const acceptedCount = updates.length;
    const acknowledgements = worker.sent.filter((message) => message.type === "uiFrame").length;
    worker.emit({ type: "failure", code: "TEST_FATAL", where: "worker-test", message: "失败" });
    worker.emit({ type: "protocol", generation: 2, deliveryId: 4, update: commits[0] });
    worker.emit({ type: "failure", code: "REPEATED_FATAL", where: "worker-test", message: "重复失败" });
    await drainLegacyPorts();
    assert.equal(updates.length, acceptedCount);
    assert.equal(worker.sent.filter((message) => message.type === "uiFrame").length, acknowledgements);
    assert.equal(worker.terminations, 1);
    assert.equal(failures, 1);
    await assert.rejects(host.start(() => {}), /已被销毁/);
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("同代刷新先 ACK 在途事实，拒绝的切面不上屏，只在接纳新切面后启动读取", { timeout: 10000 }, async () => {
  const f = fixtureW1({ manualPublisherFence: true });
  try {
    const creating = f.launch();
    await drainW1();
    f.ingress(); f.baseline(); await drainW1(); f.ack(f.workers[1], 1); await drainW1();
    const host = await creating;
    const engine = f.workers[0];
    const updates: unknown[] = [];
    const starting = host.start((update) => { updates.push(update); });
    await drainW1();
    const publisher = f.publisherWorker!;
    const started = engine.sent.findLast((request) => request.type === "start")!;
    engine.emit({ type: "started", requestId: started.requestId, generation: 1 });
    await starting;

    const refreshing = host.refreshBaseline!();
    await drainW1();
    const pause = publisher.sent.findLast((request) => request.type === "pausePublisher")!;
    assert.equal(engine.sent.some((request) => request.type === "refreshBaseline"), false, "停读栅栏前不得捕获新切面");
    const update = { TickBatch: { frames: ["已在途的事实"] } };
    publisher.emit({ type: "protocol", generation: 1, observerLease: "1", publicationOrdinal: "1", update });
    publisher.emit({ type: "publisherPaused", requestId: pause.requestId, generation: 1, observerLease: "2" });
    await drainW1();
    assert.deepEqual((updates.at(-1) as { update: unknown }).update, update);
    assert.equal(publisher.sent.some((request) => request.type === "ackPublisher" && request.ordinal === "1"), true);
    const first = engine.sent.findLast((request) => request.type === "refreshBaseline")!;
    const sendBaseline = (type: string, requestId: unknown, ordinal: string) => {
      const snapshot = protocolSnapshot(Number(ordinal), Number(ordinal));
      engine.emit({ ...catalogWorkerFixture(snapshot), type, requestId, generation: 1, snapshot,
        civilDate: "2030-01-02", publicationOrdinal: ordinal });
    };
    sendBaseline("refreshed", first.requestId, "2");
    await drainW1();
    const resume = publisher.sent.findLast((request) => request.type === "resumePublisher")!;
    assert.equal(resume.ordinal, "2");
    assert.equal(updates.length, 2, "只有初始切面和已在途事实");
    publisher.emit({ type: "publisherResumed", requestId: resume.requestId, generation: 1, accepted: false });
    await drainW1();
    assert.equal(updates.length, 2, "过期切面不得呈现给 UI");
    assert.equal(publisher.sent.some((request) => request.type === "startPublisher"), false);
    const retry = engine.sent.findLast((request) => request.type === "recoverPublisher")!;
    sendBaseline("publisherRecovered", retry.requestId, "3");
    await drainW1();
    const secondResume = publisher.sent.findLast((request) => request.type === "resumePublisher")!;
    assert.equal(secondResume.ordinal, "3");
    publisher.emit({ type: "publisherResumed", requestId: secondResume.requestId, generation: 1, accepted: true });
    await refreshing;
    assert.equal((updates.at(-1) as { snapshot: { seq: number } }).snapshot.seq, 3);
    assert.equal(publisher.sent.some((request) => request.type === "startPublisher"), true);
  } finally { await f.cleanup(); }
});

test("Worker cached baseline 拒绝不启动或 ACK，显式重试仍交付且旧 host 不干扰新 host", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class IsolatedWorker extends LegacyWorker {
    static current: IsolatedWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); IsolatedWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() {}
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: IsolatedWorker });
  let oldHost: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  let newHost: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const oldCreating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const oldWorker = IsolatedWorker.current;
    await bootstrapLegacy(oldWorker);
    oldWorker.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot: protocolSnapshot(0, 0) });
    oldHost = await oldCreating;
    const rejectingStart = oldHost.start(() => false);
    const unexpectedStart = oldWorker.sent.find((message) => message.type === "start");
    if (unexpectedStart !== undefined) oldWorker.emit({ type: "started", generation: 1, requestId: unexpectedStart.requestId });
    await assert.rejects(rejectingStart, /消费者拒绝.*baseline/);
    assert.equal(oldWorker.sent.filter((message) => message.type === "start" || message.type === "uiFrame").length, 0);
    const newCreating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 2n);
    const newWorker = IsolatedWorker.current;
    await bootstrapLegacy(newWorker);
    newWorker.emit({ ...catalogWorkerFixture(protocolSnapshot(9, 4)), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot: protocolSnapshot(9, 4) });
    newHost = await newCreating;
    const newUpdates: unknown[] = [];
    let newStarted = false;
    const startingNew = newHost.start((update) => { newUpdates.push(update); }).then(() => { newStarted = true; });
    await drainLegacyPorts();
    const requestId = newWorker.sent.at(-1)!.requestId;
    oldWorker.emit({ type: "started", generation: 1, requestId });
    oldWorker.emit({ type: "protocol", generation: 1, deliveryId: 1, update: {} });
    await Promise.resolve();
    assert.equal(newStarted, false);
    assert.equal(newUpdates.length, 1);
    assert.equal(oldWorker.sent.filter((message) => message.type === "uiFrame").length, 0);
    newWorker.emit({ type: "started", generation: 1, requestId });
    await startingNew;
    const retriedUpdates: unknown[] = [];
    const retry = oldHost.start((update) => { retriedUpdates.push(update); return true; });
    await drainLegacyPorts();
    oldWorker.emit({ type: "started", generation: 1, requestId: oldWorker.sent.at(-1)!.requestId });
    await retry;
    assert.equal(retriedUpdates.length, 1);
    assert.equal(oldWorker.sent.filter((message) => message.type === "start").length, 1);
    assert.equal(newUpdates.length, 1);
    assert.equal(newHost.tick(), 9);
  } finally {
    await oldHost?.dispose();
    await newHost?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker dispose 与 fatal 立即取消在途请求，释放监听并拒绝后续请求", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class PendingWorker extends LegacyWorker {
    static current: PendingWorker;
    readonly sent: Record<string, unknown>[] = [];
    terminations = 0;
    constructor() { super(); PendingWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() { this.terminations += 1; }
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: PendingWorker });
  try {
    for (const reason of ["dispose", "fatal"]) {
      const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
      const worker = PendingWorker.current;
      await bootstrapLegacy(worker);
      const snapshot = { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
      worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
      const host = await creating;
      const date = host.civilDate!();
      const preferences = host.setPausePreferences({ pause_after_close: true, pause_before_open: false });
      await drainLegacyPorts();
      assert.deepEqual(worker.sent.slice(-2).map((request) => request.requestId), [1, 2]);
      worker.emit({ type: "pausePreferencesSet", requestId: 2, generation: 1 });
      await preferences;
      let settled = false;
      const dateAssertion = assert.rejects(date, /已被销毁|TEST_FATAL/);
      void date.then(() => { settled = true; }, () => { settled = true; });
      const disposing = reason === "dispose" ? host.dispose() : undefined;
      if (reason === "fatal") {
        worker.emit({ type: "failure", code: "TEST_FATAL", where: "worker-test", message: "失败" });
        await drainLegacyPorts();
        assert.equal(worker.terminations, 1);
      }
      await dateAssertion;
      assert.equal(settled, true);
      if (disposing !== undefined) await disposing;
      assert.equal(worker.terminations, 1);
      await assert.rejects(host.readSpeedMetrics(), /已被销毁|TEST_FATAL/);
    }
  } finally {
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker 真实 coordinator 拒绝投递后隔离观察者，不停止权威推进", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class RejectingWorker extends LegacyWorker {
    static current: RejectingWorker;
    readonly sent: Record<string, unknown>[] = [];
    terminations = 0;
    constructor() { super(); RejectingWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() { this.terminations++; }
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: RejectingWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = RejectingWorker.current;
    await bootstrapLegacy(worker);
    worker.emit({ ...catalogWorkerFixture(protocolSnapshot(0, 0)), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot: protocolSnapshot(0, 0) });
    host = await creating;
    let applications = 0;
    const failures: unknown[] = [];
    const coordinator = new ProtocolCoordinator({ onBaseline: () => {}, onApplied: () => { applications++; }, onFailure: (failure) => { failures.push(failure); } });
    const starting = host.start((update) => coordinator.accept(update));
    await drainLegacyPorts();
    worker.emit({ type: "started", generation: 1, requestId: worker.sent.at(-1)!.requestId });
    await starting;
    const pending = host.setSpeed(10);
    await drainLegacyPorts();
    const speedRequest = worker.sent.at(-1)!;
    assert.equal(speedRequest.type, "setSpeed");
    worker.emit({ type: "protocolBatch", generation: 1, deliveryId: 7, updates: [
      tickBatch([frame(1, 0, [0])], protocolSnapshot(1, 1)),
      tickBatch([frame(3, 1, [0])], protocolSnapshot(3, 2)),
      tickBatch([frame(2, 1, [0])], protocolSnapshot(2, 2)),
    ] });
    await drainLegacyPorts();
    worker.emit({ type: "speedSet", generation: 1, requestId: speedRequest.requestId });
    await pending;
    assert.equal(applications, 1);
    assert.equal(failures.length, 1);
    assert.equal(coordinator.status().kind, "failure");
    assert.equal(worker.sent.filter((message) => message.type === "uiFrame").length, 0);
    assert.equal(worker.terminations, 0);
    worker.emit({ type: "protocol", generation: 1, deliveryId: 8, update: tickBatch([frame(1, 0, [0])], protocolSnapshot(1, 1)) });
    assert.equal(applications, 1);
    await host.dispose();
    assert.equal(worker.terminations, 1);
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});


test("Worker reportError 的 error 事件交付完整主错，强制终止不冒充已释放", { timeout: 10000 }, async () => {
  const f = fixtureW1();
  const releases: unknown[] = [];
  try {
    f.launch({
      onSpawnFailure() { throw new Error("本用例不应请求创建 child"); },
      lifecycleObserver(event: { type: string }) {
        if (event.type === "finalRelease" || event.type === "releaseUnknown") releases.push(event);
      },
    });
    await drainW1();
    f.ingress(); f.baseline(); await drainW1(); f.ack(f.workers[1], 1); await drainW1();
    const outcome = f.readOutcome();
    if (outcome.status !== "fulfilled") throw new Error("fixture 启动未成功");
    const worker = f.workers[0];
    const failures: unknown[] = [];
    const starting = outcome.host.start(() => true, (failure) => { failures.push(failure); });
    const rejected = assert.rejects(starting, /STEP_FATAL.*原始故障.*port failure 1.*port failure 0/);
    await drainW1();
    const detail = "STEP_FATAL：原始故障；首次发送：port failure 1；再次发送：port failure 0";
    worker.error(undefined, detail);
    await drainW1();
    assert.equal(worker.terminations, 0, "诊断期限前不得强制终止");
    assert.deepEqual(releases, []);
    f.clock.advance(WASM_SHUTDOWN_BUDGET_MS + 1);
    await drainW1();
    await rejected;
    assert.deepEqual(failures.map((value) => {
      const { code, where, message } = value as { code: string; where: string; message: string };
      return { code, where, message };
    }), [{ code: "WASM_WORKER_SCRIPT", where: "worker-host", message: `WASM Worker 脚本加载或执行失败：${detail}` }]);
    assert.equal((failures[0] as { cause: { message: string } }).cause.message, detail);
    assert.equal(worker.terminations, 1);
    assert.equal(releases.length, 1);
    assert.match(String((releases[0] as { message: string }).message), /quiescence|停止 grow/);
    assert.equal((releases[0] as { type: string }).type, "releaseUnknown");
  } finally { await f.cleanup(); }
});


for (const shared of [true]) {
  test(`实际单股Worker ${shared ? "shared ingress" : "serial"}三variant与unknown零enqueue`, { timeout: 10000 }, async () => {
    const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    class IntentWorker extends LegacyWorker {
      static instances: IntentWorker[] = [];
      sent: Record<string, unknown>[] = [];
      constructor() { super(); IntentWorker.instances.push(this); }
      postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
      terminate() {}
      emit(data: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data })); }
    }
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: IntentWorker });
    let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
    try {
      const creating = createLegacyHost({} as never, 1n);
      const engine = IntentWorker.instances[0];
      await bootstrapLegacy(engine, false);
      engine.emit({ type: "ingress", generation: 1, token: 7, shared });
      await drainLegacyPorts();
      const intake = shared ? IntentWorker.instances[1] : engine;
      if (shared) intake.emit({ type: "ingressBound", generation: 1, requestId: intake.sent[0].requestId });
      engine.emit({ type: "baseline", generation: 1, snapshot: protocolSnapshot(0, 0), civilDate: "2030-01-02",
        stockCatalog: [{ id: 0, code: "600101" }], companyCatalog: [{ id: 0, code: "C-600101", name: "公司", listed_stock: 0 }] });
      host = await creating;
      for (const [intent, expected] of [
        [{ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1234" }, qty: 100 } }, { PlaceLimit: { code: 0, side: "Buy", price: { Fixed: "1234" }, qty: 100 } }],
        [{ PlaceMarket: { code: "600101", side: "Sell", qty: 200 } }, { PlaceMarket: { code: 0, side: "Sell", qty: 200 } }],
        [{ Cancel: { code: "600101", id: 9 } }, { Cancel: { code: 0, id: 9 } }],
      ] as const) {
        const pending = host.submitIntent(intent);
        await Promise.resolve();
        await drainLegacyPorts();
        const request = intake.sent.at(-1)!;
        assert.equal(request.type, "enqueue");
        assert.equal(request.generation, 1);
        assert.deepEqual(request.intent, expected);
        intake.emit({ type: "enqueued", generation: 1, requestId: request.requestId });
        await pending;
      }
      const count = intake.sent.length;
      for (const intent of [
        { PlaceLimit: { code: "000812", side: "Buy", price: { Fixed: "1234" }, qty: 100 } },
        { PlaceMarket: { code: "000812", side: "Sell", qty: 200 } },
        { Cancel: { code: "000812", id: 9 } },
      ] as const) await assert.rejects(host.submitIntent(intent), /000812/);
      assert.equal(intake.sent.length, count);
      const old = host.submitIntent({ Cancel: { code: "600101", id: 10 } });
      const rejected = assert.rejects(old, /过期/);
      const oldRequest = intake.sent.at(-1)!;
      engine.emitRaw({ type: "baseline", generation: 2, civilDate: "2030-02-02",
        snapshot: { ...protocolSnapshot(0, 0), markets: { "0": market(), "1": market() }, daily_candles: { "0": [], "1": [] }, active_daily_candles: { "0": dailyCandle(), "1": dailyCandle() } },
        stockCatalog: [{ id: 0, code: "002156" }, { id: 1, code: "600101" }],
        companyCatalog: [{ id: 0, code: "C-002156", name: "芯片", listed_stock: 0 }, { id: 1, code: "C-600101", name: "公司", listed_stock: 1 }] });
      if (!shared) intake.emit({ type: "enqueued", generation: 1, requestId: oldRequest.requestId });
      await rejected;
      assert.equal(intake.sent.length, count + (shared ? 0 : 1), "shared等待间换代不得发送旧请求");
    } finally {
      await host?.dispose();
      if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
      else Object.defineProperty(globalThis, "Worker", original);
    }
  });
}

for (const transition of ["dispose", "generation"] as const) {
  test(`Worker civilDate 已回包但 continuation 前 ${transition} 必须拒绝旧结果`, { timeout: 10000 }, async () => {
    const f = fixtureW1();
    try {
      f.launch(); await drainW1(); f.ingress(); f.baseline(); await drainW1(); f.ack(f.workers[1], 1); await drainW1();
      const result = f.readOutcome();
      assert.equal(result.status, "fulfilled");
      if (result.status !== "fulfilled") throw new Error("fixture 未完成初始化");
      const pending = result.host.civilDate!();
      const rejected = assert.rejects(pending, /过期|销毁/);
      await drainW1();
      const request = f.workers[0].sent.at(-1)!;
      f.workers[0].emitRaw({ type: "civilDate", generation: 1, requestId: request.requestId, date: "2030-01-02" });
      if (transition === "dispose") await result.host.dispose();
      else f.workers[0].emitRaw({ ...catalogWorkerFixture(protocolSnapshot(2, 2)), type: "baseline", generation: 2, civilDate: "2030-01-02", snapshot: protocolSnapshot(2, 2) });
      await rejected;
    } finally { await f.cleanup(); }
  });
}

test("WorkerHost save remains pending through 10 seconds and accepts saved at 15.202 seconds", { timeout: 10000 }, async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class SlowSaveWorker extends LegacyWorker {
    static current: SlowSaveWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); SlowSaveWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() {}
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: SlowSaveWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const ready = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = SlowSaveWorker.current;
    await bootstrapLegacy(worker);
    const snapshot = { seq: 42, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
    worker.emit({ type: "created", generation: 1, capabilities: { npcDecisionDiagnostics: false, indicatorCapabilities: { intradayAverage: false, macd: false, priceKdj: false, candleKdj: false }, personalTradeHistory: false } });
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    host = await ready;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const pending = host.save({ seq: 17, settledDate: "2030-01-05" });
    await drainLegacyPorts();
    const request = worker.sent.at(-1)!;
    vi.advanceTimersByTime(10_000);
    await Promise.resolve();
    assert.equal(request.type, "save");
    vi.advanceTimersByTime(5_202);
    worker.emit({ type: "saved", requestId: request.requestId, generation: 1, slot: { seq: 17 } });
    assert.deepEqual(await pending, { seq: 17 });
    const overdueSave = host.save();
    const overdueAssertion = assert.rejects(overdueSave, /Worker save 操作超时（60000ms）/);
    await drainLegacyPorts();
    vi.advanceTimersByTime(60_000);
    await overdueAssertion;
    const sentBeforeRejectedQuery = worker.sent.length;
    const civilDate = host.civilDate;
    assert.ok(civilDate, "WorkerHost 应提供 civilDate capability");
    await assert.rejects(civilDate(), /60000ms/);
    assert.equal(worker.sent.length, sentBeforeRejectedQuery);
    await host.dispose();
    assert.equal(worker.sent.some((message) => message.type === "shutdown"), true);
  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker save 超时后 scope 拒绝新请求，close 仍取消 late response", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const port = new FakeWorker();
  const requests = new WorkerRequestScope(port);
  const timedOut = requests.request({ type: "save", requestId: requests.nextRequestId(), generation: 4 }, "saved", 60_000);
  const timeoutAssertion = assert.rejects(timedOut, /Worker save 操作超时（60000ms）/);
  vi.advanceTimersByTime(60_000);
  await timeoutAssertion;
  assert.equal(requests.pendingCount(), 0);
  const pending = requests.request({ type: "save", requestId: requests.nextRequestId(), generation: 4 }, "saved", 60_000);
  const disposed = assert.rejects(pending, /60000ms/);
  requests.close(new Error("disposed"));
  await disposed;
  port.emit({ type: "saved", requestId: 2, generation: 4, slot: { late: true } });
  assert.equal(requests.pendingCount(), 0);
});

test("Worker save 占用期普通请求不发出也不启动 deadline，saved 后按原 10 秒 deadline 运行", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const port = new FakeWorker();
  const requests = new WorkerRequestScope(port);
  const saveId = requests.nextRequestId();
  const save = requests.request({ type: "save", requestId: saveId, generation: 4 }, "saved", 60_000);
  const queryId = requests.nextRequestId();
  const query = requests.request({ type: "civilDate", requestId: queryId, generation: 4 }, "civilDate");
  const queryAssertion = assert.doesNotReject(query);
  vi.advanceTimersByTime(10_000);
  assert.deepEqual(port.sent, [{ type: "save", requestId: saveId, generation: 4 }]);
  vi.advanceTimersByTime(5_202);
  port.emit({ type: "saved", requestId: saveId, generation: 4, slot: {} });
  await save;
  assert.deepEqual(port.sent, [
    { type: "save", requestId: saveId, generation: 4 },
    { type: "civilDate", requestId: queryId, generation: 4 },
  ]);
  vi.advanceTimersByTime(9_999);
  port.emit({ type: "civilDate", requestId: queryId, generation: 4, date: "2030-01-05" });
  await queryAssertion;
  assert.equal(requests.pendingCount(), 0);
});

test("Worker save operationError 显式拒绝当前保存并按 FIFO 放行下一保存边界", { timeout: 10000 }, async () => {
  const port = new FakeWorker();
  const requests = new WorkerRequestScope(port);
  const firstId = requests.nextRequestId();
  const first = requests.request({ type: "save", requestId: firstId, generation: 4 }, "saved", 60_000);
  const firstAssertion = assert.rejects(first, /存档写入失败/);
  const queryId = requests.nextRequestId();
  const query = requests.request({ type: "civilDate", requestId: queryId, generation: 4 }, "civilDate");
  const secondSaveId = requests.nextRequestId();
  const secondSave = requests.request({ type: "save", requestId: secondSaveId, generation: 4 }, "saved", 60_000);
  const secondQueryId = requests.nextRequestId();
  const secondQuery = requests.request({ type: "speedMetrics", requestId: secondQueryId, generation: 4 }, "speedMetrics");
  assert.equal(port.sent.length, 1);
  port.emit({ type: "operationError", requestId: firstId, generation: 4, message: "存档写入失败" });
  await firstAssertion;
  assert.equal((port.sent[1] as { requestId: number }).requestId, queryId);
  port.emit({ type: "civilDate", requestId: queryId, generation: 4, date: "2030-01-05" });
  await query;
  assert.equal((port.sent[2] as { requestId: number }).requestId, secondSaveId);
  assert.equal(port.sent.length, 3);
  port.emit({ type: "saved", requestId: secondSaveId, generation: 4, slot: {} });
  await secondSave;
  assert.equal((port.sent[3] as { requestId: number }).requestId, secondQueryId);
  port.emit({ type: "speedMetrics", requestId: secondQueryId, generation: 4, metrics: {} });
  await secondQuery;
});

test("Worker save 超时会拒绝整队且 poison scope 仍允许显式 shutdown", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const port = new FakeWorker();
  const requests = new WorkerRequestScope(port);
  const saveId = requests.nextRequestId();
  const save = requests.request({ type: "save", requestId: saveId, generation: 4 }, "saved", 60_000);
  const saveAssertion = assert.rejects(save, /Worker save 操作超时（60000ms）/);
  const queuedId = requests.nextRequestId();
  const queued = requests.request({ type: "civilDate", requestId: queuedId, generation: 4 }, "civilDate");
  const queuedAssertion = assert.rejects(queued, /60000ms/);
  vi.advanceTimersByTime(60_000);
  await Promise.all([saveAssertion, queuedAssertion]);
  assert.equal(requests.pendingCount(), 0);
  port.emit({ type: "saved", requestId: saveId, generation: 4, slot: {} });
  assert.equal(port.sent.length, 1);
  requests.beginClosing("shutdown", new Error("closing"));
  const shutdownId = requests.nextRequestId();
  const shutdown = requests.request({ type: "shutdown", requestId: shutdownId, generation: 4 }, "shutdownCompleted");
  assert.equal((port.sent[1] as { type: string }).type, "shutdown");
  port.emit({ type: "shutdownCompleted", requestId: shutdownId, generation: 4 });
  await shutdown;
});

test("Worker close 与 beginClosing 取消 save 和排队请求，晚到 saved 不会迟发", { timeout: 10000 }, async () => {
  for (const transition of ["close", "beginClosing"] as const) {
    const port = new FakeWorker();
    const requests = new WorkerRequestScope(port);
    const saveId = requests.nextRequestId();
    const save = requests.request({ type: "save", requestId: saveId, generation: 4 }, "saved", 60_000);
    const saveAssertion = assert.rejects(save, /closed/);
    const queued = requests.request({ type: "civilDate", requestId: requests.nextRequestId(), generation: 4 }, "civilDate");
    const queuedAssertion = assert.rejects(queued, /closed/);
    if (transition === "close") requests.close(new Error("closed"));
    else requests.beginClosing("shutdown", new Error("closed"));
    await Promise.all([saveAssertion, queuedAssertion]);
    port.emit({ type: "saved", requestId: saveId, generation: 4, slot: {} });
    if (transition === "beginClosing") {
      const shutdownId = requests.nextRequestId();
      const shutdown = requests.request({ type: "shutdown", requestId: shutdownId, generation: 4 }, "shutdownCompleted");
      port.emit({ type: "shutdownCompleted", requestId: shutdownId, generation: 4 });
      await shutdown;
    }
    assert.deepEqual(port.sent.map((request) => (request as { type: string }).type), transition === "close" ? ["save"] : ["save", "shutdown"]);
    assert.equal(requests.pendingCount(), 0);
  }
});

test("Worker generation 前进取消旧 save 与队列，同代 baseline 保留在途请求", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  class GenerationWorker extends LegacyWorker {
    static current: GenerationWorker;
    readonly sent: Record<string, unknown>[] = [];
    constructor() { super(); GenerationWorker.current = this; }
    postMessage(value: Record<string, unknown>) { this.prepare(value); this.sent.push(value); }
    terminate() {}
    emit(value: unknown) { this.dispatchEvent(Object.assign(new Event("message"), { data: value })); }
  }
  Object.defineProperty(globalThis, "Worker", { configurable: true, value: GenerationWorker });
  let host: Awaited<ReturnType<typeof createWorkerHost>> | undefined;
  try {
    const creating = createLegacyHost({} as Parameters<typeof createWorkerHost>[0], 1n);
    const worker = GenerationWorker.current;
    await bootstrapLegacy(worker);
    const snapshot = { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: {}, accounts: {}, daily_candles: {}, active_daily_candles: {} };
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-01", generation: 1, snapshot });
    host = await creating;
    const save = host.save();
    const saveAssertion = assert.rejects(save, /generation/);
    const query = host.civilDate!();
    const queryAssertion = assert.rejects(query, /generation/);
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-02", generation: 2, snapshot });
    await drainLegacyPorts();
    vi.advanceTimersByTime(60_000);
    await Promise.all([saveAssertion, queryAssertion]);
    assert.deepEqual(worker.sent.filter((request) => request.type === "save" || request.type === "civilDate").map((request) => request.type), ["save"]);

    const nextSave = host.save();
    const sameGenerationQuery = host.civilDate!();
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-03", generation: 2, snapshot });
    await drainLegacyPorts();
    const sameRequest = worker.sent.at(-1)!;
    assert.equal(sameRequest.type, "save");
    assert.ok(typeof sameRequest.requestId === "number", "save request 应携带数字 requestId");
    const sameRequestId = sameRequest.requestId;
    worker.emit({ type: "saved", requestId: sameRequestId, generation: 2, slot: {} });
    await nextSave;
    worker.emit({ type: "civilDate", requestId: sameRequestId + 1, generation: 2, date: "2030-01-03" });
    await sameGenerationQuery;

    let newGenerationQuery: Promise<unknown> | undefined;
    const starting = host.start((update) => {
      if (update.generation === "3" || update.generation === "4") newGenerationQuery = host!.civilDate!().then((value) => ({ kind: "value", value }), (error: unknown) => ({ kind: "error", error }));
      return true;
    });
    await drainLegacyPorts();
    const startRequest = worker.sent.at(-1)!;
    worker.emit({ type: "started", requestId: startRequest.requestId, generation: 2 });
    await starting;
    const oldSave = host.save();
    const oldSaveAssertion = assert.rejects(oldSave, /generation/);
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "baseline", civilDate: "2030-01-04", generation: 3, snapshot });
    await oldSaveAssertion;
    assert.ok(newGenerationQuery, "同步 baseline callback 应创建新代查询");
    await drainLegacyPorts();
    const newGenerationRequest = worker.sent.at(-1)!;
    assert.deepEqual(newGenerationRequest, { type: "civilDate", requestId: newGenerationRequest.requestId, generation: 3, controlHandle: 3 });
    worker.emit({ type: "civilDate", requestId: newGenerationRequest.requestId, generation: 3, date: "2030-01-04" });
    const newGenerationOutcome = await newGenerationQuery;
    assert.equal((newGenerationOutcome as { kind: string }).kind, "value");

    const loading = host.load(currentSaveFixture());
    await drainLegacyPorts();
    const restoreRequest = worker.sent.at(-1)!;
    worker.emit({ ...catalogWorkerFixture(snapshot), type: "restored", civilDate: "2030-01-05", requestId: restoreRequest.requestId, generation: 3, nextGeneration: 4, snapshot });
    await loading;
    assert.ok(newGenerationQuery, "restore baseline callback 应创建新代查询");
    await drainLegacyPorts();
    const restoreGenerationRequest = worker.sent.at(-1)!;
    assert.deepEqual(restoreGenerationRequest, { type: "civilDate", requestId: restoreGenerationRequest.requestId, generation: 4 },
      "restore callback 早于 publisher 新代绑定，不能拿旧代控制字标记新代请求");
    worker.emit({ type: "civilDate", requestId: restoreGenerationRequest.requestId, generation: 4, date: "2030-01-05" });
    const restoreGenerationOutcome = await newGenerationQuery;
    assert.equal((restoreGenerationOutcome as { kind: string }).kind, "value");
    const boundQuery = host.civilDate!();
    await drainLegacyPorts();
    const boundRequest = worker.sent.at(-1)!;
    assert.deepEqual(boundRequest, { type: "civilDate", requestId: boundRequest.requestId, generation: 4, controlHandle: 4 });
    worker.emit({ type: "civilDate", requestId: boundRequest.requestId, generation: 4, date: "2030-01-05" });
    assert.equal(await boundQuery, "2030-01-05");

  } finally {
    await host?.dispose();
    if (original === undefined) delete (globalThis as { Worker?: unknown }).Worker;
    else Object.defineProperty(globalThis, "Worker", original);
  }
});

test("Worker 无 save 时普通请求仍按 10 秒超时", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const port = new FakeWorker();
  const requests = new WorkerRequestScope(port);
  const query = requests.request({ type: "civilDate", requestId: requests.nextRequestId(), generation: 4 }, "civilDate");
  const assertion = assert.rejects(query, /Worker civilDate 操作超时（10000ms）/);
  vi.advanceTimersByTime(9_999);
  assert.equal(requests.pendingCount(), 1);
  vi.advanceTimersByTime(1);
  await assertion;
  assert.equal(requests.pendingCount(), 0);
});

test("Worker 排队 save postMessage 同步失败显式拒绝并放行后续 FIFO 请求", { timeout: 10000 }, async () => {
  class SavePostFailurePort extends FakeWorker {
    failed = false;
    postMessage(message: unknown): void {
      if (!this.failed && (message as { type: string }).type === "save" && this.sent.length > 0) {
        this.failed = true;
        throw new Error("DataCloneError: queued save payload");
      }
      super.postMessage(message);
    }
  }
  const port = new SavePostFailurePort();
  const requests = new WorkerRequestScope(port);
  const firstId = requests.nextRequestId();
  const first = requests.request({ type: "save", requestId: firstId, generation: 4 }, "saved", 60_000);
  const secondId = requests.nextRequestId();
  const second = requests.request({ type: "save", requestId: secondId, generation: 4 }, "saved", 60_000);
  const secondAssertion = assert.rejects(second, /DataCloneError: queued save payload/);
  const queryId = requests.nextRequestId();
  const query = requests.request({ type: "civilDate", requestId: queryId, generation: 4 }, "civilDate");
  assert.deepEqual(port.sent, [{ type: "save", requestId: firstId, generation: 4 }]);
  port.emit({ type: "saved", requestId: firstId, generation: 4, slot: {} });
  await first;
  await secondAssertion;
  assert.deepEqual(port.sent, [
    { type: "save", requestId: firstId, generation: 4 },
    { type: "civilDate", requestId: queryId, generation: 4 },
  ]);
  port.emit({ type: "civilDate", requestId: queryId, generation: 4, date: "2030-01-05" });
  await query;
  assert.equal(requests.pendingCount(), 0);
});

test("Browser 归档失败暂停会话但不销毁权威", { timeout: 10000 }, async () => {
  const f = fixtureW1();
  try {
    f.launch(); await drainW1(); f.ingress(); f.baseline(); await drainW1();
    f.ack(f.workers[1]!, 1); await drainW1();
    const state = f.readOutcome();
    if (state.status !== "fulfilled") throw new Error("夹具的宿主未就绪");
    const engine = f.workers[0]!;
    const notices: string[] = [];
    const starting = state.host.start(() => {}, failure => { notices.push(failure.message); });
    await drainW1();
    const start = engine.sent.findLast(item => item.type === "start");
    assert.ok(start);
    engine.emit({ type: "started", requestId: start.requestId, generation: 1 });
    await starting;
    const failure = { code: "DAY_END_ARCHIVE_FAILED", where: "session.authority.save_day_end", recoverable: true,
      context: { operation: "saveDayEnd", generation: "1", tick: 1, seq: 1, day: 1 }, message: "有效旧档保留" };
    f.publisherWorker!.emit({ type: "publicationFailure", generation: 1, publicationOrdinal: "1", failure });
    await drainW1();
    assert.deepEqual(notices, ["有效旧档保留"]);
    assert.equal(engine.terminations, 0, "归档故障未破坏冻结的权威状态");
  } finally { await f.cleanup(); }
});

test("Browser 有序 terminal 保留查询和 shutdown，拒绝继续写入且不销毁 Memory", { timeout: 10000 }, async () => {
  const f = fixtureW1();
  try {
    f.launch(); await drainW1(); f.ingress(); f.baseline(); await drainW1(); f.ack(f.workers[1]!, 1); await drainW1();
    const state = f.readOutcome();
    if (state.status !== "fulfilled") throw new Error("宿主夹具未就绪");
    const engine = f.workers[0]!;
    const notices: string[] = [];
    const starting = state.host.start(() => {}, failure => { notices.push(failure.code); });
    await drainW1();
    const start = engine.sent.findLast(item => item.type === "start")!;
    engine.emit({ type: "started", requestId: start.requestId, generation: 1 }); await starting;
    const failure = { code: "STEP_FATAL", where: "session.authority.step", message: "首错", recoverable: false,
      context: { operation: "step", generation: "1", tick: 1, seq: 1, day: 0 } };
    f.publisherWorker!.emit({ type: "publicationFailure", generation: 1, failure });
    f.publisherWorker!.emit({ type: "publicationFailure", generation: 1, failure });
    await drainW1();
    assert.deepEqual(notices, ["STEP_FATAL"]);
    assert.equal(engine.terminations, 0);
    await assert.rejects(state.host.setSpeed(1), /首错/);
    const querying = state.host.readSpeedMetrics!();
    await drainW1();
    const query = engine.sent.findLast(item => item.type === "speedMetrics");
    assert.ok(query, "terminal 后仍可发送只读查询");
    engine.emit({ type: "operationError", requestId: query.requestId, generation: 1, message: "明确只读响应" });
    await assert.rejects(querying, /明确只读响应/);
  } finally { await f.cleanup(); }
});

afterEach(() => { vi.useRealTimers(); });
