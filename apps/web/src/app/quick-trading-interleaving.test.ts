import assert from "node:assert/strict";
import { describe, test } from "vitest";
import { QuickTrading } from "./quick-trading.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import type { Snapshot } from "../types/engine.ts";

/**
 * 与 specs/tla/QuickTradingReservation.tla 一一对应的确定性异步交错一致性测试。
 * 穷举所有关键异步动作序列，验证真实 TypeScript 实现满足 TLA+ 安全不变量
 * NoZombieReservationWhenIdle：只要无在途 submit，且当前 tick 不等于任何历史预占创建 tick，
 * 本地可用资金必须严格回到引擎快照可用资金，绝不残留僵尸预占。
 */

const INITIAL_CASH = "200000";

function makeSnapshot(tick: number): Snapshot {
  return {
    tick,
    seq: tick,
    day: 0,
    phase: "Continuous",
    mirror_origin: {
      authority_epoch: 1,
      install_sequence: 2,
      source_tick: tick,
      source_generation: 0,
      day_end_stage: "tick",
      non_tick_revision: 0,
      mirror_phase: "Continuous",
    },
    markets: {
      "600101": {
        last_price: "1000",
        last_close: "1000",
        best_bid: "999",
        best_ask: "1000",
        bids: [["999", 100]],
        asks: [["1000", 100]],
      },
    },
    accounts: {
      0: {
        cash: INITIAL_CASH,
        reserved_cash: "0",
        positions: {
          "600101": { qty: 300, t1_locked: 0, invested_cents: "300000", recovered_cents: "0" },
        },
        reserved_sell_qty: {},
      },
    },
    daily_candles: {},
    active_daily_candles: {},
  };
}

type Action =
  | "StartSubmit"
  | "FinishSubmitOk"
  | "FinishSubmitErr"
  | "EngineAdvance"
  | "RollbackTick"
  | "CancelAll"
  | "Reset";

interface Deferred {
  resolve: () => void;
  reject: (err: Error) => void;
}

function createDeferred(): { promise: Promise<void>; deferred: Deferred } {
  let resolve!: () => void;
  let reject!: (err: Error) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, deferred: { resolve, reject } };
}

/** 穷举指定步数内的所有合法动作序列，并在每一步校验不变量。 */
async function runTrace(actions: readonly Action[]): Promise<void> {
  let currentTick = 1;
  let current = makeSnapshot(currentTick);
  let inFlight: { deferred: Deferred; done: Promise<boolean>; createdTick: number } | null = null;
  let currentTickSubmitted = false;

  const trading = new QuickTrading({
    setup: () => DEFAULT_SETUP,
    snapshot: () => current,
    autoAllowed: () => true,
    submit: async (intent) => {
      if ("Cancel" in intent) return;
      const { promise, deferred } = createDeferred();
      // inFlight 在 StartSubmit 中被接管
      pendingDeferred = deferred;
      await promise;
    },
  });

  let pendingDeferred: Deferred | null = null;
  await trading.advance(current);

  const checkInvariant = (stepIndex: number) => {
    // 对应 TLA+ NoZombieReservationWhenIdle：
    // 若无在途 submit，且本 tick 没有刚提交的买单，可用资金必须完全等于引擎权威 cash。
    if (!trading.busy("600101", "Buy") && !currentTickSubmitted) {
      assert.equal(
        trading.availableCash(),
        INITIAL_CASH,
        `序列 [${actions.slice(0, stepIndex + 1).join(" -> ")}] 在第 ${stepIndex + 1} 步残留僵尸预占`,
      );
    }
  };

  for (let i = 0; i < actions.length; i++) {
    const action = actions[i]!;
    if (action === "StartSubmit") {
      if (inFlight !== null) continue;
      pendingDeferred = null;
      const done = trading.submit("600101", "Buy");
      if (pendingDeferred !== null) {
        inFlight = { deferred: pendingDeferred, done, createdTick: currentTick };
        currentTickSubmitted = true;
      } else {
        await done;
      }
    } else if (action === "FinishSubmitOk") {
      if (inFlight === null) continue;
      const settled = inFlight;
      inFlight = null;
      settled.deferred.resolve();
      await settled.done;
      if (settled.createdTick !== currentTick) currentTickSubmitted = false;
    } else if (action === "FinishSubmitErr") {
      if (inFlight === null) continue;
      const settled = inFlight;
      inFlight = null;
      settled.deferred.reject(new Error("simulated reject"));
      await settled.done;
      currentTickSubmitted = false;
    } else if (action === "EngineAdvance") {
      currentTick += 1;
      current = makeSnapshot(currentTick);
      currentTickSubmitted = false;
      await trading.advance(current);
    } else if (action === "RollbackTick") {
      if (currentTick <= 0) continue;
      currentTick = 0;
      current = makeSnapshot(currentTick);
      currentTickSubmitted = false;
      await trading.advance(current);
    } else if (action === "CancelAll") {
      await trading.cancelAll([{ code: "600101", id: 1 }]);
    } else if (action === "Reset") {
      trading.reset();
      currentTickSubmitted = false;
      if (inFlight !== null) {
        const settled = inFlight;
        inFlight = null;
        settled.deferred.resolve();
        await settled.done;
      }
    }
    checkInvariant(i);
  }

  // 收尾：若仍有在途请求，结算并推进一个 tick 后必须完全归零
  if (inFlight !== null) {
    const settled = inFlight;
    inFlight = null;
    settled.deferred.resolve();
    await settled.done;
  }
  currentTick += 1;
  current = makeSnapshot(currentTick);
  currentTickSubmitted = false;
  await trading.advance(current);
  assert.equal(trading.availableCash(), INITIAL_CASH, `序列 [${actions.join(" -> ")}] 结束推进后仍有残留预占`);
}

describe("QuickTrading 异步协议确定性交错一致性（对应 TLA+ QuickTradingReservation）", () => {
  test("在途下单期间发生读档回退（snapshot.tick < lastTick），请求结束后不得残留未来 tick 僵尸预占", { timeout: 10000 }, async () => {
    await runTrace(["StartSubmit", "RollbackTick", "FinishSubmitOk"]);
  });

  test("穷举 4 步内所有异步交错序列，全部满足 NoZombieReservationWhenIdle 不变量", { timeout: 10000 }, async () => {
    const alphabet: readonly Action[] = [
      "StartSubmit",
      "FinishSubmitOk",
      "FinishSubmitErr",
      "EngineAdvance",
      "RollbackTick",
      "CancelAll",
      "Reset",
    ];
    // 生成以 StartSubmit 起手、总长 4 步的所有关键交错（7^3 = 343 条序列，几十毫秒跑完）
    const traces: Action[][] = [];
    for (const a1 of alphabet) {
      for (const a2 of alphabet) {
        for (const a3 of alphabet) {
          traces.push(["StartSubmit", a1, a2, a3]);
        }
      }
    }
    for (const trace of traces) {
      await runTrace(trace);
    }
  });
});
