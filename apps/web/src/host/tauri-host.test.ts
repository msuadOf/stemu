import { market, dailyCandle, mirrorOrigin } from "./protocol-test-fixtures.ts";
import { catalogWireFixture, defaultStockCatalogFixture } from "./catalog-test-fixture.ts";
import assert from "node:assert/strict";
import { test } from "vitest";
import { fileURLToPath } from "node:url";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { emit as emitNative } from "@tauri-apps/api/event";
let fixtureObserverLease = "1";
function emit(event: string, payload: Record<string, unknown>): Promise<void> {
  // 模拟真实发送端在交接时绑定 lease，显式注入的旧 lease 必须保持原样。
  const ordered = Object.hasOwn(payload, "publication_ordinal") || Object.hasOwn(payload, "gap");
  return emitNative(event, ordered ? { observer_lease: fixtureObserverLease, ...payload } : payload);
}
import { setImmediate } from "node:timers/promises";
import { createTauriHost } from "./tauri-host.ts";
import type { SessionSetup } from "../types/engine.ts";

test("Tauri save pins generation for keyed and latest candidates and rejects a late response after load", async () => {
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: { crypto: globalThis.crypto } });
  const requests: Record<string, unknown>[] = [];
  let completeSave: ((slot: unknown) => void) | null = null;
  const snapshot = { seq: 42, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), market()])), accounts: {}, daily_candles: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), []])), active_daily_candles: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), dailyCandle()])) };
  mockIPC((command, args) => {
    if (command === "create_session") return "session-1";
    if (command === "host_capabilities") return { npcDecisionDiagnostics: false };
    if (command === "engine_baseline") return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01" };
    if (command === "restore_session") return { ...catalogWireFixture(snapshot), snapshot, generation: "2", timeline_id: "timeline-2", civil_date: "2030-01-01" };
    if (command === "save_session") {
      requests.push(args as Record<string, unknown>);
      return new Promise((resolve) => { completeSave = resolve; });
    }
    return null;
  }, { shouldMockEvents: true });
  try {
    const host = await createTauriHost({} as SessionSetup, 1n);
    const candidate = { seq: 42, settledDate: "2030-01-05" };
    const keyed = host.save(candidate);
    assert.deepEqual(requests[0], { sessionId: "session-1", generation: "1", candidate });
    completeSave!({ saved: true });
    await keyed;
    const latest = host.save();
    assert.deepEqual(requests[1], { sessionId: "session-1", generation: "1" });
    await host.load({});
    completeSave!({ old: true });
    await assert.rejects(latest, /generation/);
    host.dispose();
  } finally {
    clearMocks();
    if (originalWindow === undefined) delete (globalThis as { window?: unknown }).window;
    else Object.defineProperty(globalThis, "window", originalWindow);
  }
});

const snapshot = { seq: 42, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), market()])), accounts: {}, daily_candles: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), []])), active_daily_candles: Object.fromEntries(defaultStockCatalogFixture.map(stock => [String(stock.id), dailyCandle()])) };
type IpcHandler = Parameters<typeof mockIPC>[0];

async function withTauriHost(run: (host: Awaited<ReturnType<typeof createTauriHost>>, calls: string[]) => Promise<void>, handler: IpcHandler = () => undefined) {
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", { configurable: true, value: { crypto: globalThis.crypto } });
  const calls: string[] = [];
  fixtureObserverLease = "1";
  mockIPC((command, args) => {
    calls.push(command);
    if (command === "engine_hold_observer" && (args as Record<string, unknown>).held === true) fixtureObserverLease = String((args as Record<string, unknown>).observerLease);
    const response = handler(command, args);
    const withLease = (value: unknown): unknown => value !== null && typeof value === "object" && Object.hasOwn(value, "working_orders")
      ? { observer_lease: fixtureObserverLease, ...value } : value;
    if (response !== undefined) return response instanceof Promise ? response.then(withLease) : withLease(response);
    if (command === "create_session") return "session-1";
    if (command === "host_capabilities") return { npcDecisionDiagnostics: true };
    if (command === "engine_baseline") return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01" };
    if (command === "restore_session") return { ...catalogWireFixture({ ...snapshot, tick: 2, mirror_origin: mirrorOrigin(2) }), snapshot: { ...snapshot, tick: 2, mirror_origin: mirrorOrigin(2) }, generation: "2", timeline_id: "timeline-2", civil_date: "2030-01-01" };
    return null;
  }, { shouldMockEvents: true });
  let host: Awaited<ReturnType<typeof createTauriHost>> | undefined;
  try {
    host = await createTauriHost({} as SessionSetup, 1n);
    await run(host, calls);
  } finally {
    host?.dispose();
    clearMocks();
    if (originalWindow === undefined) delete (globalThis as { window?: unknown }).window;
    else Object.defineProperty(globalThis, "window", originalWindow);
  }
}

test("Tauri enqueue 严格携带当前 generation，restore 后旧入队确认不得报告新代成功", { timeout: 10000 }, async () => {
  const requests: unknown[] = [];
  let complete: (() => void) | undefined;
  await withTauriHost(async (host) => {
    const intent = { Cancel: { code: "600101", id: 7 } };
    const pending = host.submitIntent(intent);
    const rejected = assert.rejects(pending, /已过期.*generation/);
    await host.load({});
    assert.ok(complete);
    complete();
    await rejected;
    assert.deepEqual(requests[0], { sessionId: "session-1", generation: "1", intent: { Cancel: { code: 3, id: 7 } } });
    const current = host.submitIntent(intent);
    await Promise.resolve();
    assert.ok(complete);
    complete();
    await current;
    assert.deepEqual(requests[1], { sessionId: "session-1", generation: "2", intent: { Cancel: { code: 3, id: 7 } } });
  }, (command, args) => {
    if (command !== "enqueue") return undefined;
    requests.push(args);
    return new Promise<void>((resolve) => { complete = resolve; });
  });
});

test("Tauri restore 切换 timeline 后过滤旧 event，baseline 接纳不控制 owner 运行", async () => {
  await withTauriHost(async (host, calls) => {
    const updates: unknown[] = [];
    const failures: unknown[] = [];
    host.start((update) => { updates.push(update); calls.push(`callback:${update.generation}`); }, (failure) => failures.push(failure));
    await setImmediate();
    calls.length = 0;
    await host.load({});
    assert.deepEqual(calls, ["restore_session", "callback:2"]);
    const update = { stale: true };
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", update });
    await emit("engine-failure", { session_id: "session-1", timeline_id: "timeline-1", code: "OLD", message: "旧错误", events: [] });
    assert.equal(updates.length, 2);
    assert.equal(failures.length, 0);
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-2", update });
    assert.deepEqual(updates.at(-1), { type: "protocol", generation: "2", update, civilDate: null, revision: null });
  });
});

test("Tauri 同 generation refresh 使 orders 与 NPC 查询失效，但 save 仍只检查 generation", async () => {
  let finishOrders!: (value: unknown) => void;
  let finishDiagnostics!: (value: unknown) => void;
  let finishSave!: (value: unknown) => void;
  await withTauriHost(async (host) => {
    const orders = assert.rejects(host.playerWorkingOrders(), /玩家活动委托响应属于已过期/);
    const diagnostics = assert.rejects(host.npcDecisionTrace!(1), /NPC 诊断响应属于已过期/);
    const saved = host.save();
    await host.refreshBaseline();
    finishOrders({ generation: "1", value: [] });
    finishDiagnostics({ generation: "1", value: {} });
    finishSave({ saved: true });
    await Promise.all([orders, diagnostics]);
    assert.deepEqual(await saved, { saved: true });
  }, (command) => {
    if (command === "player_working_orders") return new Promise((resolve) => { finishOrders = resolve; });
    if (command === "npc_decision_diagnostics") return new Promise((resolve) => { finishDiagnostics = resolve; });
    if (command === "save_session") return new Promise((resolve) => { finishSave = resolve; });
  });
});

test("Tauri 股票历史查询绑定 generation，刷新后拒绝旧结果，调用参数不含账户", { timeout: 10000 }, async () => {
  let finishHistory!: (value: unknown) => void;
  await withTauriHost(async (host, calls) => {
    const history = assert.rejects(host.queryStockHistory("000812"), /股票历史响应属于已过期/);
    await host.refreshBaseline();
    finishHistory({ generation: "1", value: { code: 0, daily_candles: [], active_daily_candle: null } });
    await history;
    assert.ok(calls.includes("query_stock_history"));
  }, (command, args) => {
    if (command === "query_stock_history") {
      assert.deepEqual(args, { sessionId: "session-1", generation: "1", code: 0 });
      return new Promise((resolve) => { finishHistory = resolve; });
    }
  });
});

test("Tauri restore snapshot 解析失败保留可见 generation/timeline 与旧 baseline，不 resume", async () => {
  await withTauriHost(async (host, calls) => {
    const updates: unknown[] = [];
    host.start((update) => { updates.push(update); });
    await setImmediate();
    calls.length = 0;
    await assert.rejects(host.load({}), /baseline.snapshot/);
    assert.deepEqual(calls, ["restore_session"]);
    assert.equal(host.tick(), 0);
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-2", update: {} });
    assert.equal((updates.at(-1) as { generation: string }).generation, "1");
  }, (command) => command === "restore_session" ? { ...catalogWireFixture(null), snapshot: null, generation: "2", timeline_id: "timeline-2", civil_date: "2030-01-01" } : undefined);
});

test("Tauri baseline callback 抛错保留已安装状态，并阻止 restore 后 resume", async () => {
  await withTauriHost(async (host, calls) => {
    host.start((update) => { if (update.generation === "2") throw new Error("callback 失败"); });
    await setImmediate();
    calls.length = 0;
    await assert.rejects(host.load({}), /callback 失败/);
    assert.deepEqual(calls, ["restore_session"]);
    assert.equal(host.tick(), 2);
  });
});

test("Tauri restore 失败后保留已确认暂停，不冒充 running", async () => {
  let attempt = 0;
  let rejectResume = false;
  await withTauriHost(async (host, calls) => {
    host.start(() => {});
    await setImmediate();
    calls.length = 0;
    await assert.rejects(host.load({}), /restore 失败/);
    assert.deepEqual(calls, ["restore_session"]);
    assert.equal(host.tick(), 0);
    rejectResume = true;
    calls.length = 0;
    await host.load({});
    assert.deepEqual(calls, ["restore_session"]);
    assert.equal(host.tick(), 2);
    await assert.rejects(host.start(() => {}), /resume 失败/);
    calls.length = 0;
    await assert.rejects(host.load({}), /没有递增 generation/);
    assert.equal(calls[0], "restore_session", "已经确认暂停后不得冒充 running");
  }, (command) => {
    if (command === "restore_session" && ++attempt === 1) return Promise.reject(new Error("restore 失败"));
    if (command === "resume_session" && rejectResume) return Promise.reject(new Error("resume 失败"));
  });
});

test("Tauri dispose 后晚到 refresh 与 save 拒绝，不能复活基线", async () => {
  let finishRefresh!: (value: unknown) => void;
  let finishDate!: (value: unknown) => void;
  let finishSave!: (value: unknown) => void;
  let baselineCalls = 0;
  await withTauriHost(async (host) => {
    const refresh = assert.rejects(host.refreshBaseline(), /已销毁会话/);
    const date = host.civilDate!();
    const saved = assert.rejects(host.save(), /已过期会话 generation/);
    host.dispose();
    finishRefresh({ ...catalogWireFixture({ ...snapshot, tick: 3, mirror_origin: mirrorOrigin(3) }), snapshot: { ...snapshot, tick: 3, mirror_origin: mirrorOrigin(3) }, generation: "1", timeline_id: "late", civil_date: "2030-01-01" });
    finishDate({ value: "2030-01-02" });
    finishSave({ saved: true });
    await Promise.all([refresh, saved]);
    assert.throws(() => host.tick(), /基线尚未就绪/);
    assert.equal(await date, "2030-01-02");
  }, (command) => {
    if (command === "engine_baseline" && ++baselineCalls > 1) return new Promise((resolve) => { finishRefresh = resolve; });
    if (command === "civil_date") return new Promise((resolve) => { finishDate = resolve; });
    if (command === "save_session") return new Promise((resolve) => { finishSave = resolve; });
  });
});

test("Tauri 拒绝初始 generation 不匹配及 restore 非 nextGeneration", async () => {
  await assert.rejects(withTauriHost(async () => { assert.fail("初始化不应成功"); }, (command) => command === "engine_baseline"
    ? { ...catalogWireFixture(snapshot), snapshot, generation: "2", timeline_id: "wrong", civil_date: "2030-01-01" } : undefined), /初始基线 generation 与新会话不匹配/);
  await withTauriHost(async (host) => {
    await assert.rejects(host.load({}), /没有递增 generation/);
    assert.equal(host.tick(), 0);
  }, (command) => command === "restore_session" ? { ...catalogWireFixture(snapshot), snapshot, generation: "9007199254740993", timeline_id: "wrong", civil_date: "2030-01-01" } : undefined);
});

test("Tauri start 与 stop 等待 IPC 应用确认，恢复不重送旧 baseline", { timeout: 10000 }, async () => {
  let finishControl: (() => void) | null = null;
  await withTauriHost(async (host) => {
    let applied = false;
    const updates: unknown[] = [];
    const starting = host.start((update) => { updates.push(update); }).then(() => { applied = true; });
    await setImmediate();
    assert.equal(applied, false);
    assert.ok(finishControl);
    finishControl();
    await starting;
    const stopping = host.stop();
    await setImmediate();
    assert.ok(finishControl);
    finishControl();
    await stopping;
    const restarting = host.start((update) => { updates.push(update); });
    await setImmediate();
    assert.ok(finishControl);
    finishControl();
    await restarting;
    assert.equal(updates.length, 1);
  }, (command) => ["resume_session", "pause_session"].includes(command)
    ? new Promise<void>((resolve) => { finishControl = resolve; }) : undefined);
});

test("Tauri cached baseline 消费者拒绝时 start 不得恢复 actor 或标记已交付", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    calls.length = 0;
    await assert.rejects(host.start(() => false), /消费者拒绝.*baseline/);
    assert.equal(calls.includes("resume_session"), false);
    const updates: unknown[] = [];
    await host.start((update) => { updates.push(update); return true; });
    assert.equal(updates.length, 1);
    assert.equal(calls.filter((command) => command === "resume_session").length, 1);
  });
});

test("Tauri refresh baseline 被观察者拒绝并不暂停 actor，重订阅时重新交付", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    let accept = true;
    await host.start(() => accept);
    accept = false;
    calls.length = 0;
    await assert.rejects(host.refreshBaseline(), /消费者拒绝.*baseline/);
    assert.deepEqual(calls, ["engine_baseline"]);
    const updates: unknown[] = [];
    await host.start((update) => { updates.push(update); return true; });
    assert.equal(updates.length, 1);
    assert.equal(calls.filter((command) => command === "resume_session").length, 1);
  });
});

test("Tauri 普通刷新使用同一观察围栏，不应用在途旧流也不安装被拒切面", { timeout: 10000 }, async () => {
  let fetches = 0;
  let finishStale!: (value: unknown) => void;
  const response = (ordinal: string) => ({
    ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1",
    civil_date: "2030-01-01", working_orders: [], publication_ordinal: ordinal,
    latest_checkpoint: { seq: 40 + Number(ordinal), settledDate: "2029-12-31" },
  });
  await withTauriHost(async host => {
    const seen: string[] = [];
    const checkpoints: unknown[] = [];
    await host.start(update => {
      seen.push(update.type);
      if (update.type === "baseline") checkpoints.push(update.latestCheckpoint);
      return true;
    });
    const refresh = host.refreshBaseline();
    await setImmediate();
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", publication_ordinal: "2", update: {} });
    finishStale(response("1"));
    await refresh;
    assert.equal(fetches, 3, "发送端拒绝的切面必须重取");
    assert.deepEqual(checkpoints, [{ seq: 40, settledDate: "2029-12-31" }, { seq: 42, settledDate: "2029-12-31" }]);
    assert.deepEqual(seen, ["baseline", "baseline"], "旧基线不能交付");
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", publication_ordinal: "2", update: {} });
    assert.deepEqual(seen, ["baseline", "baseline"], "已被基线覆盖的晚到增量不重放");
  }, (command, args) => {
    if (command === "engine_resume_observer" && (args as { ordinal: string }).ordinal === "1") return Promise.reject(new Error("OBSERVER_BASELINE_STALE: 2"));
    if (command !== "engine_baseline") return undefined;
    fetches += 1;
    if (fetches === 1) return response("0");
    if (fetches === 2) return new Promise(resolve => { finishStale = resolve; });
    return response("2");
  });
});

test("Tauri 派发后按观察序号提交独立 ACK，旧时间线不确认", { timeout: 10000 }, async () => {
  const acknowledgements: unknown[] = [];
  let release!: () => void;
  await withTauriHost(async (host, calls) => {
    await host.start((update) => { if (update.type === "protocol") calls.push("delta"); return true; });
    calls.length = 0;
    const emitDelta = (timeline_id: string, publication_ordinal: string) => emit("engine-event", { session_id: "session-1", timeline_id, publication_ordinal, update: {} });
    await emitDelta("old-timeline", "1");
    await emitDelta("timeline-1", "1");
    await emitDelta("timeline-1", "2");
    await setImmediate();
    assert.equal(calls.filter((call) => call === "delta").length, 2);
    assert.equal(calls.filter((call) => call === "engine_ack_observer").length, 1);
    release();
    await setImmediate();
    assert.deepEqual(acknowledgements, [
      { sessionId: "session-1", generation: "1", observerLease: "1", ordinal: "1" },
      { sessionId: "session-1", generation: "1", observerLease: "1", ordinal: "2" },
    ]);
    assert.ok(!calls.includes("pause_session"));
  }, (command, args) => {
    if (command !== "engine_ack_observer") return undefined;
    acknowledgements.push(args);
    if (acknowledgements.length === 1) return new Promise<void>((resolve) => { release = resolve; });
    return null;
  });
});

test("Tauri ACK 失败在未等到市场缺口前修复观察窗口，不操作市场", { timeout: 10000 }, async () => {
  let initial = true;
  await withTauriHost(async (host, calls) => {
    const failures: unknown[] = [];
    await host.start(() => true, failure => { failures.push(failure); });
    calls.length = 0;
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", publication_ordinal: "1", update: {} });
    await setImmediate();
    assert.deepEqual(failures, []);
    assert.deepEqual(calls, ["engine_ack_observer", "engine_hold_observer", "engine_baseline", "engine_resume_observer", "engine_hold_observer"]);
  }, command => {
    if (command === "engine_ack_observer") return Promise.reject(new Error("temporary ACK IPC failure"));
    if (command !== "engine_baseline") return undefined;
    if (initial) { initial = false; return undefined; }
    return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01", working_orders: [], publication_ordinal: "1" };
  });
});

test("Tauri 观察者拒绝增量时可以就地重订阅，无须再次推进市场", { timeout: 10000 }, async () => {
  let initial = true;
  await withTauriHost(async (host, calls) => {
    const failures: string[] = [];
    await host.start(update => update.type !== "protocol", failure => { failures.push(failure.code); });
    calls.length = 0;
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", publication_ordinal: "1", update: {} });
    assert.deepEqual(failures, ["OBSERVER_DELIVERY_REJECTED"]);
    assert.deepEqual(calls, []);
    await host.start(() => true);
    assert.deepEqual(calls, ["engine_hold_observer", "engine_baseline", "engine_resume_observer", "engine_hold_observer"]);
  }, command => {
    if (command !== "engine_baseline") return undefined;
    if (initial) { initial = false; return undefined; }
    return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01", working_orders: [], publication_ordinal: "1" };
  });
});

test("Tauri 观察流缺口使用准确基线恢复，不暂停或恢复权威市场", { timeout: 10000 }, async () => {
  const fences: unknown[] = [];
  const checkpoints: unknown[] = [];
  let initial = true;
  await withTauriHost(async (host, calls) => {
    const failures: unknown[] = [];
    await host.start((update) => { if (update.type === "baseline") { calls.push("baseline-delivered"); checkpoints.push(update.latestCheckpoint); } return true; }, (failure) => { failures.push(failure); });
    calls.length = 0;
    await emit("engine-event", { session_id: "session-1", timeline_id: "old-timeline", gap: { through: "6" } });
    assert.deepEqual(calls, []);
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", gap: { through: "7" } });
    await setImmediate();
    assert.deepEqual(failures, []);
    assert.deepEqual(checkpoints, [undefined, { seq: 41, settledDate: "2029-12-31" }]);
    assert.deepEqual(calls, ["engine_hold_observer", "engine_baseline", "engine_resume_observer", "baseline-delivered", "engine_hold_observer"]);
    assert.deepEqual(fences, [{ sessionId: "session-1", generation: "1", observerLease: "2", ordinal: "8" }]);
  }, (command, args) => {
    if (command === "engine_baseline") {
      if (initial) { initial = false; return undefined; }
      return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01", working_orders: [], publication_ordinal: "8", latest_checkpoint: { seq: 41, settledDate: "2029-12-31" } };
    }
    if (command === "engine_resume_observer") { fences.push(args); return null; }
    return undefined;
  });
});

test("Tauri 基线覆盖旧更正拒绝，但不吞独立归档失败", { timeout: 10000 }, async () => {
  const seen: string[] = [];
  const envelope = { session_id: "session-1", timeline_id: "timeline-1", events: [], publication_ordinal: "2" };
  await withTauriHost(async host => {
    await host.start(() => true, failure => { seen.push(failure.code); });
    await host.refreshBaseline();
    await emit("engine-failure", {
      ...envelope, code: "REPORT_CORRECTION_PREPARE_REJECTED", where: "session.authority.prepare_civil_updates",
      message: "过期更正", recoverable: true,
      context: { operation: "endCivilDay", generation: "1", tick: 0, seq: 42, day: 1 },
      cause: { code: "REPORT_CORRECTION_REJECTED", message: "旧请求", cause: null },
    });
    assert.deepEqual(seen, []);
    await emit("engine-failure", {
      ...envelope, code: "DAY_END_ARCHIVE_FAILED", where: "session.authority.save_day_end",
      message: "归档失败", recoverable: true,
    });
    assert.deepEqual(seen, ["DAY_END_ARCHIVE_FAILED"]);
  }, command => command === "engine_baseline" ? {
    ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1",
    civil_date: "2030-01-01", working_orders: [], publication_ordinal: "3",
  } : undefined);
});

test("Tauri restore baseline 被拒绝不改变已提交 owner 的运行意图，并在重订阅时重新交付", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    await host.start((update) => update.generation !== "2");
    calls.length = 0;
    await assert.rejects(host.load({}), /消费者拒绝.*baseline/);
    assert.deepEqual(calls, ["restore_session"]);
    assert.equal(host.tick(), 2);
    const updates: unknown[] = [];
    await host.start((update) => { updates.push(update); return true; });
    assert.equal(updates.length, 1);
    assert.equal((updates[0] as { generation: string }).generation, "2");
    assert.equal(calls.filter((command) => command === "resume_session").length, 1);
  });
});

test("Tauri 未启动消费者时 refresh 与 restore 不标记 baseline 已交付", { timeout: 10000 }, async () => {
  for (const operation of ["refreshBaseline", "load"] as const) {
    await withTauriHost(async (host, calls) => {
      if (operation === "load") await host.load({});
      else await host.refreshBaseline();
      assert.equal(calls.includes("resume_session"), false);
      const updates: unknown[] = [];
      await host.start((update) => { updates.push(update); });
      assert.equal(updates.length, 1);
    });
  }
});

test("Tauri dispose 即使 IPC 失败也释放监听并显式拒绝", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    await assert.rejects(host.dispose(), /stop 失败/);
    assert.ok(calls.includes("stop_session"));
    await host.dispose();
  }, (command) => command === "stop_session" ? Promise.reject(new Error("stop 失败")) : undefined);
});

test("Tauri dispose 后晚到 load 拒绝且不安装 restore baseline", async () => {
  let finishRestore!: (value: unknown) => void;
  await withTauriHost(async (host) => {
    const loading = assert.rejects(host.load({}), /已销毁会话/);
    host.dispose();
    finishRestore({ ...catalogWireFixture({ ...snapshot, tick: 5, mirror_origin: mirrorOrigin(5) }), snapshot: { ...snapshot, tick: 5, mirror_origin: mirrorOrigin(5) }, generation: "2", timeline_id: "late-load", civil_date: "2030-01-01" });
    await loading;
    assert.throws(() => host.tick(), /基线尚未就绪/);
    assert.throws(() => host.snapshot(), /基线尚未就绪/);
  }, (command) => command === "restore_session" ? new Promise((resolve) => { finishRestore = resolve; }) : undefined);
});


test("Tauri 恢复提交在 baseline 前通知，运行意图由 Rust 恢复合同保留", { timeout: 10000 }, async () => {
  let restored = false, refuseResume = false;
  await withTauriHost(async (host, calls) => {
    await host.start(update => { if (update.generation === "2") assert.equal(restored, true); });
    calls.length = 0;
    refuseResume = true;
    await host.load({}, () => { restored = true; calls.push("restored-setup"); });
    assert.equal(restored, true);
    assert.deepEqual(calls, ["restore_session", "restored-setup"]);
    assert.equal(host.tick(), 2);
  }, command => command === "resume_session" && refuseResume ? Promise.reject(new Error("恢复运行失败")) : undefined);
});

function actualTauriIntentBaseline(generation: string, codes: readonly string[]) {
  const stock_catalog = [...codes].sort().map((code, id) => ({ id, code }));
  return { generation, timeline_id: `actual-${generation}`, civil_date: "2030-01-02", stock_catalog,
    company_catalog: stock_catalog.map(stock => ({ id: stock.id, code: `C-${stock.code}`, name: stock.code, listed_stock: stock.id })),
    snapshot: { ...snapshot, markets: Object.fromEntries(stock_catalog.map(stock => [stock.id, market()])), daily_candles: Object.fromEntries(stock_catalog.map(stock => [stock.id, []])), active_daily_candles: Object.fromEntries(stock_catalog.map(stock => [stock.id, dailyCandle()])) },
  };
}

test("Tauri实际enqueue按restore同code改id，unknown零invoke，旧确认不得转成新代成功", { timeout: 10000 }, async () => {
  const requests: Record<string, unknown>[] = [];
  let hold = false;
  let complete: (() => void) | undefined;
  await withTauriHost(async host => {
    await assert.rejects(host.submitIntent({ Cancel: { code: "000812", id: 7 } }), /000812/);
    assert.equal(requests.length, 0);
    await host.submitIntent({ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1234" }, qty: 100 } });
    assert.deepEqual(requests[0], { sessionId: "session-1", generation: "1", intent: { PlaceLimit: { code: 0, side: "Buy", price: { Fixed: "1234" }, qty: 100 } } });
    hold = true;
    const old = host.submitIntent({ Cancel: { code: "600101", id: 8 } });
    const rejected = assert.rejects(old, /已过期.*generation/);
    await host.load({});
    assert.ok(complete); complete(); await rejected;
    assert.deepEqual(requests[1], { sessionId: "session-1", generation: "1", intent: { Cancel: { code: 0, id: 8 } } });
    hold = false;
    await host.submitIntent({ PlaceMarket: { code: "600101", side: "Sell", qty: 200 } });
    assert.deepEqual(requests[2], { sessionId: "session-1", generation: "2", intent: { PlaceMarket: { code: 1, side: "Sell", qty: 200 } } });
  }, (command, args) => {
    if (command === "engine_baseline") return actualTauriIntentBaseline("1", ["600101"]);
    if (command === "restore_session") return actualTauriIntentBaseline("2", ["002156", "600101"]);
    if (command === "enqueue") {
      requests.push(args as Record<string, unknown>);
      return hold ? new Promise<void>(resolve => { complete = resolve; }) : null;
    }
    return undefined;
  });
});

test("Tauri已提交restore的新timeline事件被过滤时invoke目录fault仍显式失败并禁后续enqueue", { timeout: 10000 }, async () => {
  const failures: unknown[] = [];
  const enqueues: unknown[] = [];
  const failure = { code: "CATALOG_BASELINE_FAILED", where: "desktop.actor.restore", message: "公开公司身份目录构造失败",
    context: { operation: "restore", generation: "2", fault: { code: 3019, context: [7] } }, recoverable: false, recoveryActions: ["重新同步"] };
  await withTauriHost(async host => {
    await host.start(() => {}, value => { failures.push(value); });
    await emit("engine-failure", { ...failure, session_id: "session-1", timeline_id: "timeline-2", events: [] });
    assert.equal(failures.length, 0, "旧timeline listener不能假接新timeline事件");
    await assert.rejects(host.load({}), error => {
      assert.match(String(error), /CompanyId 7/);
      assert.deepEqual((error as Error).cause, failures[0]);
      return true;
    });
    assert.deepEqual((failures[0] as { context: { fault: unknown } }).context.fault, { code: 3019, context: [7] });
    await assert.rejects(host.submitIntent({ Cancel: { code: "600101", id: 7 } }), /baseline.*失效/);
    assert.equal(enqueues.length, 0);
  }, (command, args) => {
    if (command === "restore_session") return Promise.reject(failure);
    if (command === "enqueue") enqueues.push(args);
    return undefined;
  });
});
test("独立review：restore成功回包缺company_catalog后禁止旧generation enqueue", {timeout:10000}, async () => {
  const enqueues: unknown[] = [];
  await withTauriHost(async host => {
    await assert.rejects(host.load({}), /响应字段无效/);
    await Promise.allSettled([host.submitIntent({Cancel:{code:"600101",id:7}})]);
    assert.equal(enqueues.length, 0, `restore已返回新generation但发送旧请求：${JSON.stringify(enqueues)}`);
  }, (command,args) => {
    if(command === "restore_session") return {snapshot, generation:"2",timeline_id:"new-timeline",civil_date:"2030-01-01",stock_catalog:defaultStockCatalogFixture};
    if(command === "enqueue") enqueues.push(args);
    return undefined;
  });
});

test("独立review：restore结构化目录Err的fault不合法后仍须禁enqueue", {timeout:10000}, async () => {
  const enqueues: unknown[] = [];
  const fault = {code:"CATALOG_BASELINE_FAILED",where:"desktop.actor.restore",message:"目录错误",context:{operation:"restore",fault:{code:3019,context:[]}},recoverable:false};
  await withTauriHost(async host => {
    await assert.rejects(host.load({}), /CompanyId/);
    await Promise.allSettled([host.submitIntent({Cancel:{code:"600101",id:7}})]);
    assert.equal(enqueues.length, 0, `目录Err解析失败后发送旧请求：${JSON.stringify(enqueues)}`);
  }, (command,args) => {
    if(command === "restore_session") return Promise.reject(fault);
    if(command === "enqueue") enqueues.push(args);
    return undefined;
  });
});

test("Tauri restore 提交前 ExistingString 拒绝仍可用旧 authority 发送", { timeout: 10000 }, async () => {
  const enqueues: unknown[] = [];
  await withTauriHost(async host => {
    const visible = host.snapshot();
    await assert.rejects(host.load({}), /候选校验失败/);
    assert.equal(host.snapshot(), visible);
    await host.submitIntent({ Cancel: { code: "600101", id: 7 } });
    assert.deepEqual(enqueues, [{ sessionId: "session-1", generation: "1", intent: { Cancel: { code: 3, id: 7 } } }]);
  }, (command, args) => {
    if (command === "restore_session") return Promise.reject("候选校验失败");
    if (command === "enqueue") enqueues.push(args);
    return undefined;
  });
});

test("Tauri restore 坏头部保留可见 baseline，但拒绝晚到的同代写确认、存档及委托查询", { timeout: 10000 }, async () => {
  let finishEnqueue!: (value: unknown) => void;
  let finishSave!: (value: unknown) => void;
  let finishOrders!: (value: unknown) => void;
  const failures: unknown[] = [];
  await withTauriHost(async host => {
    await host.start(() => {}, failure => { failures.push(failure); });
    const visible = host.snapshot();
    const enqueued = assert.rejects(host.submitIntent({ Cancel: { code: "600101", id: 7 } }), /baseline.*失效/);
    const saved = assert.rejects(host.save(), /baseline.*失效/);
    const orders = assert.rejects(host.playerWorkingOrders(), /baseline.*失效/);
    await assert.rejects(host.load({}), /响应字段无效/);
    assert.equal(host.snapshot(), visible);
    assert.equal(failures.length, 1);
    finishEnqueue(null);
    finishSave({ saved: true });
    finishOrders({ generation: "1", value: [] });
    await Promise.all([enqueued, saved, orders]);
    await assert.rejects(host.start(() => {}), /baseline.*失效/);
  }, command => {
    if (command === "restore_session") return { snapshot, generation: "2", timeline_id: "new", civil_date: "2030-01-01", stock_catalog: defaultStockCatalogFixture };
    if (command === "enqueue") return new Promise(resolve => { finishEnqueue = resolve; });
    if (command === "save_session") return new Promise(resolve => { finishSave = resolve; });
    if (command === "player_working_orders") return new Promise(resolve => { finishOrders = resolve; });
    return undefined;
  });
});
test("独立review r3：pending start确认不得在恢复authority已失效后报告成功",{timeout:10000},async()=>{
 let finishResume!:(value:unknown)=>void;
 await withTauriHost(async host=>{
  const start=host.start(()=>{});
  const refused=assert.rejects(start,/baseline.*失效/);
  await assert.rejects(host.load({}),/响应字段无效/);
  finishResume(null);
  await refused;
 },command=>{
  if(command==="resume_session")return new Promise(resolve=>{finishResume=resolve;});
  if(command==="restore_session")return {snapshot,generation:"2",timeline_id:"new",civil_date:"2030-01-01",stock_catalog:defaultStockCatalogFixture};
  return undefined;
 });
});

test("Tauri pending start 遇普通提交前恢复拒绝仍可确认旧 authority 运行", { timeout: 10000 }, async () => {
  let finishResume!: (value: unknown) => void;
  const enqueues: unknown[] = [];
  await withTauriHost(async host => {
    const starting = host.start(() => {});
    await assert.rejects(host.load({}), /候选校验失败/);
    finishResume(null);
    await starting;
    await host.submitIntent({ Cancel: { code: "600101", id: 7 } });
    assert.deepEqual(enqueues, [{ sessionId: "session-1", generation: "1", intent: { Cancel: { code: 3, id: 7 } } }]);
  }, (command, args) => {
    if (command === "resume_session") return new Promise(resolve => { finishResume = resolve; });
    if (command === "restore_session") return Promise.reject("候选校验失败");
    if (command === "enqueue") enqueues.push(args);
    return undefined;
  });
});

test("Tauri 分时均价经 IPC 校验响应并拒绝换档后的迟到结果", { timeout: 10000 }, async () => {
  let finish!: (value: unknown) => void;
  await withTauriHost(async (host) => {
    const pending = host.calculateIntradayAverage({ turnoverCents: "1000", tradeCount: 1, volumeShares: 10 });
    const rejected = assert.rejects(pending, /过期/);
    await host.load({});
    finish({ turnover_cents: "1000", volume_shares: 10 });
    await rejected;
    assert.deepEqual(await host.calculateIntradayAverageCurve({ seriesKey: "x", samples: [{ turnoverCents: "1000", tradeCount: 1, volumeShares: 10 }] }), [{ turnoverCents: "1000", volumeShares: 10 }]);
  }, (command) => {
    if (command === "calculate_intraday_average") return new Promise((resolve) => { finish = resolve; });
    if (command === "calculate_intraday_average_curve") return { series_key: "x", results: [{ turnover_cents: "1000", volume_shares: 10 }] };
    return undefined;
  });
});

test("Tauri 分时均价拒绝与输入不一致的响应", { timeout: 10000 }, async () => {
  await withTauriHost(async (host) => {
    await assert.rejects(host.calculateIntradayAverage({ turnoverCents: "1000", tradeCount: 1, volumeShares: 10 }), /不一致/);
    await assert.rejects(host.calculateIntradayAverageCurve({ seriesKey: "x", samples: [] }), /series_key/);
  }, (command) => {
    if (command === "calculate_intraday_average") return { turnover_cents: "999", volume_shares: 10 };
    if (command === "calculate_intraday_average_curve") return { series_key: "wrong", results: [] };
    return undefined;
  });
});

test("Tauri 本人交割查询经 actor 命令且拒绝旧 generation", { timeout: 10000 }, async () => {
  let finish!: (value: unknown) => void;
  await withTauriHost(async (host) => {
    const pending = host.queryPersonalTradeConfirmations();
    const rejected = assert.rejects(pending, /过期/);
    await host.load({});
    finish({ generation: "1", value: [] });
    await rejected;
  }, (command) => {
    if (command === "host_history_query") return new Promise((resolve) => { finish = resolve; });
    return undefined;
  });
});


test("Tauri 查询能力通过应用层门禁", { timeout: 10000 }, async () => {
  await withTauriHost(async (host) => {
    const { createServer } = await import("vite");
    const vite = await createServer({ root: fileURLToPath(new URL("../..", import.meta.url)), configFile: false, appType: "custom", server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
    try {
      const { actionsFor } = await vite.ssrLoadModule("/src/app/market-runtime-gate.test-support.tsx") as typeof import("../app/market-runtime-gate.test-support.tsx");
      const actions = actionsFor(host);
      assert.deepEqual(await actions.queryPersonalTradeConfirmations(), []);
      assert.deepEqual(await actions.calculateIntradayAverage({ turnoverCents: "1000", tradeCount: 1, volumeShares: 10 }), { turnoverCents: "1000", volumeShares: 10 });
    } finally { await vite.close(); }
  }, (command) => {
    if (command === "host_history_query") return { generation: "1", value: [] };
    if (command === "calculate_intraday_average") return { turnover_cents: "1000", volume_shares: 10 };
    return undefined;
  });
});

test("Tauri 同代旧 lease 的延迟包不按当前 lease 确认", { timeout: 10000 }, async () => {
  const acknowledgements: unknown[] = [];
  const baseline = { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01", working_orders: [], publication_ordinal: "0" };
  await withTauriHost(async host => {
    const updates: unknown[] = [];
    await host.start(update => { updates.push(update); });
    await host.refreshBaseline();
    const count = updates.length;
    await emit("engine-event", { session_id: "session-1", timeline_id: "timeline-1", observer_lease: "1", publication_ordinal: "100", update: {} });
    await setImmediate();
    assert.equal(updates.length, count);
    assert.deepEqual(acknowledgements, []);
  }, (command, args) => {
    if (command === "engine_baseline") return baseline;
    if (command === "engine_ack_observer") acknowledgements.push(args);
    return undefined;
  });
});

test("Tauri 重同步基线保留已丢包的归档 blocked 故障", { timeout: 10000 }, async () => {
  let reads = 0;
  const failure = { code: "DAY_END_ARCHIVE_FAILED", where: "session.authority.save_day_end", message: "日界已提交，归档阻塞", recoverable: true,
    context: { operation: "saveDayEnd", generation: "1", tick: 1, seq: 42, day: 1 } };
  await withTauriHost(async host => {
    const failures: string[] = [];
    await host.start(() => {}, value => { failures.push(value.message); });
    await host.refreshBaseline();
    assert.deepEqual(failures, [failure.message]);
  }, command => {
    if (command !== "engine_baseline") return undefined;
    reads += 1;
    return { ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01", working_orders: [], publication_ordinal: "0", ...(reads > 1 ? { failure } : {}) };
  });
});

 test("已提交恢复回执损坏也必须阻断旧代写入", { timeout: 10000 }, async () => {
  const enqueues: unknown[] = [];
  await withTauriHost(async host => {
    await assert.rejects(host.load({}));
    await assert.rejects(host.submitIntent({ Cancel: { code: "600101", id: 7 } }), /baseline.*失效/);
    assert.equal(enqueues.length, 0);
  }, (command, args) => {
    if (command === "restore_session") return Promise.reject({ replacement: {}, failure: {}, timeline_id: "timeline-2" });
    if (command === "enqueue") enqueues.push(args);
    return undefined;
  });
});


test("Tauri 运行中的 restore prepare 拒绝不暂停旧 owner，也不补发恢复命令", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    await host.start(() => true);
    const visible = host.snapshot();
    calls.length = 0;
    await assert.rejects(host.load({}), /候选校验失败/);
    assert.equal(host.snapshot(), visible);
    assert.deepEqual(calls, ["restore_session"]);
    await host.stop();
    assert.deepEqual(calls, ["restore_session", "pause_session"]);
  }, command => command === "restore_session" ? Promise.reject("候选校验失败") : undefined);
});


test("Tauri restore 的新故障状态在消费者拒绝之前安装，重订阅不重放旧代故障", { timeout: 10000 }, async () => {
  await withTauriHost(async (host, calls) => {
    const seen: string[] = [];
    await host.start(update => update.generation !== "2", failure => seen.push(failure.code));
    assert.deepEqual(seen, ["DAY_END_ARCHIVE_FAILED"]);
    await assert.rejects(host.load({}), /消费者拒绝/);
    const previous = seen.length;
    await host.start(() => true, failure => seen.push(failure.code));
    assert.equal(seen.length, previous);
    assert.equal(calls.filter(command => command === "pause_session").length, 0);
  }, command => command === "engine_baseline" ? {
    ...catalogWireFixture(snapshot), snapshot, generation: "1", timeline_id: "timeline-1", civil_date: "2030-01-01",
    failure: { code: "DAY_END_ARCHIVE_FAILED", where: "session.authority.save_day_end", message: "旧代归档失败", recoverable: true, context: {operation:"saveDayEnd",generation:"1",tick:0,seq:42,day:0} },
  } : undefined);
});

test("Tauri 倍速用 JSON 可传输的枚举，拒绝不完整的宿主统计", async () => {
  const requests: unknown[] = [];
  await withTauriHost(async host => {
    await host.setSpeed(Infinity);
    await host.setSpeed(2);
    await assert.rejects(host.readSpeedMetrics(), /必须包含 requested/);
    assert.deepEqual(requests, [
      { sessionId: "session-1", speed: "Fastest" },
      { sessionId: "session-1", speed: { Fixed: 2 } },
      { sessionId: "session-1" },
    ]);
  }, (command, args) => {
    if (command === "set_speed" || command === "speed_metrics") requests.push(args);
  });
});

test("Tauri 公开报告分页与详情在读档后使用新 generation", async () => {
  const requests: unknown[] = [];
  const query = { company_id: 3, cursor: null, page_size: 10 };
  const page = { reports: [], next_cursor: null };
  await withTauriHost(async host => {
    assert.equal(host.capabilities.publicCompanyReports, true);
    assert.deepEqual({ ...await host.queryPublicReports!(query) }, { reports: [], next_cursor: null });
    await host.load({});
    assert.deepEqual({ ...await host.queryPublicReports!(query) }, { reports: [], next_cursor: null });
    await assert.rejects(host.publicReportById!("7"), /报告|report/i);
    assert.deepEqual(requests, [
      { sessionId: "session-1", generation: "1", query },
      { sessionId: "session-1", generation: "2", query },
      { sessionId: "session-1", generation: "2", id: "7" },
    ]);
  }, (command, args) => {
    if (command === "public_reports" || command === "public_report_by_id") {
      requests.push(args);
      return { value: command === "public_reports" ? page : null };
    }
  });
});

test("Tauri Channel 接收 SMG1 v1 二进制 TickBatch 帧并严格报告损坏帧", { timeout: 10000 }, async () => {
  const { BINARY_KIND_TICK_BATCH_ENVELOPE, BINARY_KIND_TICK_TIMESERIES, BINARY_MAGIC, BINARY_VERSION } = await import("./protocol/binary.ts");
  let capturedChannelToken: string | null = null;
  const acks: unknown[] = [];

  // 构造最小合法的 SMG1 v1 TickTimeseriesPayload（5 个空 map，每个 map count = 0）
  const emptyTs = new Uint8Array(6 + 5 * 4);
  emptyTs.set(BINARY_MAGIC, 0);
  emptyTs[4] = BINARY_VERSION;
  emptyTs[5] = BINARY_KIND_TICK_TIMESERIES;

  const metaJson = new TextEncoder().encode(JSON.stringify({
    observer_lease: "1",
    session_id: "session-1",
    timeline_id: "timeline-1",
    publication_ordinal: "1",
    update: {
      TickBatch: {
        frames: [{ tick: 1, facts: [], timeseries_payload: null, seq_from: 42, seq_to: 42 }],
        runtime_snapshot: null,
      },
    },
  }));
  const frameBuf = new ArrayBuffer(6 + 4 + metaJson.byteLength + 4 + 4 + emptyTs.byteLength);
  const view = new DataView(frameBuf);
  const out = new Uint8Array(frameBuf);
  out.set(BINARY_MAGIC, 0);
  view.setUint8(4, BINARY_VERSION);
  view.setUint8(5, BINARY_KIND_TICK_BATCH_ENVELOPE);
  let pos = 6;
  view.setUint32(pos, metaJson.byteLength, true); pos += 4;
  out.set(metaJson, pos); pos += metaJson.byteLength;
  view.setUint32(pos, 1, true); pos += 4;
  view.setUint32(pos, emptyTs.byteLength, true); pos += 4;
  out.set(emptyTs, pos);

  await withTauriHost(async (host) => {
    assert.ok(capturedChannelToken !== null && capturedChannelToken.startsWith("__CHANNEL__:"), "create_session 必须携带 onEvent Channel 令牌");
    const callbackId = Number(capturedChannelToken.slice("__CHANNEL__:".length));
    const internals = (window as unknown as { __TAURI_INTERNALS__: { runCallback: (id: number, data: unknown) => void } }).__TAURI_INTERNALS__;

    const updates: unknown[] = [];
    const failures: { code: string }[] = [];
    await host.start((u) => { updates.push(u); return true; }, (f) => { failures.push(f); });
    updates.length = 0;

    // 投递合法二进制 TickBatch 帧
    internals.runCallback(callbackId, { index: 0, message: frameBuf });
    await setImmediate();
    assert.equal(failures.length, 0);
    assert.equal(updates.length, 1);
    assert.equal(acks.length, 1);

    // 投递魔数损坏的二进制帧，必须显式上报 TAURI_EVENT_PROTOCOL
    const corrupted = new Uint8Array([0x00, 0x01, 0x02, 0x03, 0x04, 0x05]).buffer;
    internals.runCallback(callbackId, { index: 1, message: corrupted });
    await setImmediate();
    assert.equal(failures.length, 1);
    assert.equal(failures[0]!.code, "TAURI_EVENT_PROTOCOL");
  }, (command, args) => {
    if (command === "create_session") {
      const recordArgs = args as Record<string, unknown>;
      capturedChannelToken = typeof recordArgs.onEvent === "string"
        ? recordArgs.onEvent
        : (recordArgs.onEvent as { toJSON?: () => string } | undefined)?.toJSON?.() ?? null;
      return "session-1";
    }
    if (command === "engine_ack_observer") {
      acks.push(args);
      return null;
    }
  });
});
