import assert from "node:assert/strict";
import { ChartSettingsFixture, RequiredChildrenFixture } from "../test-support/ChartSettingsFixture.tsx";
import { MarketKlinePanel, MacdPanel, KlineDetails } from "./MarketKlinePanel.tsx";
import { test } from "vitest";
import { createElement, type ComponentProps } from "react";
import { Provider } from "react-redux";
import { configureStore } from "@reduxjs/toolkit";
import { chartSettingsReducer, setChartAverageSettings } from "../store/chart-settings-slice.ts";
import { renderToStaticMarkup } from "react-dom/server";
import { aggregateCandles, MobileKlineProjection } from "../mobile/market-model.ts";
const START_DATE = Date.parse("2030-01-01T00:00:00Z") / 1000;

test("共用 K 线包含五条可选均线、手机版蜡烛与量柱及缩放控件", { timeout: 10000 }, () => {
  const dailyCandles = Array.from({ length: 75 }, (_, i) => ({ time: (START_DATE + i * 86400) as import("lightweight-charts").UTCTimestamp, open: 10, high: 12, low: 9, close: 11, rawPrices: { open: "1000", high: "1200", low: "900", close: "1100" }, volume: 250 }));
  const html = renderToStaticMarkup(createElement(ChartSettingsFixture, null, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period: "日K", indicatorCalculator: null })));
  assert.match(html, /msd-candle-chart/);
  assert.match(html, /msd-k-volume/);
  assert.match(html, /MA60:11.000/);
  assert.equal((html.match(/aria-label="MA\d+：[^"]*"/g) ?? []).length, 5);
  assert.match(html, /msd-chart-tools/);
});
test("共享K线实际消费自定义周期及显示开关，不再保留固定五线owner", { timeout: 10000 }, () => {
  const preferenceStore = configureStore({ reducer: { chartSettings: chartSettingsReducer } });
  preferenceStore.dispatch(setChartAverageSettings([{ period: 3, visible: true }, { period: 25, visible: false }]));
  const dailyCandles = Array.from({ length: 30 }, (_, index) => ({ time: (START_DATE + index * 86400) as import("lightweight-charts").UTCTimestamp, open: 9, high: 12, low: 9, close: 11, rawPrices: { open: "900", high: "1200", low: "900", close: "1100" }, volume: 100 }));
  const html = renderToStaticMarkup(createElement(RequiredChildrenFixture<ComponentProps<typeof Provider>>, { component: Provider, props: { store: preferenceStore } }, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period: "日K", indicatorCalculator: null })));
  assert.match(html, /aria-label="MA3：11\.000"/);
  assert.match(html, /<polyline class="ma3" aria-label="MA3曲线"[^>]*points="[^" ]+,/);
  assert.doesNotMatch(html, /<polyline class="ma25"|MA5：|MA60：/);
});

test("共用K线显示元价、手数量及真实公历交易日期坐标，不回退相对日序", { timeout: 10000 }, () => {
  const dailyCandles = Array.from({ length: 75 }, (_, index) => ({ time: (START_DATE + index * 86400) as import("lightweight-charts").UTCTimestamp, open: 10, high: 12, low: 9, close: 11, volume: 250 }));
  const html = renderToStaticMarkup(createElement(ChartSettingsFixture, null, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period: "日K", indicatorCalculator: null })));
  assert.match(html, /aria-label="价格坐标，单位为元"/);
  assert.match(html, /aria-label="成交量坐标，单位为手"/);
  assert.match(html, /aria-label="公历交易日期坐标"/);
  assert.match(html, />12\.00<\/span>/);
  assert.match(html, />9\.00<\/span>/);
  assert.match(html, />2\.5<\/span>/);
  assert.match(html, />2030-01-04<\/span>/);
  assert.match(html, />2030-03-16<\/span>/);
  assert.doesNotMatch(html, /1970-|NaN|Infinity/);
});

test("共用 MACD 全零居中，小幅值撑满纵轴并按当前窗口槽位绘制", { timeout: 10000 }, () => {
  const candles = Array.from({ length: 35 }, (_, i) => ({ time: (START_DATE + i * 86400) as import("lightweight-charts").UTCTimestamp, open: 10, high: 12, low: 9, close: 11 }));
  const projection = MobileKlineProjection.fromInputs(candles, { capacity: 30, offsetFromEnd: 0 }, { kind: "idle" });
  const render = (value: number) => renderToStaticMarkup(createElement(MacdPanel, { projection, result: { kind: "ready", value: { macd: { dif: candles.map(() => value), dea: candles.map(() => 0), histogram: candles.map(() => value) }, candleKdj: { k: [], d: [], j: [] }, priceKdj: { k: [], d: [], j: [] } } } }));
  const zero = render(0);
  assert.equal((zero.match(/<line /g) ?? []).length, 30);
  assert.match(zero, /y1="36" y2="36"/);
  const small = render(.001);
  assert.match(small, /y1="68" y2="4"/);
  assert.match(small, new RegExp(`x1="${projection.slotFor(0).center}"`));
  assert.doesNotMatch(small, /NaN|Infinity/);
  const tiny = render(1e-10);
  assert.match(tiny, />1\.00e-10<\/span>/);
  assert.match(tiny, />5\.00e-11<\/span>/);
  assert.match(tiny, /y1="68" y2="4"/);
});
test("奇数股历史的成交量坐标不会把半股传给真实成交量格式化器", { timeout: 10000 }, () => {
  const dailyCandles = [{ time: START_DATE as import("lightweight-charts").UTCTimestamp, open: 10, high: 12, low: 9, close: 11, volume: 3 }];
  const html = renderToStaticMarkup(createElement(ChartSettingsFixture, null, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period: "日K", indicatorCalculator: null })));
  assert.match(html, />0\.03<\/span>/);
  assert.match(html, />0\.02<\/span>/);
});
test("高位平价使用可表示的坐标留白，SVG与刻度不产生NaN", { timeout: 10000 }, () => {
  const dailyCandles = [{ time: START_DATE as import("lightweight-charts").UTCTimestamp, open: 1e16, high: 1e16, low: 1e16, close: 1e16, volume: 0 }];
  const html = renderToStaticMarkup(createElement(ChartSettingsFixture, null, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period: "日K", indicatorCalculator: null })));
  assert.doesNotMatch(html, /NaN|Infinity/);
  assert.match(html, /aria-label="价格坐标，单位为元"/);
  const width = html.match(/--kline-axis-width:(\d+)px/);
  assert.ok(width && Number(width[1]) >= 148, "高位坐标必须保留足够文字宽度，不能溢入图形或被固定54px裁切");
});
test("共用 MACD 显式展示宿主不可用与真实错误", { timeout: 10000 }, () => {
  const projection = MobileKlineProjection.fromInputs([], { capacity: 72, offsetFromEnd: 0 }, { kind: "idle" });
  for (const result of [{ kind: "unavailable" }, { kind: "error", message: "测试错误" }] as const) {
    const html = renderToStaticMarkup(createElement(MacdPanel, { projection, result }));
    assert.match(html, /role="alert"/);
    assert.match(html, result.kind === "error" ? /测试错误/ : /尚未就绪/);
    assert.doesNotMatch(html, /<svg/);
  }
});

test("详情读取所选蜡烛，涨跌使用前收，股转手且不虚构成交额", { timeout: 10000 }, () => {
 const html = renderToStaticMarkup(createElement(KlineDetails, { candle: { time: (START_DATE + 86400) as import("lightweight-charts").UTCTimestamp, open: 10, high: 12, low: 9, close: 11, volume: 250 }, previousClose: 10, averages: [{ days: 5, color: "red", value: 10.1234 }], onClose() {} }));
 assert.match(html, /2030年01月02日/); assert.match(html, /\+10.00%/); assert.match(html, /2.5手/);
 assert.match(html, /成交额<\/dt><dd>—/); assert.match(html, /10.123/); assert.match(html, /关闭K线详细信息/);
});

test("详情优先精确Cents，聚合周期明确标注起始日，并展示换手率", { timeout: 10000 }, () => {
 const html = renderToStaticMarkup(createElement(KlineDetails, { period: "周K", floatShares: 200000, candle: { time: START_DATE as import("lightweight-charts").UTCTimestamp, open: 0, high: 0, low: 0, close: 0, volume: 5000, rawPrices: {open:"1001",high:"1010",low:"999",close:"1005"} }, previousRawClose: "1000", averages: [], onClose() {} }));
 assert.match(html, /周K起始日/); assert.match(html, /10.05/); assert.match(html, /\+0.05/); assert.match(html, /\+0.50%/);
 assert.match(html, /换手率<\/dt><dd>2\.50%/);
});

test("真实周K聚合保留高位精确OHLC与前收差额", { timeout: 10000 }, () => {
 const dates = ["2030-01-07", "2030-01-08", "2030-01-09", "2030-01-10", "2030-01-11", "2030-01-14", "2030-01-15", "2030-01-16", "2030-01-17", "2030-01-18"];
 const daily = dates.map((date, index) => ({ time: (Date.parse(`${date}T00:00:00Z`) / 1000) as import("lightweight-charts").UTCTimestamp, open: 1, high: 1, low: 1, close: 1, rawPrices: {open:"900719925474099301", high:"900719925474099399", low:"900719925474099300", close:index < 5 ? "900719925474099301" : "900719925474099302"} }));
 const weekly = aggregateCandles(daily, "周K");
 assert.equal(weekly[1].rawPrices?.high, "900719925474099399");
 assert.equal(weekly.length, 2);
 assert.equal(weekly[0].rawPrices?.close, "900719925474099301");
 const html = renderToStaticMarkup(createElement(KlineDetails, {period:"周K", candle:weekly[1], previousRawClose:weekly[0].rawPrices!.close, averages:[], onClose() {}}));
 assert.match(html, /9007199254740993.02/); assert.match(html, /\+0.01/);
});

test("共享季年K消费者使用真实公历边界，不把新增选项仍画成日K", { timeout: 10000 }, () => {
 const dates = ["2029-12-31", "2030-01-02", "2030-03-29", "2030-04-01", "2031-01-02"];
 const dailyCandles = dates.map((date, index) => ({ time: (Date.parse(`${date}T00:00:00Z`) / 1000) as import("lightweight-charts").UTCTimestamp, open: 10 + index, high: 12 + index, low: 9 + index, close: 11 + index, volume: 100 }));
 for (const [period, count, note] of [["季K", 4, "公历自然季度"], ["年K", 3, "公历自然年"]] as const) {
   const html = renderToStaticMarkup(createElement(ChartSettingsFixture, null, createElement(MarketKlinePanel, { code: "600101", dailyCandles, period, indicatorCalculator: null })));
   assert.match(html, new RegExp(`data-kline-count="${count}"`));
   assert.ok(html.includes(note));
   assert.doesNotMatch(html, /游戏交易日合并|5\/20|NaN|Infinity/);
 }
});
