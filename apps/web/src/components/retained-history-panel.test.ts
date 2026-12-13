// @vitest-environment jsdom
import { act, fireEvent, render, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { RetainedHistoryPanel as Panel } from "./RetainedHistoryPanel.tsx";
import { afterEach, test } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { MarketHistoryPage, MarketHistoryRequest } from "../host/market-history.ts";

afterEach(cleanup);

test("日期分页只提供归档日K，不提供五日分时或日期分钟成交", { timeout: 10000 }, () => {
  const query = async () => { throw new Error("SSR不能读取宿主"); };
  const html = renderToStaticMarkup(React.createElement(Panel, { query, scopeKey: "1:0", code: "600001", currentDate: "2030-01-10" }));
  assert.match(html, /历史日K起始日期/);
  assert.match(html, /每页31个自然日/);
  assert.doesNotMatch(html, /五日分时|长期分钟历史/);
});

function mount() {
  const requests: { request: MarketHistoryRequest; resolve: (value: MarketHistoryPage) => void; reject: (error: Error) => void }[] = [];
  const query = (request: MarketHistoryRequest): Promise<MarketHistoryPage> => new Promise((resolve, reject) => requests.push({ request, resolve, reject }));
  const element = (scopeKey: string, code: string) => React.createElement(Panel, { query, scopeKey, code, currentDate: "2030-01-10" });
  const view = render(element("1:0", "600001"));
  const click = (name: string) => {
    const button = view.getByRole("button", { name });
    assert.ok(!button.hasAttribute("disabled"));
    fireEvent.click(button);
  };
  return {
    requests, click, dispose: view.unmount, content: () => view.container.textContent,
    markup: () => view.container.innerHTML, submit: () => click("查询范围"),
    dates: () => Array.from(view.container.querySelectorAll("h4"), heading => heading.textContent.slice(0, 10)),
    replace() { view.rerender(element("2:9", "000001")); },
    change() { fireEvent.change(view.getByLabelText("历史日K起始日期"), { target: { value: "2030-01-02" } }); },
  };
}

function page(request: MarketHistoryRequest, date: string, next: string | null): MarketHistoryPage {
  const daily_candle = { time: Date.parse(`${date}T00:00:00Z`) / 1000, open: "1000", high: "1100", low: "950", close: "1050", volume: 150, trade_stats: { turnover_cents: "155000", trade_count: 3 } };
  return { code: request.code, entries: [{ date, availability: "Traded", bars: [], daily_candle }], next_cursor: next, settled_through: "2030-01-09" };
}

test("日期窗口下一页使用日期游标，前页缓存不重新读取宿主", { timeout: 10000 }, async () => {
  const ui = mount();
  try {
    ui.change(); ui.submit();
    await act(async () => { ui.requests[0].resolve(page(ui.requests[0].request, "2030-01-02", "2030-01-02")); }); ui.click("下一页");
    assert.equal(ui.requests[1].request.after, "2030-01-02");
    await act(async () => { ui.requests[1].resolve(page(ui.requests[1].request, "2030-01-03", null)); }); assert.equal(ui.dates()[0], "2030-01-03");
    ui.click("上一页"); assert.equal(ui.dates()[0], "2030-01-02");
    assert.match(ui.markup(), /日K开\/高\/低\/收（元）/);
    assert.match(ui.markup(), /10.00／11.00／9.50／10.50/);
    assert.match(ui.markup(), />1550</);
    assert.doesNotMatch(ui.markup(), /真实稀疏分钟|<svg/);
    assert.equal(ui.requests.length, 2);
  } finally { ui.dispose(); }
});

test("证券/account/generation或筛选变化丢弃迟到成功和错误，当前错误显式展示", { timeout: 10000 }, async () => {
  const ui = mount();
  try {
    ui.submit(); ui.replace();
    await act(async () => { ui.requests[0].resolve(page(ui.requests[0].request, "2030-01-03", null)); }); assert.deepEqual(ui.dates(), []);
    ui.submit(); ui.change(); await act(async () => { ui.requests[1].reject(new Error("旧范围错误")); }); assert.doesNotMatch(ui.content(), /旧范围错误/);
    ui.submit(); await act(async () => { ui.requests[2].reject(new Error("当前读取失败")); }); assert.match(ui.content(), /当前读取失败/);
  } finally { ui.dispose(); }
});
