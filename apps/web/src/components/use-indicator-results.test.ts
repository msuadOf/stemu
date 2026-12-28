// @vitest-environment jsdom
import { act, renderHook, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { afterEach, expect, test } from "vitest";
import { useIndicatorResults } from "./useIndicatorResults.ts";
import type { IndicatorCalculator, IndicatorInput, IndicatorResults } from "../market/indicator-results.ts";

function response(length: number): IndicatorResults {
  const series = Array.from({ length }, (_, index) => index);
  return {
    macd: { dif: series, dea: series, histogram: series },
    priceKdj: { k: series, d: series, j: series },
    candleKdj: { k: [], d: [], j: [] },
  };
}

afterEach(cleanup);

test("hook 保留 microtask 调用，输入更换及 cleanup 拒绝旧结果", async () => {
  const pending: ((value: IndicatorResults) => void)[] = [];
  const calculator: IndicatorCalculator = () => new Promise((resolve) => pending.push(resolve));
  const first = { prices: [10] };
  const second = { prices: [10, 11] };
  const { result, rerender, unmount } = renderHook((input: IndicatorInput) => useIndicatorResults(calculator, input, true), { initialProps: first });
  expect(result.current.kind).toBe("pending");
  assert.equal(pending.length, 0);
  await act(async () => {});
  assert.equal(pending.length, 1);
  rerender(second);
  expect(result.current.kind).toBe("pending");
  await act(async () => {});
  await act(async () => { pending[1]!(response(2)); });
  assert.deepEqual(result.current, { kind: "ready", value: response(2) });
  await act(async () => { pending[0]!(response(1)); });
  assert.deepEqual(result.current, { kind: "ready", value: response(2) });
  rerender(first);
  await act(async () => {});
  unmount();
  let reads = 0;
  const late = response(1);
  const value = late.macd;
  Object.defineProperty(late, "macd", { get() { reads++; return value; } });
  await act(async () => { pending[2]!(late); });
  assert.equal(reads, 0, "卸载后不得解析迟到的指标结果");
  expect(result.current.kind).toBe("pending");
});

test("hook 保留 disabled 优先级、calculator 引用及显式 parse/reject 错误", async () => {
  const input = { prices: [10] };
  const malformed: IndicatorCalculator = async () => response(0);
  const { result, rerender, unmount } = renderHook(
    ({ calculator, enabled }: { calculator: IndicatorCalculator | null; enabled: boolean }) => useIndicatorResults(calculator, input, enabled),
    { initialProps: { calculator: null as IndicatorCalculator | null, enabled: false } },
  );
  expect(result.current.kind).toBe("idle");
  rerender({ calculator: null, enabled: true });
  expect(result.current.kind).toBe("unavailable");
  rerender({ calculator: malformed, enabled: true });
  await act(async () => {});
  assert.deepEqual(result.current, { kind: "error", message: "RangeError: MACD DIF长度必须为 1" });
  const rejected: IndicatorCalculator = async () => { throw new Error("宿主计算失败"); };
  rerender({ calculator: rejected, enabled: true });
  expect(result.current.kind).toBe("pending");
  await act(async () => {});
  assert.deepEqual(result.current, { kind: "error", message: "Error: 宿主计算失败" });
  rerender({ calculator: rejected, enabled: false });
  expect(result.current.kind).toBe("idle");
  unmount();
});
