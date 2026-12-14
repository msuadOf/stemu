import assert from "node:assert/strict";
import { test } from "vitest";
import { checkSplitPlan, decideSplit, nextSliceLots, outcomeMatches, remainingLots, type SplitJob } from "./split-order.ts";

function job(patch: Partial<SplitJob> = {}, plan: Partial<SplitJob["plan"]> = {}): SplitJob {
  return {
    id: 1, submittedLots: 0, submissions: 0, status: "running", nextSecond: 10, awaitingOutcome: false, message: "",
    plan: { code: "600101", side: "Buy", totalLots: 10, sliceLots: 3, intervalSeconds: 5, waitForWorking: false, pricing: { priceMode: "fixed", priceText: "10.00", orderKind: "limit" }, ...plan },
    ...patch,
  };
}

test("拆单表单只接受正整数手，每笔不大于总量，间隔至少 1 游戏秒", { timeout: 10000 }, () => {
  assert.deepEqual(checkSplitPlan({ totalText: " 10 ", sliceText: "3", intervalSeconds: 5 }), { ok: true, totalLots: 10, sliceLots: 3, intervalSeconds: 5 });
  assert.equal(checkSplitPlan({ totalText: "0.5", sliceText: "1", intervalSeconds: 5 }).ok, false);
  assert.deepEqual(checkSplitPlan({ totalText: "0", sliceText: "1", intervalSeconds: 5 }), { ok: false, field: "total", message: "拆单总量须为正整数手；零股请用普通委托一次卖出" });
  assert.equal((checkSplitPlan({ totalText: "5", sliceText: "6", intervalSeconds: 5 }) as { field: string }).field, "slice");
  assert.equal((checkSplitPlan({ totalText: "5", sliceText: "", intervalSeconds: 5 }) as { field: string }).field, "slice");
  assert.equal((checkSplitPlan({ totalText: "5", sliceText: "1", intervalSeconds: 0.5 }) as { field: string }).field, "interval");
  assert.equal((checkSplitPlan({ totalText: "99999999999999999999", sliceText: "1", intervalSeconds: 5 }) as { field: string }).field, "total");
});

test("最后一笔只提交剩余量，不超出总量", { timeout: 10000 }, () => {
  assert.equal(nextSliceLots(job()), 3);
  assert.equal(nextSliceLots(job({ submittedLots: 9 })), 1);
  assert.equal(remainingLots(job({ submittedLots: 12 })), 0);
  assert.deepEqual(decideSplit(job({ submittedLots: 9 }), { nowSecond: 10, workingCount: 0, busy: false }), { kind: "submit", lots: 1 });
});

test("未到游戏时间、提交中、暂停或已完成都不提交", { timeout: 10000 }, () => {
  assert.equal(decideSplit(job(), { nowSecond: 9.9, workingCount: 0, busy: false }).kind, "wait-time");
  assert.equal(decideSplit(job(), { nowSecond: 10, workingCount: 0, busy: true }).kind, "wait-time");
  assert.equal(decideSplit(job({ status: "paused" }), { nowSecond: 99, workingCount: 0, busy: false }).kind, "idle");
  assert.equal(decideSplit(job({ submittedLots: 10 }), { nowSecond: 99, workingCount: 0, busy: false }).kind, "idle");
});

test("等待挂单模式：回执未到、活动挂单存在或未同步时暂缓", { timeout: 10000 }, () => {
  const waiting = { waitForWorking: true };
  assert.equal(decideSplit(job({ awaitingOutcome: true }, waiting), { nowSecond: 10, workingCount: 0, busy: false }).kind, "wait-outcome");
  assert.deepEqual(decideSplit(job({}, waiting), { nowSecond: 10, workingCount: 2, busy: false }), { kind: "wait-working", count: 2 });
  assert.equal(decideSplit(job({}, waiting), { nowSecond: 10, workingCount: null, busy: false }).kind, "wait-sync");
  assert.deepEqual(decideSplit(job({}, waiting), { nowSecond: 10, workingCount: 0, busy: false }), { kind: "submit", lots: 3 });
  // 不等待模式只按游戏时间推进，与定时自动一致。
  assert.deepEqual(decideSplit(job({ awaitingOutcome: true }), { nowSecond: 10, workingCount: 3, busy: false }), { kind: "submit", lots: 3 });
});

test("回执按股票匹配；带方向的回执还需方向一致", { timeout: 10000 }, () => {
  assert.equal(outcomeMatches(job(), { kind: "accepted", code: "600101", side: "Buy" }), true);
  assert.equal(outcomeMatches(job(), { kind: "accepted", code: "600101", side: "Sell" }), false);
  assert.equal(outcomeMatches(job(), { kind: "rejected", code: "600101" }), true);
  assert.equal(outcomeMatches(job(), { kind: "traded", code: "002156" }), false);
});
