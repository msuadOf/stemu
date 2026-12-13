import { test, expect, vi } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { getDocumentWasmMemoryOwner } from "./wasm-document-memory-owner.ts";
import { normalizeIntradayAverageCurveInput } from "./intraday-average.ts";

test("浏览器堆较大且无存储时，释放后可连续重新开局", async () => {
  const owner = getDocumentWasmMemoryOwner({});
  vi.stubGlobal("performance", Object.create(performance, { memory: { value: { totalJSHeapSize: 512 * 1024 ** 2 } } }));
  vi.stubGlobal("sessionStorage", undefined);
  vi.stubGlobal("localStorage", undefined);
  try {
    for (let i = 0; i < 20; i++) {
      const admission = owner.admit({ kind: "new", setup: DEFAULT_SETUP, seed: String(i + 1) });
      expect(admission.kind).toBe("admitted");
      if (admission.kind !== "admitted") throw new Error("无法开局");
      admission.ticket.registerRelease(Promise.resolve({ kind: "released", finalBytes: 512 * 1024 ** 2, growthStopped: true, referencesDropped: true }));
      await owner.finish(admission.ticket);
    }
  } finally {
    vi.unstubAllGlobals();
  }
});

test("VWAP 保留任意长度的有效序列和标识，逐条校验成交事实", () => {
  const samples = Array.from({ length: 601 }, () => ({ turnoverCents: "100", volumeShares: 1, tradeCount: 1 }));
  for (const seriesKey of ["A", "A".repeat(257)]) {
    expect(normalizeIntradayAverageCurveInput({ seriesKey, samples })).toEqual({ seriesKey, samples });
  }
  samples[600].volumeShares = -1;
  expect(() => normalizeIntradayAverageCurveInput({ seriesKey: "A", samples })).toThrow();
  expect(() => normalizeIntradayAverageCurveInput({ seriesKey: "", samples: [] })).toThrow();
});
