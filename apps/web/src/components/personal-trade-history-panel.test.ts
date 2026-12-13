// @vitest-environment jsdom
import { act, fireEvent, render, cleanup } from "@testing-library/react";
import assert from "node:assert/strict";
import { PersonalTradeHistoryPanel as Panel } from "./PersonalTradeHistoryPanel.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import type { PersonalTradeHistoryPanelProps } from "./PersonalTradeHistoryPanel.tsx";
import type { PersonalTradeHistoryRequest, PersonalTradeHistoryPage } from "../host/engine-host.ts";

afterEach(cleanup);

test("日期复盘面板有明确日期/证券/方向filters及前后页，不伪造盈亏归因", { timeout: 10000 }, () => {
  const props: PersonalTradeHistoryPanelProps = { scopeKey: "1:0", initialDate: "2030-01-04", codes: ["600001"], query: async () => { throw new Error("SSR不能发查询"); } };
  const html = renderToStaticMarkup(createElement(Panel, props));
  assert.match(html, /type="date"/);
  assert.match(html, /起始自然日/);
  assert.match(html, /结束自然日/);
  assert.match(html, /全部证券/);
  assert.match(html, /全部方向/);
  assert.match(html, /上一页/);
  assert.match(html, /下一页/);
  assert.match(html, /不会.*行情读取经历/);
  assert.doesNotMatch(html, /预计收益|收益归因|已实现盈亏/);
});

function mounted() {
  const queries: { request: PersonalTradeHistoryRequest; resolve: (page: PersonalTradeHistoryPage) => void; reject: (failure: Error) => void }[] = [];
  const query = (request: PersonalTradeHistoryRequest): Promise<PersonalTradeHistoryPage> => new Promise((resolve, reject) => { queries.push({ request, resolve, reject }); });
  const element = (scopeKey: string) => createElement(Panel, { query, scopeKey, initialDate: "2030-01-03", codes: ["600001"] });
  const view = render(element("1:0"));
  const click = (name: string) => {
    const button = view.getByRole("button", { name });
    assert.ok(!button.hasAttribute("disabled"));
    fireEvent.click(button);
  };
  return {
    queries, click, dispose: view.unmount, content: () => view.container.textContent,
    submit: () => click("查询／刷新范围"), retry: () => click("重试"),
    change(label: string, value: string) { fireEvent.change(view.getByLabelText(label), { target: { value } }); },
    rows: () => Array.from(view.container.querySelectorAll<HTMLTableRowElement>("tbody tr"), row => row.cells[4].textContent),
    replace(next: string) { view.rerender(element(next)); },
  };
}

function page(request: PersonalTradeHistoryRequest, first: boolean): PersonalTradeHistoryPage {
  const rows = (first ? Array.from({ length: 100 }, (_, index) => 100 - index) : [0]).map((receipt) => ({ receipt_id: String(receipt), civil_date: "2030-01-03", code: "600001", side: "Buy" as const, price: "1000", quantity_shares: first ? 100 : 200, gross: first ? "100000" : "200000", actual_fees: { commission: "500", stamp_tax: "0", transfer_fee: "1" } }));
  return { request, confirmations: rows, next_cursor: first ? "1" : null, as_of_receipt: "101", start_date: "2030-01-02", current_date: "2030-01-05", settled_through: "2030-01-04" };
}

test("本人日期面板真实前后页保持receipt ceiling与查询filters，不重新读市场", { timeout: 10000 }, async () => {
  const ui = mounted();
  try {
    ui.submit();
    assert.equal(ui.queries.length, 1);
    await act(async () => { ui.queries[0].resolve(page(ui.queries[0].request, true)); });
    assert.equal(ui.rows().length, 100);
    ui.click("下一页");
    assert.equal(ui.queries[1].request.before_receipt, "1");
    assert.equal(ui.queries[1].request.as_of_receipt, "101");
    await act(async () => { ui.queries[1].resolve(page(ui.queries[1].request, false)); });
    assert.deepEqual(ui.rows(), ["200股"]);
    ui.click("上一页");
    assert.equal(ui.rows().length, 100);
    assert.equal(ui.queries.length, 2);
    ui.click("下一页");
    assert.equal(ui.queries.length, 2);
    assert.equal(ui.rows()[0], "200股");
  } finally { ui.dispose(); }
});

test("日期filter与generation/account变化拒绝迟到成功和错误，不把其他页安装当前复盘", { timeout: 10000 }, async () => {
  const ui = mounted();
  try {
    ui.submit();
    ui.change("交割方向筛选", "Sell");
    await act(async () => { ui.queries[0].resolve(page(ui.queries[0].request, true)); });
    assert.equal(ui.rows().length, 0);
    ui.submit();
    assert.equal(ui.queries[1].request.side, "Sell");
    ui.replace("2:7");
    await act(async () => { ui.queries[1].reject(new Error("旧本人错误")); });
    assert.equal(ui.rows().length, 0);
    assert.doesNotMatch(ui.content(), /旧本人错误/);
    ui.submit();
    const empty = { ...page(ui.queries[2].request, false), confirmations: [] };
    await act(async () => { ui.queries[2].resolve(empty); });
    assert.match(ui.content(), /不能据此推断市场休市/);
  } finally { ui.dispose(); }
});

test("本人日期查询失败明确展示详情并允许重新请求，不安装假空页", { timeout: 10000 }, async () => {
  const ui = mounted();
  try {
    ui.submit();
    await act(async () => { ui.queries[0].reject(new Error("交割历史服务失败：receipt窗口不合法")); });
    assert.match(ui.content(), /交割历史服务失败：receipt窗口不合法/);
    assert.doesNotMatch(ui.content(), /不能据此推断市场休市/);
    ui.submit();
    assert.equal(ui.queries.length, 2);
    await act(async () => { ui.queries[1].resolve(page(ui.queries[1].request, true)); });
    assert.equal(ui.rows().length, 100);
    assert.doesNotMatch(ui.content(), /交割历史服务失败/);
  } finally { ui.dispose(); }
});

test("下一页失败时重试原游标与上界；成功后上一页仍使用原缓存", { timeout: 10000 }, async () => {
  const ui = mounted();
  try {
    ui.change("交割证券筛选", "600001");
    ui.change("交割方向筛选", "Buy");
    ui.submit();
    await act(async () => { ui.queries[0].resolve(page(ui.queries[0].request, true)); });
    ui.click("下一页");
    const expected = {
      date_from: "2030-01-03", date_to: "2030-01-03", code: "600001", side: "Buy",
      before_receipt: "1", as_of_receipt: "101", page_size: 100,
    };
    assert.deepEqual(ui.queries[1].request, expected);
    await act(async () => { ui.queries[1].reject(new Error("读取下一页中断")); });
    assert.match(ui.content(), /读取下一页中断/);
    ui.retry();
    assert.equal(ui.queries.length, 3);
    assert.deepEqual(ui.queries[2].request, expected);
    await act(async () => { ui.queries[2].reject(new Error("网络尚未恢复")); });
    ui.retry();
    assert.equal(ui.queries.length, 4);
    assert.deepEqual(ui.queries[3].request, expected);
    await act(async () => { ui.queries[3].resolve(page(ui.queries[3].request, false)); });
    assert.deepEqual(ui.rows(), ["200股"]);
    assert.match(ui.content(), /第2页/);
    ui.click("上一页");
    assert.equal(ui.rows().length, 100);
    assert.equal(ui.queries.length, 4);
  } finally { ui.dispose(); }
});

test("翻页失败后显式刷新开启新查询，切换会话使迟到的重试失效", { timeout: 10000 }, async () => {
  const ui = mounted();
  try {
    ui.submit();
    await act(async () => { ui.queries[0].resolve(page(ui.queries[0].request, true)); });
    ui.click("下一页");
    await act(async () => { ui.queries[1].reject(new Error("读取下一页中断")); });
    ui.submit();
    assert.deepEqual(ui.queries[2].request, ui.queries[0].request);
    await act(async () => { ui.queries[2].resolve(page(ui.queries[2].request, true)); });
    ui.click("下一页");
    await act(async () => { ui.queries[3].reject(new Error("再次中断")); });
    ui.retry();
    ui.replace("2:7");
    await act(async () => { ui.queries[4].resolve(page(ui.queries[4].request, false)); });
    assert.deepEqual(ui.rows(), []);
    assert.match(ui.content(), /查询本人交割单/);
    assert.doesNotMatch(ui.content(), /再次中断|第2页/);
  } finally { ui.dispose(); }
});
