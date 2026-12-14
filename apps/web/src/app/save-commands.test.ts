import assert from "node:assert/strict";
import { DEFAULT_COMPANY_DRAFT } from "../config/company-default-preset.ts";
import { parseNewGameFeatureSupport } from "../host/new-game-features.ts";
import { test } from "vitest";
import { sessionRestorePolicy } from "../host/session-startup.ts";
import { createSaveCommands, type SaveCommandPorts } from "./useSaveCommands.ts";
import { InitialSaveSource, SessionReplacementGate } from "../save/session-replacement.ts";
import { DayEndPersistence } from "../save/day-end-persistence.ts";
import { PlayerOrderRefreshGate } from "../components/player-orders.ts";
import { SpeedMetricsRequestGate } from "../host/speed.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { commandHostFixture, commandDayEndArchiveFixture } from "./command-host-test-fixture.ts";
import type { StrictSaveEnvelope } from "../save/schema/root.ts";
import type { SessionSetup } from "../types/engine.ts";

function deferred<Value>() { let resolve!: (value: Value) => void; const promise = new Promise<Value>((done) => { resolve = done; }); return { promise, resolve }; }
function fixture(archive = commandDayEndArchiveFixture()) {
  const calls: string[] = [], notices: string[] = [];
  const host = commandHostFixture({ load: async () => { calls.push("load"); }, refreshBaseline: async () => { calls.push("baseline"); },
    day: () => 3 });
  let setup: SessionSetup | null = null;
  const ports: SaveCommandPorts = {
    isSharedMarket: false, restorePolicy: sessionRestorePolicy({ kind: "tauri" }),
    hostRef: { current: host }, initialSaveSourceRef: { current: new InitialSaveSource<StrictSaveEnvelope>() }, dayEndPersistenceRef: { current: new DayEndPersistence() },
    autoOrderMgrRef: { current: null }, sessionReplacementGateRef: { current: new SessionReplacementGate() }, saveSelectionGenerationRef: { current: 0 },
    dayEndFileTargetRef: { current: null }, playerOrderRefreshGateRef: { current: new PlayerOrderRefreshGate() },
    speedMetricsLoadInProgressRef: { current: false }, speedMetricsRequestGateRef: { current: new SpeedMetricsRequestGate() },
    fatalHostErrorRef: { current: (value) => { calls.push(`fatal:${String(value)}`); } },
    activeSetup: DEFAULT_SETUP, startDateDraft: "2031-02-03", priceCageEnabledDraft: false, floatAllocationDraft: DEFAULT_SETUP.float_allocation, reportFrequencyDraft: "Quarterly", companyDraft: DEFAULT_COMPANY_DRAFT,
    newGameFeatures: parseNewGameFeatureSupport({
      company_system_simple: { status: "supported" },
      company_system_simulation: { status: "supported" },
      dividend_tax_flat_withholding: { status: "supported" },
      dividend_tax_ashare_individual: { status: "supported" },
      dividend_tax_exempt: { status: "supported" },
      rights_offering: { status: "supported" },
      issuer_repurchase: { status: "supported" },
      monthly_reports: { status: "supported" },
    }),
    loadFromFile: async beforeRead => { await beforeRead?.(); return archive; }, selectDayEndFileTarget: async () => ({ write: async () => { calls.push("file-write"); } }),
    getQuickArchive: () => ({ load: async () => archive }), resetMarketHistory: () => { calls.push("history"); },
    configureMarketTiming: setup => { assert.deepEqual(setup, archive.setup); calls.push("timing"); },
    refreshPlayerOrders: async () => { calls.push("orders-refresh"); }, clearPlayerOrders: () => { calls.push("orders-clear"); },
    setNotice: (value) => { notices.push(value); }, setError: (value) => { calls.push(`error:${String(value)}`); }, setReady: (value) => { calls.push(`ready:${value}`); },
    pendingSessionNoticeRef: { current: null },
    setSessionSetup: (value) => { assert.equal(typeof value, "object"); setup = typeof value === "function" ? value(DEFAULT_SETUP) : value; calls.push("session-setup"); },
    setActiveSetup: setup => { assert.deepEqual(setup, archive.setup); calls.push("active-setup"); },
    setStartDateDraft: date => { assert.equal(date, archive.setup.start_date); calls.push("date-draft"); },
    setPriceCageEnabledDraft: enabled => { assert.equal(enabled, archive.setup.config.price_cage_enabled); calls.push("cage-draft"); },
    setFloatAllocationDraft: allocation => { assert.deepEqual(allocation, archive.setup.float_allocation); calls.push("allocation-draft"); },
    setInitialAllocation: () => {},
    setStartDateError: (value) => { calls.push(`date-error:${String(value)}`); }, setSpeedMetricsPollingGeneration: (value) => { calls.push(`poll:${value}`); },
    setSpeedMetrics: (value) => { calls.push(`metrics:${value}`); }, setSpeedMetricsError: (value) => { calls.push(`metrics-error:${value}`); },
  };
  return { calls, notices, archive, host, ports, commands: createSaveCommands(ports), setup: () => setup };
}

// 同步各编辑字段的顺序互不影响，读档确认、旧请求失效和订单刷新之间有明确的先后关系。
function assertRestored(calls: string[], load: "load" | "load-retried", poll: number) {
  const before = [`poll:${poll}`, "metrics:null", "metrics-error:null"];
  const after = [`poll:${poll + 1}`, "timing", "active-setup", "date-draft", "cage-draft", "allocation-draft", "history", "orders-clear", "orders-refresh"];
  const boundary = calls.indexOf(load);
  assert.notEqual(boundary, -1);
  assert.deepEqual(calls.slice(0, boundary).sort(), before.sort());
  assert.deepEqual(calls.slice(boundary + 1).sort(), after.sort());
  assert.ok(calls.indexOf("timing") < calls.indexOf("history"));
  assert.ok(calls.indexOf("orders-clear") < calls.indexOf("orders-refresh"));
}

test("共享市场拒绝读取浏览器快速槽，但保留明确选择文件的入口", async () => {
  const f = fixture();
  f.ports.isSharedMarket = true;
  f.ports.restorePolicy = sessionRestorePolicy({ kind: "remote", baseUrl: "http://localhost" });
  f.ports.getQuickArchive = () => { throw new Error("共享市场不得读取本地快速槽"); };
  const commands = createSaveCommands(f.ports);
  await commands.load();
  assert.deepEqual(f.calls, []);
  assert.match(f.notices.at(-1)!, /Server.*日终档案/);
  assert.equal(f.ports.saveSelectionGenerationRef.current, 0);

  await commands.loadFile();
  assert.equal(f.calls.filter(call => call === "load").length, 1);
});

test("快速槽读档等权威存储提交，首次日终不会误报无存档", { timeout: 10000 }, async () => {
  const f = fixture(), committed = deferred<void>(), entered = deferred<void>();
  let loaded: StrictSaveEnvelope | null = null;
  f.ports.getQuickArchive = () => ({ load: async () => {
    entered.resolve();
    await committed.promise;
    return f.archive;
  } });
  f.host.load = async slot => { loaded = slot as StrictSaveEnvelope; };
  const loading = createSaveCommands(f.ports).load();
  await entered.promise;
  assert.equal(loaded, null);
  assert.match(f.notices[0], /正在读取.*等待.*写入/);
  committed.resolve();
  await loading;
  assert.equal(loaded, f.archive);
});

test("权威存储读失败不会载入旧快速槽，授权文件写入失败不阻断快槽重试", { timeout: 10000 }, async () => {
  const f = fixture();
  const before = f.ports.dayEndPersistenceRef.current;
  before.install("current");
  const writing = before.completed("current", Promise.resolve(f.archive), async () => {
    throw new Error("授权副本写入失败");
  });
  const witnessed = assert.rejects(writing, /授权副本写入失败/);
  let attempts = 0;
  f.ports.getQuickArchive = () => ({ load: async () => {
    if (++attempts === 1) throw new Error("快速槽读取失败");
    return f.archive;
  } });
  const commands = createSaveCommands(f.ports);
  await commands.load();
  assert.equal(f.calls.includes("load"), false);
  assert.match(f.notices.at(-1)!, /读档失败.*快速槽读取失败/);
  await Promise.all([witnessed, commands.load()]);
  assert.equal(attempts, 2);
  assert.match(f.notices.at(-1)!, /已读档/);
});

test("等待权威快槽时拒绝重复读档，替换宿主后不安装旧存档", { timeout: 10000 }, async () => {
  const f = fixture(), commit = deferred<void>(), entered = deferred<void>();
  f.ports.getQuickArchive = () => ({ load: async () => {
    entered.resolve(); await commit.promise; return f.archive;
  } });
  const queue = f.ports.dayEndPersistenceRef.current;
  queue.install("old");
  const commands = createSaveCommands(f.ports);
  const loading = commands.load();
  await entered.promise;
  await commands.load();
  assert.match(f.notices.at(-1)!, /上一项读档.*尚未结束/);
  f.ports.hostRef.current = commandHostFixture();
  f.ports.sessionReplacementGateRef.current.invalidate();
  queue.install("new");
  const noticesBeforeReplacement = [...f.notices];
  commit.resolve();
  await loading;
  assert.deepEqual(f.calls, []);
  assert.deepEqual(f.notices, noticesBeforeReplacement);
  assert.equal(await queue.completed("new", Promise.resolve(f.archive), async () => {}), true);
});

test("保存仅提示日终政策；文件入口仅授权目标，不生成或写入日内存档", async () => {
  const f = fixture(); await f.commands.noticeSavePolicy(); await f.commands.selectFile();
  assert.match(f.notices[0], /日内不写档/); assert.match(f.notices[1], /已授权.*日终/);
  assert.deepEqual(f.calls, []); assert.ok(f.ports.dayEndFileTargetRef.current); assert.equal(f.ports.saveSelectionGenerationRef.current, 1);
});
test("旧文件选择响应不能替换共享目标；取消明确提示且不清除既有目标", async () => {
  const f = fixture(), selection = deferred<Awaited<ReturnType<SaveCommandPorts["selectDayEndFileTarget"]>>>();
  const original = { write: async () => {} }; f.ports.dayEndFileTargetRef.current = original;
  f.ports.selectDayEndFileTarget = () => selection.promise;
  const selecting = createSaveCommands(f.ports).selectFile(); f.ports.saveSelectionGenerationRef.current++; selection.resolve({ write: async () => {} }); await selecting;
  assert.equal(f.ports.dayEndFileTargetRef.current, original); assert.deepEqual(f.notices, []);
  f.ports.selectDayEndFileTarget = async () => null; await createSaveCommands(f.ports).selectFile();
  assert.equal(f.ports.dayEndFileTargetRef.current, original); assert.match(f.notices.at(-1)!, /已取消选择/);
});
test("快速槽与文件 load 共用宿主/metrics 令牌；成功只更新当前 Shell setup 和历史", async () => {
  for (const kind of ["load", "loadFile"] as const) {
    const f = fixture(); const currentMetrics = f.ports.speedMetricsRequestGateRef.current.capture();
    const refresh = f.ports.playerOrderRefreshGateRef.current.next();
    f.host.load = async (slot) => {
      assert.equal(slot, f.archive); assert.equal(f.ports.speedMetricsLoadInProgressRef.current, true);
      assert.equal(f.ports.speedMetricsRequestGateRef.current.isCurrent(currentMetrics), false);
      assert.equal(f.ports.playerOrderRefreshGateRef.current.isCurrent(refresh), false); f.calls.push("load");
    };
    await f.commands[kind]();
    assertRestored(f.calls, "load", 1);
    assert.equal(f.setup(), null); assert.equal(f.ports.speedMetricsLoadInProgressRef.current, false);
    assert.match(f.notices.at(-1)!, /第 4 个交易日/); assert.ok(f.ports.sessionReplacementGateRef.current.begin() !== null);
  }
});
test("日终读档成功清除旧局初始分配，不拿读档后的持仓重算开局", async () => {
  for (const kind of ["load", "loadFile"] as const) {
    const f = fixture();
    const clears: unknown[] = [];
    f.ports.setInitialAllocation = (value) => { clears.push(value); };
    f.host.initialAllocation = async () => { throw new Error("读档不查询开局分配"); };
    await createSaveCommands(f.ports)[kind]();
    assert.deepEqual(clears, [null]);
  }
});
test("load 失败先同步权威基线；同步失败升级 fatal；旧宿主响应不能回写 setup", async () => {
  const f = fixture(); f.host.load = async () => { throw new Error("恢复失败"); }; await f.commands.load();
  assert.equal(f.calls.includes("baseline"), true); assert.match(f.notices.at(-1)!, /读档失败.*恢复失败/);
  f.host.refreshBaseline = async () => { throw new Error("同步失败"); }; await f.commands.loadFile();
  assert.ok(f.calls.some((value) => /fatal:文件读档后权威基线同步失败.*同步失败/.test(value)));
  const g = fixture(), pending = deferred<StrictSaveEnvelope | null>(), entered = deferred<void>();
  g.ports.getQuickArchive = () => ({ load: () => { entered.resolve(); return pending.promise; } });
  const loading = createSaveCommands(g.ports).load();
  await entered.promise;
  g.ports.hostRef.current = null; pending.resolve(g.archive); await loading;
  assert.deepEqual(g.calls, []); assert.equal(g.notices.length, 1); assert.match(g.notices[0], /^正在读取/);
});
test("恢复入口等待旧日终写入屏障，选择首次读档源并请求重建；不调用当前 host.load", async () => {
  const f = fixture(), committed = deferred<void>(), entered = deferred<void>();
  const queue = f.ports.dayEndPersistenceRef.current; queue.install("1");
  const writing = queue.completed("1", Promise.resolve(f.archive), async () => { entered.resolve(); await committed.promise; }); await entered.promise;
  const recovering = f.commands.recoverFromFile(); await Promise.resolve(); await Promise.resolve();
  assert.equal(f.setup(), null); assert.deepEqual(f.calls, []);
  committed.resolve(); await recovering; await writing;
  assert.deepEqual(f.calls, ["orders-clear", "error:null", "ready:false", "session-setup"]);
  assert.deepEqual(f.setup(), f.archive.setup); assert.equal(await f.ports.initialSaveSourceRef.current.read(async () => null), f.archive);
});

test("文件读档与错误恢复传入提交屏障，读取前不取消当前日终写入", { timeout: 10000 }, async () => {
  for (const kind of ["loadFile", "recoverFromFile"] as const) {
    const f = fixture(), commit = deferred<void>(), entered = deferred<void>();
    const queue = f.ports.dayEndPersistenceRef.current; queue.install("current");
    let reads = 0;
    const writing = queue.completed("current", Promise.resolve(f.archive), async (_slot, current) => {
      entered.resolve(); await commit.promise;
      assert.equal(current(), true);
    });
    await entered.promise;
    f.ports.loadFromFile = async beforeRead => {
      assert.equal(typeof beforeRead, "function");
      await beforeRead!(); reads++; return f.archive;
    };
    const loading = createSaveCommands(f.ports)[kind]();
    await Promise.resolve(); await Promise.resolve();
    assert.equal(reads, 0); assert.deepEqual(f.calls, []);
    commit.resolve(); await Promise.all([writing, loading]);
    assert.equal(reads, 1);
    assert.equal(f.calls.some(call => call === (kind === "loadFile" ? "load" : "session-setup")), true);
  }
});
test("新局日期错误不进入替换；合法新局只请求重建并保留价格笼子草稿", async () => {
  const f = fixture(); f.ports.startDateDraft = "不存在日期"; await createSaveCommands(f.ports).newGame();
  assert.match(f.calls[0], /date-error:/); assert.equal(f.setup(), null); assert.equal(f.ports.saveSelectionGenerationRef.current, 0);
  f.calls.length = 0; f.ports.startDateDraft = "2031-02-03"; await createSaveCommands(f.ports).newGame();
  assert.deepEqual(f.calls, ["date-error:null", "orders-clear", "error:null", "ready:false", "session-setup"]);
  assert.equal(f.ports.pendingSessionNoticeRef.current, "已按 2031-02-03 创建新模拟会话");
  assert.match(f.notices.at(-1)!, /^正在创建新模拟会话/);
  assert.equal(f.setup()?.start_date, "2031-02-03"); assert.equal(f.setup()?.config.price_cage_enabled, false);
  assert.deepEqual(f.setup()?.float_allocation, f.ports.floatAllocationDraft);
  let reads = 0; assert.equal(await f.ports.initialSaveSourceRef.current.read(async () => { reads++; return f.archive; }), null); assert.equal(reads, 0);
});

test("月报排期未选时新局显式拒绝，不进入替换；选定排期后写入新局设置", { timeout: 10000 }, async () => {
  const f = fixture(); f.ports.reportFrequencyDraft = "Monthly"; await createSaveCommands(f.ports).newGame();
  assert.equal(f.setup(), null); assert.equal(f.ports.saveSelectionGenerationRef.current, 0);
  assert.match(f.notices.at(-1)!, /新游戏设置不完整：请明确选择月报排期/);
  const monthly = { Monthly: { schedule: { Preset: { preset: "TenthDayEvening", delay: "None" } } } } as const;
  f.ports.reportFrequencyDraft = monthly; await createSaveCommands(f.ports).newGame();
  assert.deepEqual(f.setup()?.report_frequency, monthly);
});

test("新局使旧日终写入失效，并等待写入退出后才请求重建", { timeout: 10000 }, async () => {
  const f = fixture(), commit = deferred<void>(), entered = deferred<void>();
  const queue = f.ports.dayEndPersistenceRef.current; queue.install("old");
  let written = false;
  const writing = queue.completed("old", Promise.resolve(f.archive), async (_slot, current) => {
    entered.resolve(); await commit.promise;
    if (!current()) return false;
    written = true;
  });
  await entered.promise;
  const replacing = f.commands.newGame();
  await Promise.resolve(); await Promise.resolve();
  assert.equal(f.setup(), null);
  assert.deepEqual(f.calls, ["date-error:null"]);
  commit.resolve();
  assert.equal(await writing, false); await replacing;
  assert.equal(written, false);
  assert.equal(f.setup()?.start_date, "2031-02-03");
  assert.equal(await f.ports.initialSaveSourceRef.current.read(async () => f.archive), null);
});

test("快速槽与文件 load 失败释放替换屏障和 metrics 状态，同一入口可以重新读档", async () => {
  for (const kind of ["load", "loadFile"] as const) {
    const f = fixture();
    const previousMetrics = f.ports.speedMetricsRequestGateRef.current.capture();
    f.host.load = async () => { f.calls.push("load-failed"); throw new Error("日终存档恢复失败"); };

    await f.commands[kind]();

    assert.deepEqual(f.calls, ["poll:1", "metrics:null", "metrics-error:null", "load-failed", "poll:2", "baseline"]);
    assert.equal(f.ports.speedMetricsLoadInProgressRef.current, false);
    assert.equal(f.ports.speedMetricsRequestGateRef.current.isCurrent(previousMetrics), false);
    assert.match(f.notices.at(-1)!, /读档失败.*日终存档恢复失败/);
    assert.equal(f.setup(), null);

    f.calls.length = 0;
    f.host.load = async (slot) => { assert.equal(slot, f.archive); f.calls.push("load-retried"); };
    await f.commands[kind]();
    assertRestored(f.calls, "load-retried", 3);
    assert.match(f.notices.at(-1)!, /第 4 个交易日/);
  }
});

test("读档失败后的 baseline 同步期间更换宿主，晚到的同步错误不影响新会话", async () => {
  for (const kind of ["load", "loadFile"] as const) {
    const f = fixture();
    const entered = deferred<void>(), baseline = deferred<void>();
    f.host.load = async () => { throw new Error("旧会话恢复失败"); };
    f.host.refreshBaseline = async () => {
      f.calls.push("baseline-pending");
      entered.resolve();
      await baseline.promise;
      throw new Error("旧会话同步失败");
    };

    const loading = f.commands[kind]();
    await entered.promise;
    const noticesBeforeReplacement = [...f.notices];
    const replacementHost = commandHostFixture();
    f.ports.hostRef.current = replacementHost;
    f.ports.sessionReplacementGateRef.current.invalidate();
    const replacementGeneration = f.ports.sessionReplacementGateRef.current.begin();
    assert.notEqual(replacementGeneration, null);
    baseline.resolve();
    await loading;

    assert.deepEqual(f.calls, ["poll:1", "metrics:null", "metrics-error:null", "poll:2", "baseline-pending"]);
    assert.deepEqual(f.notices, noticesBeforeReplacement);
    assert.equal(f.ports.hostRef.current, replacementHost);
    assert.equal(f.ports.sessionReplacementGateRef.current.isCurrent(replacementGeneration!), true);
    assert.equal(f.ports.speedMetricsLoadInProgressRef.current, false);
  }
});


test("读档提交后恢复运行失败仍安装新时间配置，提交前失败保持旧配置", { timeout: 10000 }, async () => {
  for (const kind of ["load", "loadFile"] as const) {
    const f = fixture({ ...commandDayEndArchiveFixture(), setup: { ...DEFAULT_SETUP, ticks_per_day: 30, auction_ticks: 9, closing_auction_ticks: 3 } });
    let installed: SessionSetup | null = null;
    f.ports.configureMarketTiming = setup => { installed = setup; f.calls.push("timing"); };
    f.host.load = async (_slot, onRestored) => { onRestored?.(); throw new Error("提交后的恢复运行失败"); };
    await createSaveCommands(f.ports)[kind]();
    assert.equal(installed, f.archive.setup);
    assert.equal(f.calls.includes("active-setup"), true);
    assert.equal(f.calls.filter(call => call === "timing").length, 1);
    assert.equal(f.calls.includes("baseline"), true);
    assert.match(f.notices.at(-1)!, /读档失败.*提交后的恢复运行失败/);
  }
});

test("WASM快速槽与文件读档冻结实际X后请求整实例替换，不调用旧host.load或报恢复成功", { timeout: 10000 }, async () => {
  for (const operation of ["load", "loadFile"] as const) {
    const f = fixture(); f.ports.restorePolicy = sessionRestorePolicy({ kind: "wasm" });
    f.host.load = async () => { throw new Error("WASM禁止在旧Memory中load"); };
    f.host.refreshBaseline = async () => { throw new Error("未改变旧实例无需同步基线"); };
    await createSaveCommands(f.ports)[operation]();
    assert.equal(f.ports.initialSaveSourceRef.current.hasExplicitSelection(), true);
    assert.equal(await f.ports.initialSaveSourceRef.current.read(async () => { throw new Error("不得替换已选X"); }), f.archive);
    assert.deepEqual(f.setup(), f.archive.setup); assert.notEqual(f.setup(), f.archive.setup);
    assert.equal(f.calls.includes("session-setup"), true); assert.equal(f.calls.includes("ready:false"), true);
    assert.equal(f.calls.includes("history"), false); assert.equal(f.calls.includes("active-setup"), false);
    assert.equal(f.notices.some((notice) => /已读档|已从文件读档/.test(notice)), false);
  }
});

test("WASM读取失败或取消不消费选择、不换局、不调用旧Memory load", { timeout: 10000 }, async () => {
  for (const operation of ["load", "loadFile"] as const) {
    const f = fixture(); f.ports.restorePolicy = sessionRestorePolicy({ kind: "wasm" });
    f.ports.getQuickArchive = () => ({ load: async () => { throw new Error("读取实际X失败"); } });
    f.ports.loadFromFile = async () => null;
    await createSaveCommands(f.ports)[operation]();
    assert.equal(f.setup(), null); assert.equal(f.ports.initialSaveSourceRef.current.hasExplicitSelection(), false);
    assert.equal(f.calls.includes("load"), false); assert.equal(f.calls.includes("baseline"), false);
    assert.equal(f.calls.includes("ready:false"), false);
    assert.match(f.notices.at(-1)!, operation === "load" ? /读取实际X失败/ : /取消/);
  }
});
