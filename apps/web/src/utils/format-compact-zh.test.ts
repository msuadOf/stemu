import assert from "node:assert/strict";
import { test } from "vitest";
import {
  formatCompactZhCents,
  formatCompactZhInteger,
  formatCompactZhLotsFromShares,
} from "./format-compact-zh.ts";

test("ADR-0049 前端共享中文量级格式化与 Rust CompactZhQuantity 逐字符一致", () => {
  assert.equal(formatCompactZhCents(0, "元"), "0.00元");
  assert.equal(formatCompactZhCents(123_456, "元"), "1234.56元");
  assert.equal(formatCompactZhCents(-525_000_000_000_000n, "元"), "-5.25万亿元");
  assert.equal(formatCompactZhCents(625_000_000_000_000n, "元"), "6.25万亿元");
  assert.equal(formatCompactZhCents(73_700_000_000, "元"), "7.37亿元");
  assert.equal(formatCompactZhCents(1_234_500, "元"), "1.23万元");

  assert.equal(formatCompactZhLotsFromShares(46_500), "465手");
  assert.equal(formatCompactZhLotsFromShares(47_013), "470.13手");
  assert.equal(formatCompactZhLotsFromShares(18_530_000), "18.53万手");
  assert.equal(formatCompactZhLotsFromShares(4_390_000_000), "4390.00万手");

  assert.equal(formatCompactZhInteger(4_294_967_295, "份"), "42.95亿份");
  assert.equal(formatCompactZhInteger(4_390_000_000, "份"), "43.90亿份");
  assert.equal(formatCompactZhInteger(-150_000, "股"), "-15.00万股");

  assert.throws(() => formatCompactZhInteger(Number.NaN), /有限整数/);
});

test("拒绝已丢精度的 number，允许等值 bigint", () => {
  assert.throws(() => formatCompactZhInteger(2 ** 53), /安全整数/);
  assert.equal(formatCompactZhInteger(2n ** 53n), "9007.20万亿");
});

test("Rust 与 Web 共用金额及买入预占样本", async () => {
  const { default: samples } = await import("../../../../packages/engine/tests/fixtures/web-quantities.json");
  const { buyReservation } = await import("../app/buy-estimate.ts");
  for (const [cents, expected] of samples.amounts) {
    assert.equal(formatCompactZhCents(BigInt(cents)), expected);
  }
  for (const [gross, expected] of samples.reservations) {
    assert.equal(buyReservation(BigInt(gross), { commission_rate: 0.00025, commission_min: "500" }), BigInt(expected));
  }
});
