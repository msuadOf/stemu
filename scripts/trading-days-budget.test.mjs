import test from "node:test";
import assert from "node:assert/strict";
import { runBoundedCommand } from "./run-with-deadline.mjs";
import { tradingDaysBudget } from "./trading-days-budget.mjs";

test("按采样区间计算繁忙程度，不受启动以来累计负载影响", { timeout: 10000 }, () => {
  const start = { idle: 100000, total: 200000 };
  assert.deepEqual(tradingDaysBudget(start, { idle: 100080, total: 200100 }), { testMs: 240000, batchMs: 300000 });
  assert.deepEqual(tradingDaysBudget(start, { idle: 100010, total: 200100 }), { testMs: 720000, batchMs: 780000 });
});

test("占用恰好八成采用繁忙预算，采样失效明确报错", { timeout: 10000 }, () => {
  const start = { idle: 0, total: 0 };
  assert.equal(tradingDaysBudget(start, { idle: 20, total: 100 }).testMs, 720000);
  assert.equal(tradingDaysBudget(start, { idle: 21, total: 100 }).testMs, 240000);
  assert.throws(() => tradingDaysBudget(start, start), /CPU/);
});

test("双日繁忙预算不能用于任意长验收命令", { timeout: 10000 }, () => {
  assert.throws(() => runBoundedCommand({ command: process.execPath, timeoutMs: 300001 }), /300000ms/);
});
