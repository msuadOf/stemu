import assert from "node:assert/strict";
import { test } from "vitest";
import { drain, fixture, setup } from "./worker-host-w1.test-support.ts";
import { commandDayEndArchiveFixture } from "../app/command-host-test-fixture.ts";
import { WasmDocumentMemoryOwner } from "./wasm-document-memory-owner.ts";
const MiB = 1024 ** 2;
import { createEngineSupervisor } from "./engine-supervisor.ts";

for (const invalid of [undefined, {}, { onSpawnFailure: null }, { onSpawnFailure: 7 }]) {
  test(`W1 在分配资源前拒绝无效 onSpawnFailure ${JSON.stringify(invalid)}`, { timeout: 10000 }, async () => {
    const f = fixture();
    try {
      // 显式传 undefined 用来检查运行时调用者；fixture 的缺省 sink 不参与本用例。
      f.launch(invalid);
      await drain();
      if (f.outcome.status === "pending") { f.baseline(); await drain(); }
      assert.equal(f.outcome.status, "rejected", "缺少必需 sink 必须显式拒绝");
      assert.equal(f.workers.length, 0, "拒绝必须早于 new Worker");
      assert.equal(f.channels.length, 0, "拒绝必须早于 MessageChannel");
    } finally { await f.cleanup(); }
  });
}

test("W1 transport 首次传唯一控制端，业务 init 直传 setup，ACK 后 create 只传 seed", { timeout: 10000 }, async () => {
  const f = fixture();
  try {
    f.launch(); await drain();
    const transport = f.workers[0].sent[0];
    assert.equal(transport.type, "bindPrimaryTransport");
    assert.ok(transport.dataPort instanceof MessagePort);
    assert.ok(transport.controlPort instanceof MessagePort);
    assert.deepEqual(Object.keys(transport).sort(), ["controlPort", "dataPort", "instanceId", "type"]);
    assert.equal(transport.instanceId, f.controllers[0].sent[0].instanceId);
    assert.deepEqual(f.workers[0].transfers[0], [transport.dataPort, transport.controlPort]);
    const init = f.workers[0].sent[1];
    assert.equal(init.type, "init");
    assert.deepEqual(init.setup, setup, "MessagePort 克隆后仍是同一份 setup 值");
    assert.equal(Object.hasOwn(init, "controlPort"), false);
    assert.deepEqual(f.workers[0].transfers[1], []);
    assert.equal(f.configured, 1, "ready 必须依赖真实 MessageChannel configured ACK");
    assert.deepEqual(f.workers[0].sent.find((message) => message.type === "create"), { type: "create", seed: 42n });
    assert.equal(f.workers[0].sent.filter((message) => Object.hasOwn(message, "controlPort")).length, 1);
  } finally { await f.cleanup(); }
});

test("W1 main 初始化总 deadline 在首次 bootstrap post 前已登记", { timeout: 10000 }, async () => {
  let timerExistsAtPost = false;
  const f = fixture({ beforeInitPost: (clock) => { timerExistsAtPost = [...clock.tasks.values()].some((task) => task.at === 120000); } });
  try { f.launch(); await drain(); assert.equal(timerExistsAtPost, true); }
  finally { await f.cleanup(); }
});

for (const kind of ["post", "channel"] as const) {
  test(`W1 ${kind} 失败立即清理刚构造的 engine`, { timeout: 10000 }, async () => {
    const f = fixture(kind === "post" ? { initError: new Error("bootstrap post 失败") } : { channelError: true });
    try {
      f.launch(); await drain();
      if (f.outcome.status === "pending") { f.baseline(); await drain(); }
      assert.equal(f.outcome.status, "rejected");
      assert.equal(f.workers[0].terminations, 1, "不得留下尚未 resolve 的 engine");
      assert.equal(f.clock.tasks.size, 0, "失败必须取消初始化 timer");
      assert.equal(f.workers[0].listenerCount(), 0, "失败必须撤除本人监听器");
    } finally { await f.cleanup(); }
  });
}

test("W1 dispose 取消初始化完成后所有本人监听器和 timer", { timeout: 10000 }, async () => {
  const f = fixture();
  try {
    f.launch(); await drain(); f.ingress(); f.baseline(); await drain();
    f.ack(f.workers[1], 1); await drain();
    assert.equal(f.outcome.status, "fulfilled");
    if (f.outcome.status !== "fulfilled") throw new Error("fixture 未完成初始化");
    await f.outcome.host.dispose();
    assert.ok(f.workers.every((worker) => worker.terminations === 1));
    assert.ok(f.workers.every((worker) => worker.listenerCount() === 0), "dispose 不能留下 host message/error listener");
    assert.equal(f.clock.tasks.size, 0);
    assert.ok(f.channels.every((channel) => (f.portCloses.get(channel.port1) ?? 0) > 0));
  } finally { await f.cleanup(); }
});


test("W1 fixture 控制项：真实 MessageChannel 完成 substrate/ACK 往返才发 ready", { timeout: 10000 }, async () => {
  const f = fixture();
  let supervisor: ReturnType<typeof createEngineSupervisor> | undefined;
  try {
    const engine = new Worker(new URL("./wasm-worker.ts", import.meta.url));
    const ready: unknown[] = [];
    engine.addEventListener("message", (event) => { ready.push(event.data); });
    supervisor = createEngineSupervisor({ primary: engine, createChildWorker: () => { throw new Error("控制项禁止 child"); }, onFatalFailure: (failure) => { throw new Error(failure.message); }, onSpawnFailure: (failure) => { throw new Error(failure.message); } });
    assert.equal(f.configured, 0);
    supervisor.bootstrapPrimary({ type: "init", setup });
    await drain();
    assert.equal(f.configured, 1); assert.deepEqual(ready, [{ type: "initializationProgress", phase: "engine" }, { type: "ready" }]);
    assert.doesNotThrow(() => supervisor!.assertConfigured());
    assert.ok(f.configuredSubstrate);
    assert.notEqual(f.configuredSubstrate.memory, f.substrate.memory, "真实 clone 为 main 产生独立 wrapper");
    new Int32Array(f.configuredSubstrate.memory.buffer)[30] = 45;
    assert.equal(f.words[30], 45, "不同 wrapper 仍共享同一 memory 数据");
  } finally { supervisor?.dispose(); await f.cleanup(); }
});

test("W1 dispose 收回仍在 bootstrap 的 child 和在途 query", { timeout: 10000 }, async () => {
  const f = fixture();
  try {
    f.launch(); await drain(); f.ingress(); f.baseline(); await drain(); f.ack(f.workers[1], 1); await drain();
    const result = f.readOutcome(); assert.equal(result.status, "fulfilled");
    if (result.status !== "fulfilled") throw new Error("fixture 初始化失败");
    const query = result.host.civilDate!();
    const rejected = assert.rejects(query, /销毁|取消|关闭/);
    f.spawn(); await drain();
    assert.equal(f.workers.length, 3, "fixture 必须实际创建 engine/ingress/child");
    await assert.rejects(result.host.dispose(), (error: unknown) => {
      assert.ok(error instanceof AggregateError);
      assert.match(String((error.cause as { release: unknown }).release), /quiescence|停止 grow/);
      return true;
    }); await rejected;
    assert.ok(f.workers.every((worker) => worker.terminations === 1));
    assert.ok(f.workers.every((worker) => worker.listenerCount() === 0));
    assert.equal(f.clock.tasks.size, 0);
  } finally { await f.cleanup(/最终释放事实未知/); }
});

for (const initial of ["create", "restoreInitial"] as const) {
  test(`W1 重复 ready 不打断启动，${initial} 只发送一次`, { timeout: 10000 }, async () => {
    const f = fixture();
    try {
      if (initial === "create") f.launch();
      else {
        const owner = new WasmDocumentMemoryOwner({
          readCapacity: () => ({ kind: "enforced-capacity", initialPages: 1024, maximumPages: 4096, liveUpperBoundBytes: 256 * MiB }),
        });
        f.launch({ onSpawnFailure() {}, initialArchive: commandDayEndArchiveFixture(), memoryAdmissionTicket: owner.admit() });
      }
      await drain();
      const engine = f.workers[0];
      assert.deepEqual(engine.sent.filter(message => ["create", "restoreInitial"].includes(String(message.type))), initial === "create" ? [{ type: "create", seed: 42n }] : [{ type: "restoreInitial" }]);
      assert.equal(f.outcome.status, "pending", "初始化尚未完成");
      engine.dataPort!.postMessage({ type: "ready" });
      await drain();
      assert.equal(f.outcome.status, "pending");
      assert.equal(engine.sent.filter(message => message.type === initial).length, 1);
      assert.equal(engine.terminations, 0);
    } finally { await f.cleanup(); }
  });
}

test("预演开始、日终围栏和交付均等待当前 generation 的归档确认", async () => {
  const f = fixture();
  try {
    f.launch(); await drain(); f.ingress(); f.baseline(); await drain();
    f.ack(f.workers[1], 1); await drain();
    if (f.outcome.status !== "fulfilled") throw new Error("fixture 未完成初始化");
    const host = f.outcome.host;
    for (const [operation, action] of [
      [host.beginInitialization, "begin"], [host.waitCheckpointIdle, undefined], [host.commitInitialization, "commit"],
    ] as const) {
      assert.ok(operation);
      let acknowledged = false;
      const pending = operation.call(host).then(() => { acknowledged = true; });
      await drain();
      const request = f.workers[0].sent.at(-1)!;
      assert.equal(request.type, "archiveFence");
      assert.equal(request.initialization, action);
      assert.equal(request.generation, 1);
      assert.equal(acknowledged, false);
      f.workers[0].emit({ type: "archiveFenced", requestId: request.requestId, generation: 1 });
      await drain();
      await pending;
      assert.equal(acknowledged, true);
    }
  } finally { await f.cleanup(); }
});
