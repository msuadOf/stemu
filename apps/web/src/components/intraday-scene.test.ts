import assert from "node:assert/strict";
import { test } from "vitest";
import { MobileIntradayProjection, intradayChartX } from "../mobile/market-model.ts";
import { buildIntradayScene, nearestVolumeMark, type IntradaySceneInput } from "./intraday-scene.ts";

const base = { market: { last_close: "1000" }, minutePoints: [], auctionPoints: [], trades: [], elapsedMinutes: 0, totalMinutes: 240, gameDay: 0, gameTick: 0 };
type Inputs = Parameters<typeof MobileIntradayProjection.fromInputs>[0];
function scene(inputs: Partial<Inputs>, extra: Partial<IntradaySceneInput> = {}) {
  return buildIntradayScene({ projection: MobileIntradayProjection.fromInputs({ ...base, ...inputs } as Inputs), lastClose: "1000", indicator: "none", result: { kind: "idle" }, ...extra });
}
const cx = (minute: number) => intradayChartX({ phase: "continuous", minute });
const ax = (minute: number) => intradayChartX({ phase: "auction", minute });

test("空分时只有昨收参考轴，不伪造成交曲线", { timeout: 10000 }, () => {
  const s = scene({}, { indicator: "volume" });
  assert.equal(s.empty, true);
  assert.deepEqual(s.priceLine, []);
  assert.equal(s.rows[2]!.y, 50);
  assert.equal(s.rows[2]!.value, 10);
  assert.equal(s.secondary.kind, "volume");
});

test("竞价缺价使用参考轴，连续价格与成交量共享固定槽位", { timeout: 10000 }, () => {
  const s = scene({ auctionPoints: [{ time: 0, value: 11, volume: 200, buy: true }, { time: 1, value: null, volume: 0, buy: false }, { time: 2, value: 9, volume: 100, buy: false }], minutePoints: [{ time: 0, value: 10, volume: 100 }, { time: 29, value: 12, volume: 500 }] }, { indicator: "volume" });
  assert.equal(s.auctionUpdates.length, 2);
  assert.deepEqual(s.priceLine, [{ x: 16, y: 50 }, { x: cx(29), y: 0 }]);
  assert.ok(s.secondary.kind === "volume");
  assert.ok(s.secondary.marks.some(mark => mark.x === cx(29) && mark.volume === 500));
  assert.ok(cx(29) < 30);
});

test("小幅 MACD 使用实际数值范围，全零居中且全负可见", { timeout: 10000 }, () => {
  for (const [values, expected] of [[[0.01, -0.01], [5, 95]], [[0, 0], [50, 50]], [[-0.01, -0.02], [50, 95]]] as const) {
    const array = [...values];
    const s = scene({ minutePoints: [{ time: 0, value: 10 }, { time: 1, value: 10.01 }] }, { indicator: "macd", result: { kind: "ready", value: { macd: { dif: array, dea: array, histogram: array }, priceKdj: { k: array, d: array, j: array }, candleKdj: { k: [], d: [], j: [] } } } });
    assert.ok(s.secondary.kind === "indicator");
    assert.deepEqual(s.secondary.lines[0]!.points, [{ x: cx(0), y: expected[0] }, { x: cx(1), y: expected[1] }]);
    assert.equal(s.secondary.histogram.length, 2);
  }
});

test("MACD 结果未就绪时为 pending，不绘制旧线", { timeout: 10000 }, () => {
  const s = scene({ minutePoints: [{ time: 0, value: 10 }] }, { indicator: "kdj", result: { kind: "idle" } });
  assert.deepEqual(s.secondary, { kind: "pending", name: "KDJ" });
});

test("分时单边上涨按昨收对称展开，0%轴保持正中", { timeout: 10000 }, () => {
  const s = scene({ minutePoints: [{ time: 0, value: 11 }, { time: 1, value: 12 }] });
  assert.deepEqual(s.priceLine, [{ x: 16, y: 25 }, { x: 16.351464435146443, y: 0 }]);
  assert.equal(s.rows[0]!.value.toFixed(2), "12.00");
  assert.equal(s.rows[4]!.value.toFixed(2), "8.00");
});

test("唯一上涨价格保持真实点位且不产生非法坐标", { timeout: 10000 }, () => {
  const s = scene({ minutePoints: [{ time: 0, value: 11 }, { time: 1, value: 11 }] });
  assert.deepEqual(s.priceLine, [{ x: 16, y: 0 }, { x: 16.351464435146443, y: 0 }]);
  assert.ok(s.priceLine.every(point => Number.isFinite(point.x) && Number.isFinite(point.y)));
});

test("当日权威 OHLC 极值纳入价域；零成交占位不纳入", { timeout: 10000 }, () => {
  const withRange = scene({ minutePoints: [{ time: 0, value: 11 }] }, { dayRange: { high: 13, low: 9, volume: 100 } });
  assert.equal(withRange.rows[0]!.value.toFixed(2), "13.00");
  assert.equal(withRange.rows[4]!.value.toFixed(2), "7.00");
  assert.deepEqual(withRange.priceLine, [{ x: 16, y: 33.33333333333333 }]);
  const auction = { auctionPoints: [{ time: 0, value: 11, volume: 100, buy: true }, { time: 1, value: 12, volume: 200, buy: true }] };
  assert.equal(scene(auction, { dayRange: { high: 20, low: 8, volume: 100 } }).rows[0]!.value.toFixed(2), "20.00");
  const zero = scene(auction, { dayRange: { high: 10, low: 10, volume: 0 } });
  assert.equal(zero.rows[0]!.value.toFixed(2), "12.00");
  assert.equal(zero.rows[4]!.value.toFixed(2), "8.00");
});

test("竞价 null 槽使用昨收参考轴，更新点只标有效指示变化", { timeout: 10000 }, () => {
  const s = scene({ auctionPoints: [{ time: 0, value: null, volume: 0, buy: false }, { time: 1, value: 11, volume: 100, buy: true }, { time: 2, value: null, volume: 0, buy: false }] });
  assert.equal(s.hasAuction, true);
  assert.deepEqual(s.auctionLine, [{ x: 0, y: 50 }, { x: 0.16161616161616163, y: 0 }, { x: 0.32323232323232326, y: 50 }]);
  assert.deepEqual(s.auctionUpdates, [{ x: ax(1), y: 0 }]);
});

test("连续竞价有成交只绘折线，不添加更新点", { timeout: 10000 }, () => {
  const s = scene({ minutePoints: [{ time: 0, value: 10, volume: 100 }, { time: 1, value: 11, volume: 200 }] });
  assert.equal(s.priceLine.length, 2);
  assert.deepEqual(s.auctionUpdates, []);
});

test("竞价结束与首个连续槽不同价时在09:30连接", { timeout: 10000 }, () => {
  const s = scene({ auctionPoints: [{ time: 99, value: 11, volume: 100, buy: true }], minutePoints: [{ time: 0, value: 12, volume: 200 }] });
  assert.deepEqual(s.sessionJoin, [{ x: 16, y: 25 }, { x: 16, y: 0 }]);
  assert.equal(s.auctionUpdates.length, 1);
  assert.deepEqual(s.priceLine, [{ x: 16, y: 0 }]);
});

test("缺09:30端点或同价时不补跨阶段线", { timeout: 10000 }, () => {
  for (const [auctionPoints, minutePoints] of [
    [[], [{ time: 0, value: 12 }]],
    [[{ time: 99, value: 11, volume: 100, buy: true }], []],
    [[{ time: 98, value: 11, volume: 100, buy: true }], [{ time: 0, value: 12 }]],
    [[{ time: 99, value: 11, volume: 100, buy: true }], [{ time: 1, value: 12 }]],
    [[{ time: 99, value: 11, volume: 100, buy: true }], [{ time: 0, value: 11 }]],
  ] as const) {
    assert.deepEqual(scene({ auctionPoints, minutePoints } as Partial<Inputs>).sessionJoin, []);
  }
});

test("均价线只在均价指标下出现，非法均价显式失败", { timeout: 10000 }, () => {
  const minutePoints = [{ time: 0, value: 11 }];
  assert.deepEqual(scene({ minutePoints }, { indicator: "none", averagePoints: [{ time: 0, value: 10.5 }] }).averageLine, []);
  assert.equal(scene({ minutePoints }, { indicator: "intradayAverage", averagePoints: [{ time: 0, value: 10.5 }] }).averageLine.length, 1);
  assert.throws(() => scene({ minutePoints }, { indicator: "intradayAverage", averagePoints: [{ time: 0, value: 0 }] }), /真实有限正价/);
});

test("悬停读数选最近的有量槽位，越界或零量返回 null", { timeout: 10000 }, () => {
  const marks = [{ x: 10, height: 50, buy: true, phase: "continuous" as const, time: 0, volume: 100 }, { x: 11, height: 0, buy: false, phase: "continuous" as const, time: 1, volume: 0 }, { x: 12, height: 20, buy: false, phase: "continuous" as const, time: 2, volume: 300 }];
  assert.equal(nearestVolumeMark(marks, 11.2)?.time, 2);
  assert.equal(nearestVolumeMark(marks, 50), null);
  assert.throws(() => nearestVolumeMark(marks, Number.NaN), /有限数/);
});
