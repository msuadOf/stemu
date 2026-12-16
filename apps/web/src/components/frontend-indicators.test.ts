import assert from "node:assert/strict";
import { test } from "vitest";
import { calculateFrontendIndicators } from "./frontend-indicators.ts";

test("前端 MACD(12,26,9) 与 Rust 引擎公式及初值种子完全一致", () => {
  const prices = [10, 11, 12, 11.5, 12.5, 13, 12.8, 13.5, 14, 13.8];
  const result = calculateFrontendIndicators({ prices, candles: [] });
  assert.equal(result.macd.dif.length, prices.length);
  assert.equal(result.macd.dea.length, prices.length);
  assert.equal(result.macd.histogram.length, prices.length);
  // 首点快慢 EMA 均 seed 为首价，DIF/DEA/柱均为 0。
  assert.equal(result.macd.dif[0], 0);
  assert.equal(result.macd.dea[0], 0);
  assert.equal(result.macd.histogram[0], 0);
  // 第 2 点手算校验：fast1 = 10*(11/13) + 11*(2/13), slow1 = 10*(25/27) + 11*(2/27)
  const expectedDif1 = (10 * 11 / 13 + 11 * 2 / 13) - (10 * 25 / 27 + 11 * 2 / 27);
  const expectedDea1 = expectedDif1 * 0.2;
  assert.ok(Math.abs(result.macd.dif[1] - expectedDif1) < 1e-12);
  assert.ok(Math.abs(result.macd.dea[1] - expectedDea1) < 1e-12);
  assert.ok(Math.abs(result.macd.histogram[1] - (expectedDif1 - expectedDea1) * 2) < 1e-12);
});

test("前端 KDJ(9,3,3) 支持收盘价序列与 OHLC 蜡烛序列，初值 50 与 Rust 对齐", () => {
  const candles = [
    { high: 11, low: 9, close: 10 },
    { high: 12, low: 10, close: 12 },
    { high: 12, low: 11, close: 11 },
  ];
  const result = calculateFrontendIndicators({
    prices: candles.map((c) => c.close),
    candles,
  });
  // 第 1 根 OHLC：rsv = (10-9)/(11-9)*100 = 50 -> K=50, D=50, J=50
  assert.ok(Math.abs(result.candleKdj.k[0] - 50) < 1e-12);
  assert.ok(Math.abs(result.candleKdj.d[0] - 50) < 1e-12);
  assert.ok(Math.abs(result.candleKdj.j[0] - 50) < 1e-12);
  // 第 2 根 OHLC：window high=12, low=9, close=12 -> rsv=100 -> K=50*2/3+100/3=66.6667
  const expectedK1 = 50 * 2 / 3 + 100 / 3;
  const expectedD1 = 50 * 2 / 3 + expectedK1 / 3;
  const expectedJ1 = 3 * expectedK1 - 2 * expectedD1;
  assert.ok(Math.abs(result.candleKdj.k[1] - expectedK1) < 1e-12);
  assert.ok(Math.abs(result.candleKdj.d[1] - expectedD1) < 1e-12);
  assert.ok(Math.abs(result.candleKdj.j[1] - expectedJ1) < 1e-12);
  // 平价首点（priceKdj）：high == low -> rsv = 50 -> K=50, D=50, J=50
  assert.ok(Math.abs(result.priceKdj.k[0] - 50) < 1e-12);
});

test("前端指标计算显式拒绝 NaN、Infinity 与非法 OHLC，不静默产出坏数", () => {
  assert.throws(() => calculateFrontendIndicators({ prices: [Number.NaN], candles: [] }), /有限/);
  assert.throws(() => calculateFrontendIndicators({ prices: [Number.POSITIVE_INFINITY], candles: [] }), /有限/);
  assert.throws(
    () => calculateFrontendIndicators({ prices: [10], candles: [{ high: 9, low: 10, close: 9.5 }] }),
    /最高价/,
  );
});
