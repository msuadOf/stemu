// @vitest-environment jsdom
import { act, renderHook, cleanup } from "@testing-library/react";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { catalogFixtureForSnapshot, defaultCatalogFixture } from "../host/catalog-test-fixture.ts";
import assert from "node:assert/strict";
import * as probe from "./market-chart-runtime.test-support.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { HostUpdate } from "../host/host-update.ts";
import { createBaselineUpdate, createProtocolUpdate } from "../host/host-update.ts";
import { parseEngineUpdate, parseProtocolSnapshot } from "../host/protocol/parse.ts";
import { createProtocolState } from "../host/protocol/types.ts";
import { civilUpdate, dailyCandle, frame, market, mirrorOrigin, snapshot, timeseries } from "../host/protocol-test-fixtures.ts";
import type { ChartRuntimeObservation } from "./market-chart-runtime.test-support.tsx";
import type { EngineHost } from "../host/engine-host.ts";
import type { HistoricalStockData } from "../types/engine.ts";
import { useMarketChartRuntime } from "./useMarketChartRuntime.ts";
import type { TradingTiming } from "../components/trading-timeline.ts";

function baseline() {
  return createBaselineUpdate("1", parseProtocolSnapshot({
    ...snapshot(0, 0), markets: { "3": market(), "4": market() },
    accounts: { "0": { cash: "100000", reserved_cash: "0", positions: {}, reserved_sell_qty: {} } },
    daily_candles: { "3": [{ ...dailyCandle(), time: 1893369600, open: "900", high: "900", low: "900", close: "900" }], "4": [] },
    active_daily_candles: { "3": dailyCandle(), "4": dailyCandle() },
  }, "test.fixture", defaultCatalogFixture), catalogFixtureForSnapshot(parseProtocolSnapshot({
    ...snapshot(0, 0), markets: { "3": market(), "4": market() },
    accounts: { "0": { cash: "100000", reserved_cash: "0", positions: {}, reserved_sell_qty: {} } },
    daily_candles: { "3": [{ ...dailyCandle(), time: 1893369600, open: "900", high: "900", low: "900", close: "900" }], "4": [] },
    active_daily_candles: { "3": dailyCandle(), "4": dailyCandle() },
  }, "test.fixture", defaultCatalogFixture)));
}

function update(active: unknown, tick = 1, cursor = 0): Extract<HostUpdate, { type: "protocol" }> {
  return createProtocolUpdate("1", { TickBatch: {
    frames: [{ ...frame(tick, cursor, []), timeseries_payload: {
      ...timeseries(tick), markets: { "3": market(), "4": market() },
      active_daily_candles: active, continuous_points: {},
    } }],
    runtime_snapshot: null,
    runtime_delta: {
      tick, seq_from: cursor, seq_to: cursor, day: 0, phase: "Continuous", mirror_origin: mirrorOrigin(tick), accounts: {},
      working_orders: { reset: tick === 1, upserts: [], removed: [] },
    },
  } });
}

function render(updates: readonly Extract<HostUpdate, { type: "protocol" }>[], options: {
  timing?: TradingTiming;
  baseline?: Extract<HostUpdate, { type: "baseline" }>;
  afterUpdates?: NonNullable<Parameters<typeof probe.MarketChartRuntimeProbe>[0]["afterUpdates"]>;
} = {}) {
  const observed: Partial<Record<"baseline" | "updated", ChartRuntimeObservation>> = {};
  renderToStaticMarkup(createElement(probe.MarketChartRuntimeProbe, {
    // 此套协议 fixture 从 tick 1 发 Continuous；显式配置无开盘/收盘窗口的短局。
    timing: options.timing ?? { ticks_per_day: 14400, auction_ticks: 0, closing_auction_ticks: 0 },
    baseline: options.baseline ?? baseline(), updates, afterUpdates: options.afterUpdates,
    observe: (stage, value) => { observed[stage] = value; },
  }));
  assert.ok(observed.baseline);
  assert.ok(observed.updated);
  return { before: observed.baseline, after: observed.updated };
}

afterEach(cleanup);

test("production delta updates selected daily K and mobile active K cache while retaining completed history", () => {
  const active = { ...dailyCandle(), high: "1250", close: "1200", volume: 250, trade_stats: { turnover_cents: "300000", trade_count: 2 } };
  const { before, after } = render([update({ "3": active, "4": { ...active, close: "1100" } })]);
  assert.equal(after.active["600101"]!.close, 12);
  assert.equal(after.active["600610"]!.close, 11);
  assert.deepEqual(after.daily.at(-1), after.active["600101"]);
  assert.equal(after.daily.length, 2);
  assert.equal(after.daily[0], before.daily[0]);
  assert.equal(after.active["600101"]!.volume, 250);
  assert.deepEqual(after.active["600101"]!.tradeStats, { turnoverCents: "300000", tradeCount: 2 });
});

test("production runtimeSnapshot 替换权威日 K，普通帧的 active 不覆盖 snapshot", { timeout: 10000 }, () => {
  // runtime_snapshot 走 wire 数值键（id 3 ↔ 代码串 "600101"）。
  const authoritative = { ...snapshot(1, 0), markets: { "3": market(), "4": market() },
    daily_candles: { "3": [{ ...dailyCandle(), time: 1893283200, close: "800" }], "4": [] },
    active_daily_candles: { "3": { ...dailyCandle(), close: "1400" }, "4": dailyCandle() },
  };
  const { after } = render([createProtocolUpdate("1", { TickBatch: {
    frames: [{ ...frame(1, 0, []), timeseries_payload: { ...timeseries(1),
      markets: { "3": market(), "4": market() }, continuous_points: {}, active_daily_candles: { "3": { ...dailyCandle(), close: "1200" } },
    } }], runtime_snapshot: authoritative,
  } })]);
  assert.equal(after.daily.length, 2);
  assert.equal(after.daily[0].close, 8);
  assert.equal(after.daily.at(-1)!.close, 14);
  assert.equal(after.active["600101"]!.close, 14);
});

test("production AfterClose+BeforeOpen 即使携旧日历史也清空分时并保留权威日 K", { timeout: 10000 }, () => {
  const oldMarketSnapshot = { ...snapshot(0, 0), markets: { "0": market(), "2": market() }, daily_candles: { "0": [], "2": [] }, active_daily_candles: { "0": dailyCandle(), "2": dailyCandle() } };
  const initialSnapshot = parseProtocolSnapshot(oldMarketSnapshot, "test.fixture", defaultCatalogFixture);
  const initial = createBaselineUpdate("1", initialSnapshot, catalogFixtureForSnapshot(initialSnapshot));
  const first = createProtocolUpdate("1", { TickBatch: {
    frames: [{ ...frame(1, 0, [0]), timeseries_payload: {
      ...timeseries(1), markets: { "0": market(), "2": market() }, continuous_points: { "2": { tick: 1, phase: "Continuous", last_price: "1000", cumulative_volume: 100, bids: [], asks: [] } },
    } }], runtime_snapshot: { ...oldMarketSnapshot, tick: 1, seq: 1 },
  } });
  const rawCivil = parseEngineUpdate(civilUpdate());
  if (!("CivilUpdate" in rawCivil)) throw new Error("fixture必须为CivilUpdate");
  const secondSecurity = DEFAULT_SETUP.stocks.find(stock => stock.code === "300260");
  if (secondSecurity === undefined) throw new Error("缺少默认fixture证券");
  const civil = createProtocolUpdate("1", { CivilUpdate: { ...rawCivil.CivilUpdate, refresh: {
    ...rawCivil.CivilUpdate.refresh, snapshot: { ...oldMarketSnapshot, tick: 1, seq: 2 },
    securities: [...rawCivil.CivilUpdate.refresh.securities, secondSecurity],
    intraday: [{ ...rawCivil.CivilUpdate.refresh.intraday[0], timeseries_payload: { ...rawCivil.CivilUpdate.refresh.intraday[0].timeseries_payload, markets: { "0": market(), "2": market() } } }],
  } } });
  const selected = render([first, civil], { baseline: initial, afterUpdates: (runtime) => runtime.selectChart("000812") }).after;
  assert.equal(selected.code, "000812");
  assert.equal(Object.hasOwn(selected.history, "300260"), false);
  assert.deepEqual(selected.prices, []);
  assert.deepEqual(selected.auctions, []);
  assert.deepEqual(selected.history, {});
  assert.equal(selected.daily.length, 1);
  assert.equal(selected.active["000812"]!.close, 10);
  const reset = render([first, civil], { baseline: initial, afterUpdates: (runtime) => runtime.resetMarketHistory(initial.snapshot) }).after;
  assert.deepEqual(reset.history, {});
  assert.deepEqual(reset.prices, []);
  assert.deepEqual(reset.auctions, []);
  assert.equal(reset.active["000812"]!.close, 10);
});

test("successive production deltas use final authoritative active candles and remove absent active codes", () => {
  const { before, after } = render([
    update({ "3": { ...dailyCandle(), close: "1200" }, "4": dailyCandle() }),
    update({ "3": { ...dailyCandle(), high: "1400", close: "1300", volume: 300 } }, 2),
  ]);
  assert.equal(after.daily.at(-1)!.close, 13);
  assert.equal(after.active["600101"]!.volume, 300);
  assert.equal(Object.hasOwn(after.active, "600610"), false);
  assert.equal(after.daily[0], before.daily[0]);
});

test("详情历史查询丢弃换股前响应，并在 hook rerender 后交付日 K consumer", { timeout: 10000 }, async () => {
  const pending = new Map<string, (value: HistoricalStockData) => void>();
  const host = { queryStockHistory: (code: string) => new Promise<HistoricalStockData>((resolve) => pending.set(code, resolve)) } as unknown as EngineHost;
  const ports: Parameters<typeof useMarketChartRuntime>[0] = { autoOrderManagerRef: { current: null }, hostRef: { current: host }, setNotice: () => {} };
  const { result } = renderHook(() => useMarketChartRuntime(ports));
  let runtime = result.current;
  act(() => runtime.installBaseline(createProtocolState(baseline().snapshot, "1", catalogFixtureForSnapshot(baseline().snapshot))));
  const oldRequest = runtime.queryChartHistory("600101");
  act(() => runtime.selectChart("600610"));
  runtime = result.current;
  const currentRequest = runtime.queryChartHistory("600610");
  const candle = (time: number, close: string) => ({ time, open: close, high: close, low: close, close, volume: 0 });
  pending.get("600610")!({ code: "600610", daily_candles: [candle(1893283200, "800")], active_daily_candle: null });
  await act(async () => { await currentRequest; });
  runtime = result.current;
  assert.ok(runtime.dailyChartData.some((item) => item.time === 1893283200 && item.close === 8));
  assert.ok(runtime.dailyChartData.some((item) => item.time === 1893456000 && item.close === 10));
  pending.get("600101")!({ code: "600101", daily_candles: [candle(1893283200, "700")], active_daily_candle: null });
  await act(async () => { await oldRequest; });
  runtime = result.current;
  assert.ok(runtime.dailyChartData.some((item) => item.time === 1893283200 && item.close === 8));
  assert.equal(runtime.chartCode, "600610");
});

test("历史查询错误通过 notice 明确呈现", { timeout: 10000 }, async () => {
  const host = { queryStockHistory: async () => { throw new Error("history transport unavailable"); } } as unknown as EngineHost;
  let notice: string | null = null;
  const ports: Parameters<typeof useMarketChartRuntime>[0] = { autoOrderManagerRef: { current: null }, hostRef: { current: host }, setNotice: (value) => { notice = typeof value === "function" ? value(notice) : value; } };
  const { result } = renderHook(() => useMarketChartRuntime(ports));
  const runtime = result.current;
  await runtime.queryChartHistory("600101");
  assert.match(notice ?? "", /读取 600101 历史日 K 失败.*history transport unavailable/);
});

test("production AfterClose-only 进入休市日时清空分时并保留已完成日 K", { timeout: 10000 }, () => {
  const initial = createBaselineUpdate("1", parseProtocolSnapshot(snapshot(1, 1), "test.fixture", defaultCatalogFixture), catalogFixtureForSnapshot(parseProtocolSnapshot(snapshot(1, 1), "test.fixture", defaultCatalogFixture)));
  const parsed = parseEngineUpdate(civilUpdate());
  if (!("CivilUpdate" in parsed)) throw new Error("CivilUpdate fixture 类型错误");
  const event = { CivilDateAdvanced: {
    seq: 2, settled_date: "2030-01-02", next_date: "2030-01-03", next_status: { Closed: "Weekend" as const },
  } };
  const civil = createProtocolUpdate("1", { CivilUpdate: { ...parsed.CivilUpdate,
    kinds: ["AfterClose"], boundary: { ...parsed.CivilUpdate.boundary, next_status: { Closed: "Weekend" } },
    facts: [{ ...parsed.CivilUpdate.facts[0], event }],
    refresh: { ...parsed.CivilUpdate.refresh, snapshot: {
      ...parsed.CivilUpdate.refresh.snapshot,
      daily_candles: { "0": [{ ...dailyCandle(), time: 1893283200 }] },
      active_daily_candles: {},
    } },
  } });
  const after = render([civil], { baseline: initial, afterUpdates: (runtime) => runtime.selectChart("000812") }).after;
  assert.deepEqual(after.history, {});
  assert.deepEqual(after.prices, []);
  assert.deepEqual(after.auctions, []);
  assert.equal(after.daily.length, 1);
  assert.equal(after.daily[0]!.time, 1893283200);
});
