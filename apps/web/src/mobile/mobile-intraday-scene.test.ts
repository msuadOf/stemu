import assert from "node:assert/strict";
import { test } from "vitest";
import { MobileIntradayProjection, intradayChartX } from "../market/market-model.ts";
import { buildMobileIntradayScene } from "./mobile-intraday-scene.ts";

// 自 mobile-component-render.test.ts 迁移的 SVG 几何断言：同一投影、同一坐标，改由场景数据验证。
const base = { market: { last_close: "1000" }, minutePoints: [], auctionPoints: [], trades: [], elapsedMinutes: 0, totalMinutes: 240, gameDay: 0, gameTick: 0 };
type Inputs = Parameters<typeof MobileIntradayProjection.fromInputs>[0];
function scene(inputs: Partial<Inputs>, average: { time: number; value: number }[] = []) {
  return buildMobileIntradayScene(MobileIntradayProjection.fromInputs({ ...base, ...inputs } as Inputs), "1000", average);
}

test("09:30 只连接已存在的两个阶段端点，不额外生成更新点", { timeout: 10000 }, () => {
  const overrides = { auctionPoints: [{ time: 99, value: 11, volume: 100, buy: true }], minutePoints: [{ time: 0, value: 12, volume: 200 }], elapsedMinutes: 1 };
  const s = scene(overrides);
  assert.equal(s.priceLayer.sessionJoin.length, 2);
  assert.ok(s.priceLayer.sessionJoin.every(point => point.x === 16));
  assert.equal(s.priceLayer.auctionUpdates.length, 1);
  for (const missing of [{ ...overrides, auctionPoints: [] }, { ...overrides, minutePoints: [] }, { ...overrides, minutePoints: [{ time: 1, value: 12 }] }, { ...overrides, minutePoints: [{ time: 0, value: 11 }] }]) {
    assert.deepEqual(scene(missing).priceLayer.sessionJoin, []);
  }
});

test("竞价 null 沿 0% 参考轴，有效更新画点，原始数据不变；量柱逐点对应", { timeout: 10000 }, () => {
  const auctionPoints = [11, null, 12, 13, null, 14].map((value, time) => ({ time, value, volume: time * 100, buy: value !== null }));
  const s = scene({ auctionPoints, minutePoints: [] });
  assert.equal(s.priceLayer.auctionLine.length, 6);
  assert.equal(s.priceLayer.auctionLine[1]!.y, 50);
  assert.equal(s.priceLayer.auctionLine[4]!.y, 50);
  assert.equal(s.priceLayer.auctionUpdates.length, 4);
  assert.equal(auctionPoints[1]!.value, null);
  assert.equal(s.volumeBars.length, 6);
});

test("量柱高度按竞价与连续分别缩放，上涨标空心、下跌标实心", { timeout: 10000 }, () => {
  const s = scene({ auctionPoints: [{ time: 0, value: 10, volume: 400, buy: true }, { time: 1, value: 10, volume: 200, buy: false }], minutePoints: [{ time: 0, value: 11, volume: 100, buy: true }, { time: 1, value: 10, volume: 200, buy: false }] });
  assert.deepEqual(s.volumeBars.map(bar => bar.height), [100, 50, 50, 100]);
  assert.deepEqual(s.volumeBars.map(bar => bar.buy), [true, false, true, false]);
  assert.equal(s.lastVolume, 200);
});

test("连续竞价有成交只画折线；均价只取可见分钟", { timeout: 10000 }, () => {
  const s = scene({ minutePoints: [{ time: 0, value: 10, volume: 100 }, { time: 1, value: 11, volume: 200 }] }, [{ time: 0, value: 10.5 }, { time: 7, value: 10.6 }]);
  assert.equal(s.priceLayer.priceLine.length, 2);
  assert.deepEqual(s.priceLayer.auctionUpdates, []);
  assert.deepEqual(s.priceLayer.averageLine.map(point => point.x), [intradayChartX({ phase: "continuous", minute: 0 })]);
});

test("同组件用例：null 竞价量保留，阶段独立高度，最新分钟量", { timeout: 10000 }, () => {
  const s = scene({
    auctionPoints: [{ time: 0, value: null, volume: 100_000, buy: false }, { time: 99, value: 12, volume: 50_000, buy: true }],
    minutePoints: [
      { time: 119, value: 10, volume: 100, cumulativeTurnoverCents: "100000", cumulativeVolumeShares: 100 },
      { time: 120, value: 8, volume: 200, cumulativeTurnoverCents: "260000", cumulativeVolumeShares: 300 },
    ],
    gameDay: 3,
  });
  assert.deepEqual(s.volumeBars.map(bar => bar.height), [100, 50, 50, 100]);
  assert.equal(s.priceLayer.auctionUpdates.length, 1);
  assert.equal(s.signature, "3:continuous:120:8:200");
  assert.equal(s.lastVolume, 200);
});
