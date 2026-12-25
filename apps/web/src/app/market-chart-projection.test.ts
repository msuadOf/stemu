import assert from "node:assert/strict";
import { test } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { TradingTimeline } from "../components/trading-timeline.ts";
import { MarketChartProjection } from "./market-chart-projection.ts";
import { baseState } from "../host/protocol-test-fixtures.ts";
import type { NormalizedTickFrame } from "../host/protocol/index.ts";
import type { CodedSnapshot } from "../host/protocol/index.ts";

function quote(tick: number, volume: number, code = "000812"): NormalizedTickFrame {
  return { tick, seqFrom: 0, seqTo: 0, events: [], facts: [], markets: {}, closedDailyCandles: {}, activeDailyCandles: {}, auctionPoints: {},
    continuousPoints: { [code]: { tick, phase: "Continuous", last_price: "1200", cumulative_volume: volume, bids: [], asks: [] } } };
}

function quoteWithDailyStats(
  tick: number,
  cumulativeVolume: number,
  volumeShares: number,
  turnoverCents: string,
  tradeCount: number,
  lastPrice = "1200",
  ohlc = { open: "1200", high: "1200", low: "1200", close: "1200" },
): NormalizedTickFrame {
  const source = quote(tick, cumulativeVolume);
  return {
    ...source,
    continuousPoints: {
      ...source.continuousPoints,
      "000812": { ...source.continuousPoints["000812"], last_price: lastPrice },
    },
    activeDailyCandles: { "000812": {
      time: 1893456000, ...ohlc, volume: volumeShares,
      trade_stats: { turnover_cents: turnoverCents, trade_count: tradeCount },
    } },
  };
}

test("短交易日按 SessionSetup 投影阶段、收盘与跨日量基线，不借用默认 tick 长度", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection({ ...DEFAULT_SETUP, ticks_per_day: 30, auction_ticks: 9, closing_auction_ticks: 3 });
  owner.upsertFrames([quote(10, 100), quote(27, 180), quote(30, 200)]);
  assert.deepEqual(owner.pricePointsFor("000812").map(point => [point.time, point.volume]), [[0, 100], [223, 80], [239, 20]]);
  owner.upsertFrames([quote(40, 5)]);
  assert.deepEqual(owner.pricePointsFor("000812"), [{ time: 0, value: 12, volume: 5, buy: true }]);
});

test("分时跨批次累计量基线、分钟替换与输入不变", { timeout: 10000 }, () => {
  const frames = [quote(901, 100), quote(961, 160), quote(962, 170)];
  const before = structuredClone(frames);
  const owner = new MarketChartProjection();
  owner.upsertFrames(frames.slice(0, 1));
  const peer = owner.history()["000812"];
  owner.upsertFrames([quote(901, 5, "000001")]);
  assert.equal(owner.history()["000812"], peer);
  owner.upsertFrames(frames.slice(1));
  assert.deepEqual(owner.pricePointsFor("000812"), [
    { time: 0, value: 12, volume: 100, buy: true },
    { time: 1, value: 12, volume: 70, buy: true },
  ]);
  assert.deepEqual(frames, before);
  assert.equal(owner.pricePointsFor("missing").length, 0);
  const independent = new MarketChartProjection();
  independent.upsertFrames(frames);
  assert.deepEqual(independent.pricePointsFor("000812"), owner.pricePointsFor("000812"));
  owner.upsertFrames([quote(1021, 0)]);
  assert.equal(owner.pricePointsFor("000812").at(-1)!.volume, 0);
});

test("重建清除旧代码与累计量，竞价保留空指示价并排除收盘竞价", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  owner.upsertFrames([quote(901, 100, "old")]);
  const input: NormalizedTickFrame = { ...quote(901, 20), auctionPoints: { "000812": [
    { key: { phase_rank: 4, entity: { Stock: "000812" }, source: "Sealed", local_event_index: 0 }, tick: 1, kind: "Indication", phase: "CallAuction", indicative_price: null, matched_volume: 0, imbalance: null },
    { key: { phase_rank: 4, entity: { Stock: "000812" }, source: "Sealed", local_event_index: 1 }, tick: 2, kind: "Indication", phase: "ClosingAuction", indicative_price: "1000", matched_volume: 10, imbalance: null },
  ] } };
  const before = structuredClone(input);
  owner.rebuildHistory([input]);
  assert.equal(Object.hasOwn(owner.history(), "old"), false);
  assert.equal(owner.pricePointsFor("000812")[0].volume, 20);
  assert.deepEqual(owner.auctionPointsFor("000812"), [{ time: 0, value: null, volume: 0, buy: false }]);
  assert.deepEqual(input, before);
  owner.rebuildHistory([]);
  assert.deepEqual(owner.history(), {});
});

test("baseline、活动日 K 替换和 reset 保留权威日 K，selected 数组不能反写缓存", { timeout: 10000 }, () => {
  const initial = baseState();
  const snapshot: CodedSnapshot = { ...initial.snapshot, daily_candles: { "000812": [{ time: 1893369600, open: "900", high: "900", low: "900", close: "900", volume: 100 }] } };
  const owner = new MarketChartProjection();
  owner.installBaseline({ ...initial, snapshot, intraday: [quote(901, 100)] });
  const selected = owner.pricePointsFor("000812");
  assert.throws(() => { (selected as unknown as unknown[]).pop(); }, TypeError);
  assert.equal(owner.pricePointsFor("000812").length, 1);
  assert.throws(() => { owner.pricePointsFor("000812")[0].value = 99; }, TypeError);
  assert.throws(() => { (owner.history() as Record<string, unknown>)["000812"] = []; }, TypeError);
  assert.throws(() => { (owner.activeCandles() as Record<string, unknown>)["000812"] = null; }, TypeError);
  const completed = owner.candlesFor("000812")[0];
  owner.replaceActiveCandles({ "000812": { ...snapshot.active_daily_candles["000812"], close: "1300" } });
  assert.equal(owner.candlesFor("000812")[0], completed);
  assert.equal(owner.candlesFor("000812").at(-1)!.close, 13);
  owner.replaceActiveCandles({});
  assert.deepEqual(owner.activeCandles(), {});
  owner.reset(snapshot);
  assert.deepEqual(owner.history(), {});
  assert.equal(owner.candlesFor("000812").length, 2);
});

test("竞价成交量不混入连续分钟量，新日只保留新日采样且方向取相邻有效价格", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  const auction = { ...quote(600, 0), continuousPoints: {}, auctionPoints: { "000812": [
    { key: { phase_rank: 4, entity: { Stock: "000812" } as const, source: "Sealed" as const, local_event_index: 0 }, tick: 600, kind: "Completion" as const, phase: "CallAuction" as const, indicative_price: "1300", matched_volume: 100, imbalance: null },
  ] } };
  owner.upsertFrames([auction, quote(901, 120), quote(902, 130)]);
  assert.deepEqual(owner.pricePointsFor("000812"), [{ time: 0, value: 12, volume: 30, buy: false }]);
  owner.upsertFrames([quote(961, 160)]);
  const next = quoteWithDailyStats(16201, 5, 5, "6000", 1);
  const later = quoteWithDailyStats(16261, 8, 8, "9600", 2);
  const oldDay = quoteWithDailyStats(15300, 200, 200, "240000", 10);
  owner.upsertFrames([oldDay, next, later]);
  assert.deepEqual(owner.pricePointsFor("000812"), [
    { time: 0, value: 12, volume: 5, buy: true, cumulativeTurnoverCents: "6000", cumulativeVolumeShares: 5 },
    { time: 1, value: 12, volume: 3, buy: true, cumulativeTurnoverCents: "9600", cumulativeVolumeShares: 8 },
  ]);
  assert.deepEqual(owner.auctionPointsFor("000812"), []);
});

test("同分钟涨跌以最后价对前分钟价判定，不被分钟内部反弹或平价误标", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  const falling = quote(961, 120);
  const rebound = quote(962, 130);
  falling.continuousPoints["000812"].last_price = "1100";
  rebound.continuousPoints["000812"].last_price = "1150";
  owner.upsertFrames([quote(901, 100), falling, rebound]);
  assert.deepEqual(owner.pricePointsFor("000812").at(-1), { time: 1, value: 11.5, volume: 30, buy: false });
});

test("分时采样附着同帧权威日累计成交额与股数，含基线与同分钟更新", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  const first = quoteWithDailyStats(901, 100, 100, "100000", 2, "1000", { open: "1000", high: "1000", low: "1000", close: "1000" });
  owner.installBaseline({ ...baseState(), intraday: [first] });
  assert.deepEqual(owner.pricePointsFor("000812"), [{
    time: 0, value: 10, volume: 100, buy: true,
    cumulativeTurnoverCents: "100000", cumulativeVolumeShares: 100,
  }]);
  const updated = quoteWithDailyStats(902, 160, 300, "260000", 3, "800", { open: "1000", high: "1000", low: "800", close: "800" });
  owner.upsertFrames([updated]);
  assert.deepEqual(owner.pricePointsFor("000812").at(-1), {
    time: 0, value: 8, volume: 160, buy: true,
    cumulativeTurnoverCents: "260000", cumulativeVolumeShares: 300,
  });
});

test("竞价方向跳过 null 指示价，下降指示价不冒充买入方向", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  const prices = ["1300", "1200", null, "1100"];
  owner.upsertFrames(prices.map((price, index) => {
    const tick = index * 6 + 1;
    return { ...quote(tick, 0), continuousPoints: {}, auctionPoints: { "000812": [{
      key: { phase_rank: 4, entity: { Stock: "000812" }, source: "Sealed", local_event_index: 0 },
      tick, kind: "Indication", phase: "CallAuction", indicative_price: price, matched_volume: 10, imbalance: null,
    }] } };
  }));
  assert.deepEqual(owner.auctionPointsFor("000812").map((point) => point.buy), [true, false, false, false]);
});

test("同六秒竞价槽无变化不翻色刷新，槽内反弹仍与前有效槽比较", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  const auction = (tick: number, price: number): NormalizedTickFrame => ({ ...quote(tick, 0), continuousPoints: {}, auctionPoints: { "000812": [{
    key: { phase_rank: 4, entity: { Stock: "000812" }, source: "Sealed", local_event_index: 0 },
    tick, kind: "Indication", phase: "CallAuction", indicative_price: String(price), matched_volume: 10, imbalance: null,
  }] } });
  owner.upsertFrames([auction(1, 1300), auction(7, 1200)]);
  const before = owner.auctionPointsFor("000812");
  owner.upsertFrames([auction(8, 1200)]);
  assert.equal(owner.auctionPointsFor("000812"), before);
  assert.equal(owner.auctionPointsFor("000812").at(-1)!.buy, false);
  owner.upsertFrames([auction(9, 1250)]);
  assert.equal(owner.auctionPointsFor("000812").at(-1)!.buy, false);
});

test("未变证券的只读分时、竞价和日 K 数组保持引用", { timeout: 10000 }, () => {
  const owner = new MarketChartProjection();
  owner.installBaseline({ ...baseState(), intraday: [quote(901, 100)] });
  const prices = owner.pricePointsFor("000812");
  const auctions = owner.auctionPointsFor("000812");
  const candles = owner.candlesFor("000812");
  owner.upsertFrames([quote(902, 5, "000001")]);
  owner.replaceActiveCandles(structuredClone(baseState().snapshot.active_daily_candles));
  assert.equal(owner.pricePointsFor("000812"), prices);
  assert.equal(owner.auctionPointsFor("000812"), auctions);
  assert.equal(owner.candlesFor("000812"), candles);
  owner.replaceSnapshot(structuredClone(baseState().snapshot));
  assert.equal(owner.candlesFor("000812"), candles);
  owner.upsertFrames([quote(902, 100)]);
  assert.equal(owner.pricePointsFor("000812"), prices);
});

test("缺口重同步基线携带当日压缩分时帧时，恢复开盘集合竞价曲线且连续竞价首分钟不重复计入竞价成交量", { timeout: 10000 }, async () => {
  const { prepareBaselineUpdate } = await import("../host/host-update.ts");
  const { ProtocolCoordinator } = await import("../host/protocol-coordinator.ts");
  const base = baseState();
  const rawMarkets = Object.fromEntries(
    base.catalogResolver.stockCatalog.map((entry) => [String(entry.id), base.snapshot.markets[entry.code] ?? base.snapshot.markets["000812"]]),
  );
  const stockId = String(base.catalogResolver.stockCatalog.find((entry) => entry.code === "000812")!.id);
  const rawSnapshot = {
    seq: 50,
    tick: 16201,
    day: 1,
    phase: "Continuous",
    mirror_origin: base.snapshot.mirror_origin,
    markets: rawMarkets,
    accounts: {},
    daily_candles: {},
    active_daily_candles: {},
  };
  const rawIntraday = [
    {
      tick: 15301,
      facts: [],
      timeseries_payload: {
        markets: {},
        active_daily_candles: {},
        closed_daily_candles: {},
        auction_points: {
          [stockId]: [{
            key: { phase_rank: 4, entity: { Stock: Number(stockId) }, source: "PriceTick", local_event_index: 0 },
            tick: 15301,
            kind: "Indication",
            phase: "CallAuction",
            indicative_price: "801",
            matched_volume: 120000,
            imbalance: 0,
          }],
        },
        continuous_points: {},
      },
      seq_from: 10,
      seq_to: 11,
    },
    {
      tick: 15900,
      facts: [],
      timeseries_payload: {
        markets: {},
        active_daily_candles: {},
        closed_daily_candles: {},
        auction_points: {
          [stockId]: [{
            key: { phase_rank: 4, entity: { Stock: Number(stockId) }, source: "PriceTick", local_event_index: 0 },
            tick: 15900,
            kind: "Completion",
            phase: "CallAuction",
            indicative_price: "799",
            matched_volume: 470000,
            imbalance: null,
          }],
        },
        continuous_points: {},
      },
      seq_from: 20,
      seq_to: 21,
    },
    {
      tick: 16201,
      facts: [],
      timeseries_payload: {
        markets: {},
        active_daily_candles: {},
        closed_daily_candles: {},
        auction_points: {},
        continuous_points: {
          [stockId]: {
            tick: 16201,
            phase: "Continuous",
            last_price: "800",
            cumulative_volume: 475500,
            bids: [],
            asks: [],
          },
        },
      },
      seq_from: 49,
      seq_to: 50,
    },
  ];
  const baseline = prepareBaselineUpdate(
    "1",
    rawSnapshot,
    base.catalogResolver.stockCatalog,
    base.catalogResolver.companyCatalog,
    { civilDate: "2030-01-02", revision: null },
    [],
    [],
    [],
    undefined,
    rawIntraday,
  );
  const owner = new MarketChartProjection();
  let installedIntradayCount = 0;
  const coordinator = new ProtocolCoordinator({
    onBaseline(state) {
      installedIntradayCount = state.intraday.length;
      owner.installBaseline(state);
    },
    onApplied() {},
    onFailure(failure) { throw new Error(failure.message); },
  }, () => undefined);
  coordinator.accept(baseline);
  assert.equal(installedIntradayCount, 3);
  const auctions = owner.auctionPointsFor("000812");
  assert.equal(auctions.length, 2, "开盘竞价指示点与完成点必须全部恢复");
  assert.equal(auctions.at(-1)?.volume, 470000);
  const prices = owner.pricePointsFor("000812");
  assert.equal(prices.length, 1);
  assert.equal(prices[0]?.volume, 5500, "09:30 首分钟只应计入连续竞价增量 5500 股，而非把 470000 股竞价量混入");
  // 紧接着到达的实时连续竞价帧应无缝衔接累计量
  owner.upsertFrames([{ ...quote(16202, 476000) }]);
  assert.equal(owner.pricePointsFor("000812")[0]?.volume, 6000);
});

test("非 ticks_per_day 整数倍的 day_start_tick 在 14:00 附近跨模边界时不得清空日内分时图", { timeout: 10000 }, () => {
  // 模拟第 144 日 1分/t（255 ticks/day），且历史上切换过步长使 day_start_tick = 100020（100020 % 255 = 60）：
  // 在当日第 195 拍（约 14:00）时 tick - 1 = 100214 恰好跨过 255 的整数倍 100215；
  // 旧逻辑 Math.floor((tick - 1) / 255) 会在此处误判跨日清空上午至 14:00 的全部分时与量柱。
  const dayStartTick = 100020;
  const timing = { ticks_per_day: 255, auction_ticks: 15, closing_auction_ticks: 3, day_start_tick: dayStartTick };
  const owner = new MarketChartProjection(timing);
  // 从 09:30（offset 15）推进至 14:24（offset 219），横跨 14:00（offset 195）
  const frames: NormalizedTickFrame[] = [];
  for (let offset = 15; offset <= 219; offset += 1) {
    const tick = dayStartTick + offset + 1;
    frames.push(quote(tick, (offset - 14) * 100, "600101"));
  }
  owner.upsertFrames(frames);
  const points = owner.pricePointsFor("600101");
  assert.ok(points.length >= 200, `14:24 时应完整保留 09:30~14:24 全部日内分时点，实际仅剩 ${points.length} 个`);
  assert.equal(points[0]?.time, 0, "09:30 首分钟记录不得在 14:00 附近被清空");
  assert.ok((points.at(-1)?.time ?? 0) >= 200, "应持续推进到下午 14:20 之后");
});

test("日内热切换步长后继续推进至下午 14:30，完整保留切换前的当日分时记录", { timeout: 10000 }, () => {
  const dayStart1m = 100020;
  const owner = new MarketChartProjection({ ticks_per_day: 255, auction_ticks: 15, closing_auction_ticks: 3, day_start_tick: dayStart1m });
  // 上午 09:30 ~ 10:30（offset 15..75）
  for (let offset = 15; offset <= 75; offset += 1) {
    owner.upsertFrames([quote(dayStart1m + offset + 1, (offset - 14) * 100, "600101")]);
  }
  const beforeSwitch = owner.pricePointsFor("600101").length;
  assert.ok(beforeSwitch >= 60);
  // 10:30 热切换为 10s/t（ticks_per_day = 1530, auction_ticks = 90, closing_auction_ticks = 18）
  const alignedDayStart10s = 100020 + 76 - 456;
  owner.hotSwitchTiming(new TradingTimeline({
    ticks_per_day: 1530,
    auction_ticks: 90,
    closing_auction_ticks: 18,
    day_start_tick: alignedDayStart10s,
  }));
  // 推进至 14:30（offset 1350）
  owner.upsertFrames([quote(alignedDayStart10s + 1350 + 1, 9000, "600101")]);
  const afterSwitch = owner.pricePointsFor("600101");
  assert.ok(afterSwitch.length > beforeSwitch, "热切换后当日已有分时记录必须保留");
  assert.equal(afterSwitch[0]?.time, 0, "热切换后 09:30 起点必须仍在");
});
