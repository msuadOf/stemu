import assert from "node:assert/strict";
import * as component from "./DesktopIntradayChart.tsx";
import { test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MobileIntradayProjection } from "../mobile/market-model.ts";

// 折线、竞价点、量柱与指标的几何断言已迁移到 intraday-scene.test.ts（同一 0–100 坐标）与
// intraday-canvas-renderer.test.ts（Canvas 绘制）；此处只验证静态 DOM / SVG 层与可访问描述。
const base = { market: { last_close: "1000" }, minutePoints: [], auctionPoints: [], trades: [], elapsedMinutes: 0, totalMinutes: 240, gameDay: 0, gameTick: 0 };
type Inputs = Parameters<typeof MobileIntradayProjection.fromInputs>[0];
function render(inputs: Partial<Inputs> = {}, extra: Partial<Parameters<typeof component.DesktopIntradayChart>[0]> = {}) {
  return renderToStaticMarkup(createElement(component.DesktopIntradayChart, { projection: MobileIntradayProjection.fromInputs({ ...base, ...inputs } as Inputs), lastClose: "1000", indicator: "volume", result: { kind: "idle" }, ...extra }));
}

test("空分时展示昨收、全天时间轴及等待状态，不渲染 SVG 折线", { timeout: 10000 }, () => {
  const html = render();
  for (const text of ["09:15", "09:30", "11:30/13:00", "15:00", "昨收 10.00", "等待行情", "0.00%", "竞价累计量", "分钟成交量"]) assert.ok(html.includes(text), text);
  assert.ok(!html.includes("<polyline"));
});

test("动态序列由隐藏于辅助技术的 Canvas 绘制，静态 SVG 保留可访问描述", { timeout: 10000 }, () => {
  const html = render({ minutePoints: [{ time: 0, value: 10, volume: 100 }, { time: 1, value: 11, volume: 200 }] });
  assert.match(html, /<canvas class="intraday-price-canvas" aria-hidden="true"/);
  assert.match(html, /<canvas class="intraday-volume-canvas" aria-hidden="true"/);
  assert.match(html, /class="intraday-price-plot"[^>]*role="img"[^>]*aria-label="全天分时走势/);
  assert.match(html, /class="intraday-volume-plot"[^>]*aria-label="全天量能/);
});

test("竞价存在时以 SVG desc 说明参考轴与更新点含义", { timeout: 10000 }, () => {
  const html = render({ auctionPoints: [{ time: 0, value: null, volume: 0, buy: false }, { time: 1, value: 11, volume: 100, buy: true }] }, { indicator: "none" });
  assert.ok(html.includes("<desc>无指示价时沿昨收0%参考轴显示"));
  assert.ok(!render({}, { indicator: "none" }).includes("<desc>"));
});

test("昨收文字保留精确分值，不由近似坐标反算", { timeout: 10000 }, () => {
  const lastClose = "9007199254740993";
  const html = renderToStaticMarkup(createElement(component.DesktopIntradayChart, { projection: MobileIntradayProjection.fromInputs({ ...base, market: { last_close: lastClose } }), lastClose, indicator: "none", result: { kind: "idle" } }));
  assert.ok(html.includes("昨收 90071992547409.93"));
});

test("分时0%轴在单边上涨、单边下跌、空行情和日内极值变化时始终居中", { timeout: 10000 }, () => {
  for (const minutePoints of [[], [{ time: 0, value: 11 }, { time: 1, value: 12 }], [{ time: 0, value: 9 }, { time: 1, value: 8 }], [{ time: 0, value: 11 }]]) {
    const html = render({ minutePoints }, { indicator: "none" });
    assert.match(html, /y1="50" y2="50" class="intraday-baseline"/);
    assert.match(html, /intraday-percent-label[^>]*style="top:50%">0\.00%/);
  }
  const html = render({ minutePoints: [{ time: 0, value: 11 }] }, { indicator: "none", dayRange: { high: 13, low: 9, volume: 100 } });
  assert.match(html, /y1="50" y2="50" class="intraday-baseline"/);
  assert.ok(html.includes('top:0%">13.00'));
  assert.ok(html.includes('top:100%">7.00'));
});

test("分时单边上涨刻度按昨收对称展开", { timeout: 10000 }, () => {
  const html = render({ minutePoints: [{ time: 0, value: 11 }, { time: 1, value: 12 }] }, { indicator: "none" });
  assert.ok(html.includes('top:0%">12.00'));
  assert.ok(html.includes('top:100%">8.00'));
  assert.ok(!html.includes("NaN"));
});

test("零成交 OHLC 占位不污染对称竞价价域刻度", { timeout: 10000 }, () => {
  const auctionPoints = [{ time: 0, value: 11, volume: 100, buy: true }, { time: 1, value: 12, volume: 200, buy: true }];
  assert.ok(render({ auctionPoints }, { indicator: "none", dayRange: { high: 20, low: 8, volume: 100 } }).includes('top:0%">20.00'));
  const html = render({ auctionPoints }, { indicator: "none", dayRange: { high: 10, low: 10, volume: 0 } });
  assert.ok(html.includes('top:0%">12.00'));
  assert.ok(html.includes('top:100%">8.00'));
});

test("MACD 副图标题在结果就绪后列出指标线", { timeout: 10000 }, () => {
  const array = [0.01, -0.01];
  const minutePoints = [{ time: 0, value: 10 }, { time: 1, value: 10.01 }];
  assert.ok(render({ minutePoints }, { indicator: "macd", result: { kind: "ready", value: { macd: { dif: array, dea: array, histogram: array }, priceKdj: { k: array, d: array, j: array }, candleKdj: { k: [], d: [], j: [] } } } }).includes("MACD DIF / DEA"));
  assert.ok(!render({ minutePoints }, { indicator: "none" }).includes("intraday-secondary"));
});
