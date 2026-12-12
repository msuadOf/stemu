import { mirrorOrigin, market, dailyCandle } from "./protocol-test-fixtures.ts";
import { catalogWireFixture } from "./catalog-test-fixture.ts";
import assert from "node:assert/strict";
import { test, vi, afterEach } from "vitest";
import { createRemoteHost } from "./remote-host.ts";
import type { SessionSetup, Intent } from "../types/engine.ts";

const options = { timeout: 10000 };
const baseline = JSON.stringify({ Baseline: { ...catalogWireFixture({ seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: { "3": market() }, accounts: {}, daily_candles: { "3": [] }, active_daily_candles: { "3": dailyCandle() } }), timeline_generation: 1, snapshot: { seq: 0, tick: 0, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(0), markets: { "3": market() }, accounts: {}, daily_candles: { "3": [] }, active_daily_candles: { "3": dailyCandle() } }, civil_date: "2030-01-02", public_revision: 0, public_report_ids: [] } });

async function fixture(loadResponse?: () => Promise<Response>, typedRestore = false, lookup?: (url: URL, init?: RequestInit) => Promise<Response>) {
  const sockets: WebSocket[] = [];
  const sent: string[][] = [];
  const requests: { url: string; init: RequestInit | undefined }[] = [];
  const protocols: string[][] = [];
  const fetchFn = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input);
    requests.push({ url, init });
    if (lookup && (url.endsWith("/api/load") || url.includes("/api/restore-operations/"))) return lookup(new URL(url), init);
    if (url.endsWith("/api/load") && loadResponse !== undefined) {
      if (typedRestore) assert.equal(new Headers(init?.headers).get("x-session-restore-outcome"), "commit-receipt-v1");
      return loadResponse();
    }
    if (url.endsWith("/api/new")) return Response.json({ session_id: "s", session_token: "owner-token" });
    if (url.includes("host-capabilities")) return Response.json({ npcDecisionDiagnostics: false, ...(lookup ? { restoreLookupInstance: "s" } : {}), ...(typedRestore ? { restoreOutcome: "commit-receipt-v1" } : {}) });
    if (url.includes("/api/speed?")) return Response.json({ requested: { mode: "fixed", multiplier: 1 }, running: false, actual_multiplier: 0, sample_duration_ms: 0, sample_ticks: 0 });
    return new Response(null);
  }) as typeof fetch;
  const host = await createRemoteHost({} as SessionSetup, 1n, { fetchFn, webSocketFactory(url, offered) {
    assert.equal(new URL(url).searchParams.has("token"), false);
    protocols.push(offered);
    const messages: string[] = [];
    sent.push(messages);
    const socket = { readyState: 1, close() {}, send(message: string) { messages.push(message); }, onmessage: null, onclose: null, onerror: null } as unknown as WebSocket;
    sockets.push(socket);
    return socket;
  } });
  const receive = (index: number, data: string) => sockets[index].onmessage!({ data } as MessageEvent);
  return { host, sockets, sent, requests, protocols, receive };
}

test("浏览器 WS 凭据不进入 URL，speed GET 携带同一会话授权", options, async () => {
  const context = await fixture();
  await context.host.start(() => {});
  assert.deepEqual(context.protocols[0], ["stock-game", "stock-game.auth.6f776e65722d746f6b656e"]);
  await context.host.readSpeedMetrics();
  const speed = context.requests.find(({ url }) => url.includes("/api/speed?"));
  assert.equal(new Headers(speed!.init!.headers).get("authorization"), "Bearer owner-token");
  await context.host.dispose();
});

for (const sendFails of [false, true]) {
  test(`暂存基线后丢弃增量时，${sendFails ? "重发失败同时拒绝读档和刷新" : "读档与刷新共用重新请求的基线"}`, options, async () => {
    let acknowledge!: (response: Response) => void;
    const response = new Promise<Response>(resolve => { acknowledge = resolve; });
    const context = await fixture(() => response, true);
    const first = JSON.parse(baseline).Baseline;
    const replacement = { ...first, timeline_generation: 2 };
    let restores = 0;
    const observations: Array<[string, number, number]> = [];
    try {
      await context.host.start(update => {
        if (update.type === "baseline") observations.push([update.generation, update.snapshot.tick, restores]);
      });
      context.receive(0, baseline);
      const loaded = context.host.load({}, () => { restores++; });
      const refreshing = context.host.refreshBaseline();
      const completed = Promise.all([loaded, refreshing]);
      const sendError = new Error("第二次 Resync 发送失败");
      if (sendFails) {
        const socket = context.sockets[0];
        const send = socket.send.bind(socket);
        socket.send = message => {
          send(message);
          if (message === '{"Resync":{}}') throw sendError;
        };
      }
      void completed.catch(() => {});
      const resyncs = () => context.sent[0].filter(message => message === '{"Resync":{}}').length;
      assert.equal(resyncs(), 1);
      context.receive(0, JSON.stringify({ Baseline: replacement }));
      context.receive(0, JSON.stringify({ PublisherFrame: {
        timeline_generation: 2, civil_date: "2030-01-02", public_revision: 0,
        update: { TickBatch: { frames: [{ tick: 1, seq_to: 1 }] } },
      } }));
      acknowledge(Response.json({ outcome: "committed", replacement: { previous_generation: "1", generation: "2" } },
        { headers: { "x-session-restore-outcome": "committed" } }));
      await new Promise<void>(resolve => setImmediate(resolve));

      assert.equal(resyncs(), 2, "被丢弃的基线必须发出第二次 Resync");
      assert.deepEqual(observations, [["1", 0, 0]]);
      await assert.rejects(context.host.setSpeed(2), /读档尚未取得/);
      if (sendFails) {
        const outcomes = await Promise.allSettled([loaded, refreshing]);
        for (const outcome of outcomes) {
          assert.equal(outcome.status, "rejected");
          assert.strictEqual(outcome.reason, sendError);
        }
        return;
      }
      context.receive(0, JSON.stringify({ Baseline: { ...replacement, snapshot: { ...first.snapshot, tick: 1, seq: 1 } } }));
      await completed;
      assert.deepEqual(observations, [["1", 0, 0], ["2", 1, 1]]);
      await context.host.setSpeed(2);
      assert.equal(resyncs(), 2);
    } finally { await context.host.dispose(); }
  });
}

test("暂停继续不重送旧 baseline，pull 持续请求并忽略旧 socket error", options, async () => {
  const context = await fixture();
  const updates: unknown[] = [];
  await context.host.start((update) => { updates.push(update); });
  context.receive(0, baseline);
  await context.host.stop();
  await context.host.start((update) => { updates.push(update); });
  assert.equal(updates.length, 1);
  context.host.setDeliveryMode!("pull");
  context.sockets[0].onerror!({} as Event);
  context.receive(1, baseline);
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(context.sent[1].filter((message) => message.includes("GetFrame")).length, 1);
  context.receive(1, JSON.stringify({ FrameEmpty: {} }));
  await new Promise((resolve) => setTimeout(resolve, 25));
  assert.ok(context.sent[1].filter((message) => message.includes("GetFrame")).length >= 2);
  await context.host.dispose();
});

test("dispose 与切换 delivery 为已发送写请求提供结果未知出口", options, async () => {
  for (const action of ["dispose", "delivery"] as const) {
    const context = await fixture();
    await context.host.start(() => {});
    context.receive(0, baseline);
    const pending = context.host.submitIntent({ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1000" }, qty: 100 } } as Intent);
    const rejection = assert.rejects(pending, /结果未知/);
    if (action === "dispose") await context.host.dispose();
    else context.host.setDeliveryMode!("pull");
    await rejection;
    await context.host.dispose();
  }
});

test("并发 refresh 与内部 ResyncRequired 共享请求，不遗失原 waiter", options, async () => {
  const context = await fixture();
  await context.host.start(() => {});
  context.receive(0, baseline);
  const first = context.host.refreshBaseline!();
  const second = context.host.refreshBaseline!();
  context.receive(0, JSON.stringify({ ResyncRequired: { reason: "lagged", missed: null } }));
  assert.equal(context.sent[0].filter((message) => message.includes("Resync")).length, 1);
  context.receive(0, baseline);
  await Promise.all([first, second]);
  await context.host.dispose();
});

test("意外断线自动取新权威 baseline，迟到旧 socket 消息不能污染恢复", options, async () => {
  const context = await fixture();
  const updates: unknown[] = [];
  await context.host.start((update) => { updates.push(update); });
  context.receive(0, baseline);
  context.sockets[0].onclose!({} as CloseEvent);
  await new Promise((resolve) => setTimeout(resolve, 150));
  assert.equal(context.sockets.length, 2);
  context.sockets[0].onerror!({} as Event);
  context.receive(0, baseline);
  assert.equal(updates.length, 1);
  context.receive(1, baseline);
  assert.equal(updates.length, 2);
  await context.host.dispose();
});

test("已中断的写请求迟到 queued 不冒充完成，不关闭同 socket 的重同步连接", options, async () => {
  const context = await fixture();
  const failures: unknown[] = [];
  await context.host.start(() => {}, (failure) => failures.push(failure));
  context.receive(0, baseline);
  const command = context.host.submitIntent({ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1000" }, qty: 100 } } as Intent);
  const rejected = assert.rejects(command, /结果未知/);
  const refreshing = context.host.refreshBaseline!();
  await rejected;
  context.receive(0, JSON.stringify({ CommandQueued: { request_id: 1 } }));
  assert.equal(failures.length, 0);
  context.receive(0, baseline);
  await refreshing;
  await context.host.dispose();
});

test("无入队确认的写请求在 5000ms 结果未知，真实未发送的 ID 仍协议失败", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const fixtureContext = await fixture();
  const failures: unknown[] = [];
  await fixtureContext.host.start(() => {}, (failure) => failures.push(failure));
  fixtureContext.receive(0, baseline);
  const command = fixtureContext.host.submitIntent({ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1000" }, qty: 100 } } as Intent);
  const rejected = assert.rejects(command, /5000ms.*结果未知/);
  vi.advanceTimersByTime(5000);
  await rejected;
  fixtureContext.receive(0, JSON.stringify({ CommandQueued: { request_id: 1 } }));
  assert.equal(failures.length, 0);
  fixtureContext.receive(0, JSON.stringify({ CommandQueued: { request_id: 999 } }));
  assert.equal(failures.length, 1);
  await fixtureContext.host.dispose();
});

test("连续三次自动恢复失败后显式 fatal，不无限重连", { timeout: 10000 }, async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const fixtureContext = await fixture();
  const failures: unknown[] = [];
  await fixtureContext.host.start(() => {}, (failure) => failures.push(failure));
  fixtureContext.receive(0, baseline);
  for (const [index, delay] of [[0, 100], [1, 200], [2, 400]] as const) {
    fixtureContext.sockets[index].onclose!({} as CloseEvent);
    vi.advanceTimersByTime(delay);
  }
  assert.equal(fixtureContext.sockets.length, 4);
  fixtureContext.sockets[3].onclose!({} as CloseEvent);
  assert.equal(failures.length, 1);
  vi.advanceTimersByTime(10000);
  assert.equal(fixtureContext.sockets.length, 4);
  await fixtureContext.host.dispose();
});

test("应用层同步拒绝 baseline 后关闭当前连接并拒绝 waiter，不覆盖原 failure", options, async () => {
  const context = await fixture();
  const failures: unknown[] = [];
  await context.host.start(() => false, (failure) => failures.push(failure));
  const refreshing = context.host.refreshBaseline!();
  const rejected = assert.rejects(refreshing, /应用层拒绝.*结果未知/);
  context.receive(0, baseline);
  await rejected;
  assert.equal(failures.length, 0);
  await assert.rejects(context.host.submitIntent({ PlaceLimit: { code: "600101", side: "Buy", price: { Fixed: "1000" }, qty: 100 } } as Intent), /尚未完成权威基线同步/);
  await context.host.dispose();
});

test("启动拒绝读档缓存 baseline 时返回失败且不请求 running true", options, async () => {
  const context = await fixture();
  const loaded = context.host.load({});
  await new Promise((resolve) => setImmediate(resolve));
  context.receive(0, baseline);
  await loaded;
  await assert.rejects(context.host.start(() => false), /应用层拒绝.*启动未确认/);
  assert.equal(context.requests.some(({ url }) => url.endsWith("/api/running")), false);
  await context.host.dispose();
});

test("远程新 generation baseline 先于HTTP读档响应时，先通知恢复配置再交付", options, async () => {
  let acknowledge!: (response: Response) => void;
  const response = new Promise<Response>(resolve => { acknowledge = resolve; });
  const context = await fixture(() => response, true);
  let restored = false;
  const observations: boolean[] = [];
  await context.host.start(update => { if (update.generation === "2") observations.push(restored); });
  context.receive(0, baseline);
  try {
    const loaded = context.host.load({}, () => { restored = true; });
    const newBaseline = baseline.replace('"timeline_generation":1', '"timeline_generation":2');
    context.receive(0, newBaseline);
    acknowledge(Response.json({ outcome: "committed", replacement: { previous_generation: "1", generation: "2" } },
      { headers: { "x-session-restore-outcome": "committed" } }));
    await loaded;
    assert.deepEqual(observations, [true]);
  } finally { await context.host.dispose(); }
});

test("远程读档响应丢失后，其他控制端的新代基线仅供观察", options, async () => {
  const lost = new Error("响应丢失");
  let rejectResponse!: (error: Error) => void;
  const response = new Promise<Response>((_resolve, reject) => { rejectResponse = reject; });
  const context = await fixture(() => response, true);
  let restores = 0;
  const observations: Array<{ generation: string; restores: number }> = [];
  try {
    await context.host.start(update => { observations.push({ generation: update.generation, restores }); });
    context.receive(0, baseline);
    const rejected = assert.rejects(context.host.load({}, () => { restores++; }), (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.match(error.message, /提交结果未知/);
      assert.equal(error.cause, lost);
      return true;
    });
    const load = context.requests.find(({ url }) => url.endsWith("/api/load"));
    assert.ok(load?.init?.signal);

    const refreshing = context.host.refreshBaseline();
    // 另一控制端的提交推进代次，当前读档的 HTTP 请求仍在途。
    context.receive(0, baseline.replace('"timeline_generation":1', '"timeline_generation":2'));
    assert.equal(load.init.signal.aborted, false, "观察重同步不得取消读档回执");
    assert.deepEqual(observations, [{ generation: "1", restores: 0 }]);

    rejectResponse(lost);
    await rejected;
    await refreshing;
    assert.deepEqual(observations, [{ generation: "1", restores: 0 }, { generation: "2", restores: 0 }]);
    await assert.rejects(context.host.setSpeed(2), /读档尚未取得/);
    await assert.rejects(context.host.load({}, () => { restores++; }), /先刷新权威基线/);
    assert.equal(restores, 0);
    assert.equal(context.requests.filter(({ url }) => url.endsWith("/api/load")).length, 1);
    assert.equal(context.requests.some(({ url }) => url.endsWith("/api/speed")), false);
  } finally { await context.host.dispose(); }
});

test("远程读档结果未知时，同代基线不安装配置也不解除读档围栏", options, async () => {
  let restores = 0;
  let requests = 0;
  const context = await fixture(async () => {
    requests++;
    throw new Error("响应丢失");
  }, true);
  const generations: string[] = [];
  try {
    await context.host.start(update => { generations.push(update.generation); });
    context.receive(0, baseline);
    await assert.rejects(context.host.load({}, () => { restores++; }), /提交结果未知/);

    const refreshing = context.host.refreshBaseline();
    context.receive(0, baseline);
    await refreshing;
    assert.deepEqual(generations, ["1", "1"]);
    await assert.rejects(context.host.load({}, () => { restores++; }), /先刷新权威基线/);
    assert.equal(restores, 0);
    assert.equal(requests, 1, "同代基线不得放行第二次 HTTP 读档");
  } finally { await context.host.dispose(); }
});

test("远程读档明确未受理时配置不变并允许直接重试", options, async () => {
  let requests = 0;
  const context = await fixture(async () => {
    requests++;
    return Response.json({ code: "INVALID_SAVE", message: "请求未受理" }, {
      status: 400, headers: { "x-session-restore-outcome": "rejected" },
    });
  }, true);
  let restores = 0;
  await context.host.start(() => {});
  context.receive(0, baseline);
  try {
    await assert.rejects(context.host.load({}, () => { restores++; }), /HTTP 400.*请求未受理/);
    await assert.rejects(context.host.load({}, () => { restores++; }), /HTTP 400.*请求未受理/);
    assert.equal(requests, 2);
    assert.equal(restores, 0);
  } finally { await context.host.dispose(); }
});


for (const scenario of ["own", "superseded", "wrong-instance", "expired", "rejected", "forbidden-query"] as const) {
  test(`读档丢包后按本次操作重查：${scenario}`, options, async () => {
    let signalQuery!: () => void;
    const querying = new Promise<void>(resolve => { signalQuery = resolve; });
    let release!: () => void;
    const proceed = new Promise<void>(resolve => { release = resolve; });
    let posts = 0;
    let operation = "";
    const context = await fixture(undefined, true, async (url, init) => {
      if (init?.method === "POST") {
        posts++;
        const body = JSON.parse(String(init.body));
        assert.equal(body.instance_id, "s");
        operation = body.operation_id;
        assert.match(operation, /^[0-9a-f-]{36}$/);
        throw new Error("response lost");
      }
      assert.equal(url.pathname, "/api/restore-operations/" + operation);
      assert.equal(new Headers(init?.headers).get("authorization"), "Bearer owner-token");
      signalQuery();
      await proceed;
      if (scenario === "expired") return Response.json({}, { status: 404 });
      if (scenario === "forbidden-query") return Response.json({ error: "forbidden" }, { status: 403, headers: { "x-session-restore-outcome": "rejected" } });
      const outcome = scenario === "rejected" ? "rejected" : "committed";
      return Response.json({
        instance_id: scenario === "wrong-instance" ? "other" : "s", session_id: "s", operation_id: operation,
        digest: "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a",
        outcome, replacement: { previous_generation: "1", generation: "2" },
      }, { status: outcome === "rejected" ? 409 : 200, headers: { "x-session-restore-outcome": outcome } });
    });
    const observations: string[] = [];
    try {
      await context.host.start(update => { if (update.type === "baseline") observations.push(update.generation); });
      context.receive(0, baseline);
      const loaded = context.host.load({}, () => observations.push("config"));
      await querying;
      await assert.rejects(context.host.setSpeed(2), /读档尚未取得/);
      const generation = scenario === "superseded" ? 3 : 2;
      context.receive(0, JSON.stringify({ Baseline: { ...JSON.parse(baseline).Baseline, timeline_generation: generation } }));
      release();
      if (scenario === "own") {
        await loaded;
        assert.deepEqual(observations, ["1", "config", "2"]);
        await context.host.setSpeed(2);
      } else {
        await assert.rejects(loaded);
        assert.deepEqual(observations, ["1", String(generation)]);
        if (scenario === "rejected") await context.host.setSpeed(2);
        else await assert.rejects(context.host.setSpeed(2), /读档尚未取得/);
      }
      assert.equal(posts, 1);
    } finally { await context.host.dispose(); }
  });
}

function deferredResult<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

const emptySlotDigest = "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";
function operationReceipt(identity: object, outcome: "committed" | "rejected") {
  return Response.json({ digest: emptySlotDigest, ...identity, outcome,
    replacement: outcome === "committed" ? { previous_generation: "1", generation: "2" } : null },
  { status: outcome === "committed" ? 200 : 409, headers: { "x-session-restore-outcome": outcome } });
}

test("POST 409 身份错配只能重查，匹配的 GET 拒绝才允许重试", options, async () => {
  const querying = deferredResult<void>();
  const lookup = deferredResult<Response>();
  let identity = {};
  let posts = 0;
  const context = await fixture(undefined, true, async (_url, init) => {
    if (init?.method === "GET") {
      querying.resolve();
      return lookup.promise;
    }
    posts++;
    const { operation_id, instance_id, session_id } = JSON.parse(String(init?.body));
    identity = { operation_id, instance_id, session_id };
    return operationReceipt(posts === 1 ? { ...identity, operation_id: "other" } : identity, "rejected");
  });
  try {
    const load = context.host.load({});
    await Promise.race([querying.promise, load]);
    const rejected = assert.rejects(load, /确认本次读档被拒绝/);
    await assert.rejects(context.host.load({}), /尚未确认/);
    await assert.rejects(context.host.stop(), /读档尚未取得/);
    assert.equal(posts, 1);
    lookup.resolve(operationReceipt(identity, "rejected"));
    await rejected;
    await assert.rejects(context.host.load({}), /确认本次读档被拒绝/);
    assert.equal(posts, 2);
  } finally { await context.host.dispose(); }
});

test("配置安装抛错后重新连接并接受同代基线仍限制写入", options, async () => {
  let attempts = 0;
  const delivered: string[] = [];
  const context = await fixture(undefined, true, async (_url, init) => {
    const { operation_id, instance_id, session_id } = JSON.parse(String(init?.body));
    return operationReceipt({ operation_id, instance_id, session_id }, "committed");
  });
  try {
    const observe = (update: { type: string; generation?: string }) => {
      if (update.type === "baseline") delivered.push(update.generation!);
    };
    await context.host.start(observe);
    context.receive(0, baseline);
    const resync = deferredResult<void>();
    context.sockets[0].send = message => { if (message === '{"Resync":{}}') resync.resolve(); };
    const load = context.host.load({}, () => { attempts++; throw new Error("partial configuration"); });
    const rejected = assert.rejects(load);
    await Promise.race([resync.promise, load]);
    const replacement = JSON.stringify({ Baseline: { ...JSON.parse(baseline).Baseline, timeline_generation: 2 } });
    context.receive(0, replacement);
    await rejected;
    await assert.rejects(context.host.start(observe), /读档尚未取得/);
    context.receive(1, replacement);
    assert.deepEqual(delivered, ["1", "2"]);
    assert.equal(attempts, 1);
    await assert.rejects(context.host.setSpeed(2), /读档尚未取得/);
    await assert.rejects(context.host.load({}), /尚未确认/);
  } finally { await context.host.dispose(); }
});

test("本地序列化失败零请求，派发前明确未受理也可直接重试", options, async () => {
  const methods: string[] = [];
  const context = await fixture(undefined, true, async (_url, init) => {
    methods.push(init!.method!);
    return Response.json({ code: "INVALID_SAVE", message: "invalid slot" },
      { status: 400, headers: { "x-session-restore-outcome": "rejected" } });
  });
  try {
    await assert.rejects(context.host.load({ amount: 1n }));
    assert.deepEqual(methods, []);
    await assert.rejects(context.host.load({}), /未受理读档/);
    await assert.rejects(context.host.load({}), /未受理读档/);
    assert.deepEqual(methods, ["POST", "POST"]);
  } finally { await context.host.dispose(); }
});

afterEach(() => { vi.useRealTimers(); });
