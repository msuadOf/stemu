// @vitest-environment jsdom
import { act, render, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { MinuteKlinePanel as Panel, MinuteKlineDay } from "./MinuteKlinePanel.tsx";
import { minuteVolumeBarHeight } from "./minute-kline.ts";
import { afterEach, test } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { CurrentMinuteHistoryResponse } from "../host/current-minute-history.ts";

afterEach(cleanup);

test("分钟K面板只提供当天实时数据，不提供历史日期表单", { timeout: 10000 }, () => {
  const html = renderToStaticMarkup(React.createElement(Panel, { scopeKey: "1:0", code: "600001", currentDate: "2030-01-10", period: 15 }));
  assert.match(html, /15分钟K线（当前交易日）/);
  assert.match(html, /日结后仅保留日K/);
  assert.doesNotMatch(html, /<form|起始日期|查询历史K线|2030-01-09/);
});

test("自然日尚未同步时不查询、不伪造日期", { timeout: 10000 }, () => {
  const html = renderToStaticMarkup(React.createElement(Panel, { scopeKey: "1:0", code: "600001", currentDate: null, period: 120 }));
  assert.match(html, /当前自然日尚未同步/);
  assert.doesNotMatch(html, /<form|type="date"/);
});

type LiveResponse = CurrentMinuteHistoryResponse;
function liveResponse(date: string, bars: LiveResponse["bars"] = []): LiveResponse {
  return { code: "600001", date, live: true, trading: true, phase: "Continuous", bars };
}
function mountLive(currentMinuteOfDay: number | null = null) {
  const requests: { code: string; resolve: (value: LiveResponse) => void; reject: (error: Error) => void }[] = [];
  const queryCurrentMinuteHistory = ({ code }: { code: string }) => new Promise<LiveResponse>((resolve, reject) => requests.push({ code, resolve, reject }));
  const element = (currentDate: string, tickRefreshKey: number) => React.createElement(Panel, {
    queryCurrentMinuteHistory, tickRefreshKey, scopeKey: "market:1", code: "600001", currentDate, period: 5, currentMinuteOfDay,
  });
  const view = render(element("2030-01-02", 1));
  return {
    requests, content: () => view.container.innerHTML, dispose: view.unmount,
    changeDate(date: string) { view.rerender(element(date, 2)); },
  };
}

test("实时分钟使用真实空bar、不合成K线，切换日期丢弃迟到响应且失败不显示旧日", { timeout: 10000 }, async () => {
  const ui = mountLive();
  try {
    assert.equal(ui.requests.length, 1);
    ui.changeDate("2030-01-03");
    assert.equal(ui.requests.length, 2);
    await act(async () => { ui.requests[0].resolve(liveResponse("2030-01-02")); });
    assert.doesNotMatch(ui.content(), /2030-01-02（实时）/);
    await act(async () => { ui.requests[1].reject(new Error("当前查询失败")); });
    assert.match(ui.content(), /当前查询失败/);
    assert.doesNotMatch(ui.content(), /2030-01-02（实时）/);
  } finally { ui.dispose(); }
});

test("当前分钟查询返回空成交列表时不生成分时或K线柱", { timeout: 10000 }, async () => {
  const ui = mountLive();
  try {
    await act(async () => { ui.requests[0].resolve(liveResponse("2030-01-02", [])); });
    assert.match(ui.content(), /当前尚无真实分钟成交，不生成K线柱/);
    assert.doesNotMatch(ui.content(), /<svg/);
  } finally { ui.dispose(); }
});

test("形成中分钟桶按 engine 墙钟分钟匹配并显示09:30而非00:00", { timeout: 10000 }, async () => {
  const ui = mountLive(570);
  try {
    await act(async () => { ui.requests[0].resolve(liveResponse("2030-01-02", [{
      minute_of_day: 570, phase: "Continuous", open: "100", high: "110", low: "90", close: "105",
      volume_shares: "100", turnover_cents: "10250", trade_count: "2",
    }])); });
    const content = ui.content();
    assert.match(content, /观察时刻 09:30/);
    assert.match(content, /09:30 连续竞价（形成中）/);
    assert.doesNotMatch(content, /观察时刻 00:00/);
  } finally { ui.dispose(); }
});

test("当前分钟宿主返回其他自然日时显式拒绝", { timeout: 10000 }, async () => {
  const ui = mountLive();
  try {
    await act(async () => { ui.requests[0].resolve(liveResponse("2030-01-01")); });
    assert.match(ui.content(), /自然日错配/);
    assert.doesNotMatch(ui.content(), /2030-01-01（实时）/);
  } finally { ui.dispose(); }
});

test("分钟K价格与成交量共享主图坐标布局并遵守红涨空心、绿跌实心", { timeout: 10000 }, () => {
  const bars = [
    { date: "2030-01-02", minute_of_day: 570, phase: "Continuous" as const, open: "100", high: "110", low: "90", close: "105", volume_shares: "100", turnover_cents: "10250", trade_count: "2" },
    { date: "2030-01-02", minute_of_day: 575, phase: "Continuous" as const, open: "105", high: "106", low: "95", close: "98", volume_shares: "200", turnover_cents: "20100", trade_count: "3" },
  ];
  const html = renderToStaticMarkup(React.createElement(MinuteKlineDay, { date: "2030-01-02", bars, period: 5 }));
  assert.match(html, /分钟K价格坐标，单位为元/);
  assert.match(html, /分钟K成交量坐标，单位为股/);
  assert.match(html, /09:30/);
  assert.match(html, /<g class="rise"/);
  assert.match(html, /<g class="fall"/);
  assert.match(html, /class="upper-wick"/);
  assert.match(html, /class="lower-wick"/);
  assert.match(html, /class="rise"[^>]*>/);
  assert.match(html, /分钟K成交量/);
});

test("分钟量柱极小股数仍显示至少一像素且最大值保持满高", { timeout: 10000 }, () => {
  const maximum = 18446744073709551615n;
  assert.equal(minuteVolumeBarHeight(1n, maximum), 1);
  assert.equal(minuteVolumeBarHeight(maximum, maximum), 62);
  assert.equal(minuteVolumeBarHeight(0n, maximum), 0);
  const bars = [
    { date: "2030-01-02", minute_of_day: 570, phase: "Continuous" as const, open: "9223372036854775807", high: "9223372036854775807", low: "9223372036854775806", close: "9223372036854775806", volume_shares: "18446744073709551615", turnover_cents: "170141183460469231704017187605319778305", trade_count: "1" },
    { date: "2030-01-02", minute_of_day: 571, phase: "Continuous" as const, open: "9223372036854775807", high: "9223372036854775807", low: "9223372036854775806", close: "9223372036854775806", volume_shares: "1", turnover_cents: "9223372036854775806", trade_count: "1" },
  ];
  const html = renderToStaticMarkup(React.createElement(MinuteKlineDay, { date: "2030-01-02", bars, period: 1 }));
  assert.match(html, /<g class="fall"/);
  assert.match(html, /class="fall"[^>]*x="[^"]+" y="69" width="4" height="1"/);
  assert.match(html, /class="fall"[^>]*x="[^"]+" y="8" width="4" height="62"/);
});
