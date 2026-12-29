import assert from "node:assert/strict"
import { test } from "vitest"
import { DEFAULT_SETUP } from "../config/defaults.ts"
import { parseSetup } from "./schema/market.ts"

test("旧存档不补写交易模式，显式策略模式按原值保留", () => {
  assert.deepEqual(parseSetup(DEFAULT_SETUP, "setup"), DEFAULT_SETUP)
  for (const strategy_mode of ["real", "simple"] as const) {
    const setup = {
      ...DEFAULT_SETUP,
      config: { ...DEFAULT_SETUP.config, strategy_mode },
      npcs: { ...DEFAULT_SETUP.npcs, hot_count: 0 },
      float_allocation: {
        between_kinds: { Percentage: { retail: 0.45, inst: 0.55, hot: 0 } },
        within_kind: "Random",
      },
    }
    assert.deepEqual(parseSetup(setup, "setup"), setup)
  }
})

test("未知交易模式或非字符串不能回退到默认模式", () => {
  for (const strategy_mode of ["Simple", "", false, null, 1]) {
    const config = { ...DEFAULT_SETUP.config, strategy_mode }
    assert.throws(() => parseSetup({ ...DEFAULT_SETUP, config }, "setup"), /setup\.config\.strategy_mode/)
  }
})
