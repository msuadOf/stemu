import assert from "node:assert/strict";
import { test } from "vitest";
import { resolveIndicatorRoute, type IndicatorCapabilities } from "./indicator-source-policy.ts";

const capabilities: IndicatorCapabilities = {
  intradayAverage: true,
  macd: true,
  priceKdj: true,
  candleKdj: true,
};

test("默认前端源支持分时均价、MACD 与 KDJ 本地计算", () => {
  assert.deepEqual(resolveIndicatorRoute("frontend", "intradayAverage", capabilities), { kind: "frontend" });
  assert.deepEqual(resolveIndicatorRoute("frontend", "macd", capabilities), { kind: "frontend" });
  assert.deepEqual(resolveIndicatorRoute("frontend", "priceKdj", capabilities), { kind: "frontend" });
  assert.deepEqual(resolveIndicatorRoute("frontend", "candleKdj", capabilities), { kind: "frontend" });
});

test("显式Rust源仅消费相应能力，不支持时绝不回退前端", () => {
  assert.deepEqual(resolveIndicatorRoute("rust", "intradayAverage", capabilities), { kind: "rust" });
  assert.deepEqual(resolveIndicatorRoute("rust", "candleKdj", { ...capabilities, candleKdj: false }), {
    kind: "unsupported", requested: "rust", indicator: "candleKdj",
  });
});
