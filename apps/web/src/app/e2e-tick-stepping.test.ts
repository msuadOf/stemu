import assert from "node:assert/strict";
import { test } from "vitest";
import { stepOnceAcrossCivilBoundaryForE2E } from "./e2e-tick-stepping.ts";

test("受控步进在 30→31 日界先显式提交 civil 再继续", { timeout: 10000 }, async () => {
  const calls: string[] = [];
  let tick = 30;
  let boundaryRejected = false;
  const result = await stepOnceAcrossCivilBoundaryForE2E({
    async stepOnceForE2E() {
      calls.push(`step:${tick}`);
      if (tick === 30 && !boundaryRejected) {
        boundaryRejected = true;
        throw new Error("invalid save: fault[1294] []");
      }
      tick += 1;
      return tick;
    },
    async endCivilForE2E() {
      calls.push("end-civil");
    },
  });
  assert.equal(result, 31);
  assert.equal(tick, 31);
  assert.deepEqual(calls, ["step:30", "end-civil", "step:30"]);
});

test("非日界拒绝必须原样传播，不能自动提交 civil", { timeout: 10000 }, async () => {
  const failure = new Error("invalid save: fault[1295] []");
  let civilCalls = 0;
  await assert.rejects(stepOnceAcrossCivilBoundaryForE2E({
    async stepOnceForE2E() { throw failure; },
    async endCivilForE2E() { civilCalls += 1; },
  }), (error) => error === failure);
  assert.equal(civilCalls, 0);
});
