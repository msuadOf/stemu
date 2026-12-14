import assert from "node:assert/strict";
import { test } from "vitest";
import { QuickTrading } from "./quick-trading.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import type { Snapshot, Intent } from "../types/engine.ts";

function snapshot(tick = 0, cash = "20000000"): Snapshot {
  return { tick, seq: tick, day: 0, phase: "Continuous", mirror_origin: { authority_epoch: 1, install_sequence: 2, source_tick: tick, source_generation: 0, day_end_stage: "tick", non_tick_revision: 0, mirror_phase: "Continuous" }, markets: {
    "600101": { last_price: "1000", last_close: "1000", best_bid: "999", best_ask: "1000", bids: [["999", 100]], asks: [["1000", 100]] },
  }, accounts: { 0: { cash, reserved_cash: "0", positions: { "600101": { qty: 1000, t1_locked: 0, invested_cents: "1000000", recovered_cents: "0" } }, reserved_sell_qty: {} } }, daily_candles: {}, active_daily_candles: {} };
}
function fixture(options: { allowed?: () => boolean; fail?: () => boolean } = {}) {
  let current = snapshot(); const submitted: Intent[] = [];
  const trading = new QuickTrading({ setup: () => DEFAULT_SETUP, snapshot: () => current, autoAllowed: options.allowed ?? (() => true), submit: async (intent: Intent) => { if (options.fail?.()) throw new Error("宿主断开"); submitted.push(intent); } });
  const at = (tick: number, observation?: Parameters<QuickTrading["advance"]>[1], cash?: string) => { current = snapshot(tick, cash); return trading.advance(current, observation); };
  return { trading, submitted, at };
}
const qty = (intent: Intent) => ("PlaceLimit" in intent ? intent.PlaceLimit.qty : "PlaceMarket" in intent ? intent.PlaceMarket.qty : -1);

test("拆单按游戏秒逐笔提交整手，最后一笔取剩余量后完成", { timeout: 10000 }, async () => {
  const f = fixture();
  f.trading.edit("600101", "Buy", { priceMode: "fixed", priceText: "10.00" });
  const job = f.trading.startSplit({ code: "600101", side: "Buy", totalText: "5", sliceText: "2", intervalSeconds: 3, waitForWorking: false });
  assert.equal(job.status, "running");
  await f.at(1); assert.deepEqual(f.submitted.map(qty), [200]);
  await f.at(2); assert.equal(f.submitted.length, 1);
  await f.at(4); assert.deepEqual(f.submitted.map(qty), [200, 200]);
  await f.at(7); assert.deepEqual(f.submitted.map(qty), [200, 200, 100]);
  const done = f.trading.splitJobs()[0]!;
  assert.equal(done.status, "completed");
  assert.equal(done.submittedLots, 5);
  await f.at(20); assert.equal(f.submitted.length, 3);
  assert.deepEqual(f.submitted[0], { PlaceLimit: { code: "600101", side: "Buy", qty: 200, price: { Fixed: "1000" } } });
});

test("创建时冻结价格方式，之后修改委托票面不影响任务", { timeout: 10000 }, async () => {
  const f = fixture();
  f.trading.edit("600101", "Sell", { priceMode: "fixed", priceText: "10.10" });
  f.trading.startSplit({ code: "600101", side: "Sell", totalText: "2", sliceText: "1", intervalSeconds: 1, waitForWorking: false });
  f.trading.edit("600101", "Sell", { priceMode: "fixed", priceText: "9.00", orderKind: "market" });
  await f.at(1);
  assert.deepEqual(f.submitted, [{ PlaceLimit: { code: "600101", side: "Sell", qty: 100, price: { Fixed: "1010" } } }]);
});

test("非法计划显式拒绝，不创建任务", { timeout: 10000 }, () => {
  const f = fixture();
  assert.throws(() => f.trading.startSplit({ code: "600101", side: "Buy", totalText: "1.5", sliceText: "1", intervalSeconds: 1, waitForWorking: false }), /正整数手/);
  assert.equal(f.trading.splitJobs().length, 0);
});

test("资金不足时任务保持执行并显示原因，下个间隔再试；暂停行情不下单", { timeout: 10000 }, async () => {
  let allowed = true;
  const f = fixture({ allowed: () => allowed });
  f.trading.edit("600101", "Buy", { priceMode: "fixed", priceText: "10.00" });
  f.trading.startSplit({ code: "600101", side: "Buy", totalText: "4", sliceText: "2", intervalSeconds: 2, waitForWorking: false });
  await f.at(1, undefined, "100");
  assert.equal(f.submitted.length, 0);
  const job = f.trading.splitJobs()[0]!;
  assert.equal(job.status, "running");
  assert.match(job.message, /可用资金不足/);
  allowed = false;
  await f.at(5);
  assert.equal(f.submitted.length, 0);
  allowed = true;
  await f.at(6);
  assert.deepEqual(f.submitted.map(qty), [200]);
});

test("宿主提交失败不计入已提交量，并显示失败原因", { timeout: 10000 }, async () => {
  let fail = true;
  const f = fixture({ fail: () => fail });
  f.trading.startSplit({ code: "600101", side: "Sell", totalText: "2", sliceText: "1", intervalSeconds: 1, waitForWorking: false });
  await f.at(1);
  assert.equal(f.trading.splitJobs()[0]!.submittedLots, 0);
  assert.match(f.trading.splitJobs()[0]!.message, /宿主断开/);
  fail = false;
  await f.at(2);
  assert.equal(f.trading.splitJobs()[0]!.submittedLots, 1);
});

test("等待挂单模式：未见回执或仍有同向挂单时暂缓，回执且挂单清空后继续", { timeout: 10000 }, async () => {
  const f = fixture();
  f.trading.startSplit({ code: "600101", side: "Sell", totalText: "3", sliceText: "1", intervalSeconds: 1, waitForWorking: true });
  await f.at(1, { facts: [], workingOrders: [] });
  assert.equal(f.submitted.length, 1);
  await f.at(3, { facts: [], workingOrders: [] });
  assert.equal(f.submitted.length, 1);
  assert.match(f.trading.splitJobs()[0]!.message, /引擎回执/);
  await f.at(4, { facts: [{ kind: "accepted", code: "600101", side: "Sell" }], workingOrders: [{ code: "600101", side: "Sell" }] });
  assert.equal(f.submitted.length, 1);
  assert.match(f.trading.splitJobs()[0]!.message, /活动挂单/);
  await f.at(5, { facts: [], workingOrders: [{ code: "600101", side: "Buy" }] });
  assert.equal(f.submitted.length, 2);
  await f.at(6, { facts: [{ kind: "traded", code: "600101" }], workingOrders: null });
  assert.equal(f.submitted.length, 2);
  assert.match(f.trading.splitJobs()[0]!.message, /同步/);
});

test("暂停、恢复、停止与移除；重置会话清空拆单任务", { timeout: 10000 }, async () => {
  const f = fixture();
  const job = f.trading.startSplit({ code: "600101", side: "Sell", totalText: "3", sliceText: "1", intervalSeconds: 1, waitForWorking: false });
  f.trading.pauseSplit(job.id);
  await f.at(1); assert.equal(f.submitted.length, 0);
  f.trading.resumeSplit(job.id);
  await f.at(2); assert.equal(f.submitted.length, 1);
  f.trading.stopSplit(job.id);
  await f.at(9); assert.equal(f.submitted.length, 1);
  assert.equal(f.trading.splitJobs()[0]!.status, "stopped");
  assert.throws(() => f.trading.resumeSplit(job.id), /已停止/);
  f.trading.removeSplit(job.id);
  assert.equal(f.trading.splitJobs().length, 0);
  assert.throws(() => f.trading.pauseSplit(job.id), /不存在/);
  f.trading.startSplit({ code: "600101", side: "Sell", totalText: "3", sliceText: "1", intervalSeconds: 1, waitForWorking: false });
  f.trading.reset();
  assert.equal(f.trading.splitJobs().length, 0);
});

test("执行中的任务不能直接移除", { timeout: 10000 }, () => {
  const f = fixture();
  const job = f.trading.startSplit({ code: "600101", side: "Sell", totalText: "3", sliceText: "1", intervalSeconds: 1, waitForWorking: false });
  assert.throws(() => f.trading.removeSplit(job.id), /先停止/);
});
