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
