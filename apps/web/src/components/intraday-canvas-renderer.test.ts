import assert from "node:assert/strict";
import { test } from "vitest";
import { drawMobileVolumeLayer, drawPriceLayer, drawSecondaryLayer, readChartPalette, type Canvas2D } from "./intraday-canvas-renderer.ts";
import type { IntradayScene } from "./intraday-scene.ts";

type Call = [string, ...unknown[]];
function recorder() {
  const calls: Call[] = [];
  const ctx: Canvas2D & { calls: Call[] } = {
    calls,
    lineWidth: 1, strokeStyle: "", fillStyle: "", lineJoin: "miter", lineCap: "butt",
    setTransform: (...args) => { calls.push(["setTransform", ...args]); },
    clearRect: (...args) => { calls.push(["clearRect", ...args]); },
    fillRect: (...args) => { calls.push(["fillRect", ctx.fillStyle, ...args]); },
    strokeRect: (...args) => { calls.push(["strokeRect", ctx.strokeStyle, ...args]); },
    beginPath: () => { calls.push(["beginPath"]); },
    moveTo: (...args) => { calls.push(["moveTo", ...args]); },
    lineTo: (...args) => { calls.push(["lineTo", ...args]); },
    arc: (...args) => { calls.push(["arc", ...args]); },
    stroke: () => { calls.push(["stroke", ctx.strokeStyle, ctx.lineWidth]); },
    fill: () => { calls.push(["fill", ctx.fillStyle]); },
  };
  return ctx;
}
const palette = { line: "#111", rise: "#e00", fall: "#0a0", average: "#ad7900" };
const size = { width: 200, height: 100, dpr: 2 };
const emptyScene: IntradayScene = { signature: "0:empty", indicator: "none", lastCloseText: "10.00", close: 10, high: 11, low: 9, rows: [], empty: true, hasAuction: false, auctionLine: [], auctionUpdates: [], sessionJoin: [], priceLine: [], iopvLine: [], averageLine: [], secondary: { kind: "none" } };

test("主图按设备像素比缩放并清屏，归一化坐标映射到 CSS 像素", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawPriceLayer(ctx, { ...emptyScene, priceLine: [{ x: 0, y: 50 }, { x: 50, y: 0 }, { x: 100, y: 100 }] }, size, palette);
  assert.deepEqual(ctx.calls[0], ["setTransform", 2, 0, 0, 2, 0, 0]);
  assert.deepEqual(ctx.calls[1], ["clearRect", 0, 0, 200, 100]);
  assert.deepEqual(ctx.calls.filter(call => call[0] === "moveTo" || call[0] === "lineTo"), [["moveTo", 0, 50], ["lineTo", 100, 0], ["lineTo", 200, 100]]);
  assert.deepEqual(ctx.calls.at(-1), ["stroke", "#111", 1.5]);
});

test("单点折线与空场景不描线，竞价更新点画实心点", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawPriceLayer(ctx, { ...emptyScene, priceLine: [{ x: 16, y: 0 }], auctionUpdates: [{ x: 10, y: 20 }] }, size, palette);
  assert.equal(ctx.calls.filter(call => call[0] === "stroke").length, 0);
  assert.equal(ctx.calls.filter(call => call[0] === "arc").length, 1);
  assert.deepEqual(ctx.calls.find(call => call[0] === "arc")?.slice(1, 3), [20, 20]);
});

test("均价线使用均价色与细线", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawPriceLayer(ctx, { ...emptyScene, averageLine: [{ x: 0, y: 0 }, { x: 10, y: 10 }] }, size, palette);
  assert.deepEqual(ctx.calls.at(-1), ["stroke", "#ad7900", 1]);
});

test("量柱红买绿卖，零量槽位不绘制，柱底贴副图底边", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawSecondaryLayer(ctx, { kind: "volume", auctionMax: 1, continuousMax: 1, marks: [
    { x: 50, height: 40, buy: true, phase: "continuous", time: 0, volume: 100 },
    { x: 60, height: 0, buy: false, phase: "continuous", time: 1, volume: 0 },
    { x: 70, height: 100, buy: false, phase: "continuous", time: 2, volume: 300 },
  ] }, size, palette);
  const bars = ctx.calls.filter(call => call[0] === "fillRect");
  assert.deepEqual(bars, [["fillRect", "#e00", 99.25, 60, 1.5, 40], ["fillRect", "#0a0", 139.25, 0, 1.5, 100]]);
});

test("MACD 柱从零轴出发，指标线逐条描绘", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawSecondaryLayer(ctx, { kind: "indicator", name: "MACD", histogram: [{ x: 10, y0: 50, y1: 20, positive: true }, { x: 20, y0: 50, y1: 80, positive: false }], lines: [{ name: "DIF", color: "#c35670", points: [{ x: 0, y: 10 }, { x: 10, y: 20 }] }] }, size, palette);
  assert.deepEqual(ctx.calls.filter(call => call[0] === "fillRect"), [["fillRect", "#e00", 19.25, 20, 1.5, 30], ["fillRect", "#0a0", 39.25, 50, 1.5, 30]]);
  assert.deepEqual(ctx.calls.at(-1), ["stroke", "#c35670", 1.5]);
});

test("非法尺寸与缺失调色变量显式失败", { timeout: 10000 }, () => {
  assert.throws(() => drawPriceLayer(recorder(), emptyScene, { width: Number.NaN, height: 1, dpr: 1 }, palette), /非负有限数/);
  assert.throws(() => drawPriceLayer(recorder(), emptyScene, { width: 1, height: 1, dpr: 0 }, palette), /设备像素比/);
  assert.throws(() => readChartPalette({ getPropertyValue: (name: string) => name === "--up" ? "" : "#000" }), /--up/);
  assert.deepEqual(readChartPalette({ getPropertyValue: (name: string) => ` ${name} ` }), { line: "--chart-line", rise: "--up", fall: "--down", average: "--chart-average" });
});

test("移动量柱上涨空心描边、下跌实心填充，零量不画", { timeout: 10000 }, () => {
  const ctx = recorder();
  drawMobileVolumeLayer(ctx, [{ x: 10, height: 50, buy: true }, { x: 20, height: 0, buy: true }, { x: 30, height: 100, buy: false }], size, palette);
  assert.deepEqual(ctx.calls.filter(call => call[0] === "strokeRect" || call[0] === "fillRect"), [["strokeRect", "#e00", 19.75, 50, 0.5, 50], ["fillRect", "#0a0", 59.75, 0, 0.5, 100]]);
});
