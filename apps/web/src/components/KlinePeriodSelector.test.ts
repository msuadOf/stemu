// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import { parseKlinePeriod } from "./kline-periods.ts";
import assert from "node:assert/strict";
import { KlinePeriodSelector as Selector } from "./KlinePeriodSelector.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

afterEach(cleanup);

test("Desktop和Mobile同一个折叠周期表单包含所有已定周期，没有5/20交易日口径", { timeout: 10000 }, () => {
  const html = renderToStaticMarkup(createElement(Selector, { value: "季K", onChange() {} }));
  assert.match(html, /<details[^>]*><summary>更多周期/);
  for (const label of ["日K", "周K", "月K", "季K", "年K", "120分钟K", "60分钟K", "30分钟K", "15分钟K", "5分钟K", "1分钟K"]) assert.ok(html.includes(`>${label}</option>`), label);
  assert.doesNotMatch(html, /trading-days|交易日聚合|即将开放|disabled/);
  assert.match(html, /value="季K" selected/);
});

test("周期选择真实回调，拒绝未知输入而不回退日K", { timeout: 10000 }, () => {
  const selected: string[] = [];
  const view = render(createElement(Selector, { value: "日K", onChange: period => selected.push(period) }));
  fireEvent.click(view.getByText(/更多周期/));
  fireEvent.change(view.getByLabelText("K线周期"), { target: { value: "120分钟K" } });
  assert.deepEqual(selected, ["120分钟K"]);
  assert.throws(() => parseKlinePeriod("5交易日K"), /未知/);
});
