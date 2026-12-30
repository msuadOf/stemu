import assert from "node:assert/strict";
import { test } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { simpleBaseSetup, verifyStrategy } from "./new-game-strategy.ts";

test("Simple 按个股数生成两类名册并去掉游资权重，保留原始开局草稿", () => {
  const base = { ...DEFAULT_SETUP, stocks: DEFAULT_SETUP.stocks.slice(0, 2) };
  const before = structuredClone(base);
  const simple = simpleBaseSetup(base);
  assert.deepEqual(simple.npcs, { ...base.npcs, retail_count: 2, inst_count: 2, hot_count: 0 });
  assert.equal(simple.config.strategy_mode, "simple");
  assert.deepEqual(simple.float_allocation.between_kinds, { Percentage: { retail: 0.45, inst: 0.53, hot: 0 } });
  assert.deepEqual(base, before);
  verifyStrategy(simple, "simple");
  verifyStrategy(base, "real");
  verifyStrategy({ ...simple, float_allocation: { ...simple.float_allocation, between_kinds: "Random" } }, "simple");
});

test("Simple 拒绝宿主回退、账户数错误、非个股、零底仓和无效权重", () => {
  const setup = simpleBaseSetup(DEFAULT_SETUP);
  assert.throws(() => verifyStrategy(DEFAULT_SETUP, "simple"), /Simple/);
  assert.throws(() => verifyStrategy(setup, "real"), /Real/);
  assert.throws(() => verifyStrategy({ ...setup, npcs: DEFAULT_SETUP.npcs }, "simple"), /账户/);
  assert.throws(() => simpleBaseSetup({ ...DEFAULT_SETUP, stocks: [] }), /个股/);
  assert.throws(() => simpleBaseSetup({ ...DEFAULT_SETUP, stocks: [{ ...setup.stocks[0], category: "BroadMarketEtf" }] }), /个股/);
  assert.throws(() => simpleBaseSetup({ ...DEFAULT_SETUP, stocks: [{ ...setup.stocks[0], float_shares: 1 }] }), /流通股/);
  for (const Percentage of [{ retail: 0, inst: 1, hot: 0 }, { retail: 1, inst: 0, hot: 0 }, { retail: 1, inst: 1, hot: 1 }]) {
    assert.throws(() => verifyStrategy({ ...setup, float_allocation: { ...setup.float_allocation, between_kinds: { Percentage } } }, "simple"), /权重/);
  }
});

test("只有缺省 strategy_mode 才代表 Real，显式空值不能视作默认值", () => {
  const malformed = JSON.parse(JSON.stringify({ ...DEFAULT_SETUP, config: { ...DEFAULT_SETUP.config, strategy_mode: null } }));
  assert.throws(() => verifyStrategy(malformed, "real"), /Real/);
});
