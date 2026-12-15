import assert from "node:assert/strict";
import { test } from "vitest";
import {
  aSharePriceLimits,
  parseShareQuantity,
  parseYuanPrice,
  validateAShareQuantity,
} from "./trade-input.ts";

test("trade price parsing never silently rounds sub-cent input", () => {
  assert.equal(parseYuanPrice("10.01"), "1001");
  assert.equal(parseYuanPrice("10.1"), "1010");
  assert.equal(parseYuanPrice("90071992547409.93"), "9007199254740993");
  assert.throws(() => parseYuanPrice("10.001"), /两位小数/);
  assert.throws(() => parseYuanPrice("invalid"), /价格/);
});

test("A-share quantities use board lots while permitting one complete odd-lot remainder", () => {
  assert.doesNotThrow(() => validateAShareQuantity("Buy", parseShareQuantity("100"), 0));
  assert.throws(() => validateAShareQuantity("Buy", 99, 0), /100 股/);
  assert.doesNotThrow(() => validateAShareQuantity("Sell", 50, 150));
  assert.doesNotThrow(() => validateAShareQuantity("Sell", 150, 150));
  assert.throws(() => validateAShareQuantity("Sell", 25, 150), /全部不足 100 股/);
  assert.throws(() => validateAShareQuantity("Sell", 200, 150), /可卖数量不足/);
});

test("A-share UI limits use category rules and positive half-up rounding", () => {
  assert.deepEqual(aSharePriceLimits("1015", "MainBoard"), { down: "914", up: "1117" });
  assert.deepEqual(aSharePriceLimits("1000", "StMainBoard"), { down: "900", up: "1100" });
  assert.deepEqual(aSharePriceLimits("3680", "ChiNext"), { down: "2944", up: "4416" });
  assert.deepEqual(aSharePriceLimits("9007199254740993", "ChiNext"), { down: "7205759403792794", up: "10808639105689192" });
  assert.throws(
    () => aSharePriceLimits("9223372036854775807", "ChiNext"),
    /金额超出 i64 范围/,
  );
});

test("玩家允许大额委托，股数必须能通过 u32 传输", () => {
  for (const qty of [150_100, 300_100, 1_000_100, 4_294_967_200]) {
    assert.doesNotThrow(() => validateAShareQuantity("Buy", parseShareQuantity(String(qty)), 0));
  }
  assert.throws(() => parseShareQuantity("4294967296"), /u32/);
});
