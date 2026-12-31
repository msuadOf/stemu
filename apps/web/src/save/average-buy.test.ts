import assert from "node:assert/strict"
import { test } from "vitest"
import { parseRetailExperienceState } from "./schema/personal/experience.ts"

const row = { entry_reference_price: "1000", peak_price_since_entry: "1000", last_buy_price: null,
  adverse_move_recorded: false, last_buy_order_id: null, last_sell_order_id: null,
  last_trade_market_minute: "0", last_observed_market_minute: "0", cooldown_until_market_minute: null }
const parse = (extra: object) => parseRetailExperienceState({ reference_equity: null, peak_equity: null,
  consecutive_failed_buys: 0, stocks: { "0": { ...row, ...extra } } }, "散户").stocks["0"]

test("兼容缺少均价的旧档，保留亚分精度", () => {
  assert.deepEqual(parse({}), row)
  const average_buy_nano_cents = "1001500000001"
  assert.deepEqual(parse({ average_buy_nano_cents }), { ...row, average_buy_nano_cents })
})
test("拒绝错误均价及越界数值", () => {
  for (const average_buy_nano_cents of [null, 10, "0", "500000000", "0500000001", "9223372036854775807000000001"]) {
    assert.throws(() => parse({ average_buy_nano_cents }), /average_buy_nano_cents/)
  }
})
