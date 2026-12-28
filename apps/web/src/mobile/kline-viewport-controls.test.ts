// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import assert from "node:assert/strict";
import { KlineViewportControls } from "./KlineViewportControls.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MOBILE_KLINE_DEFAULT_CAPACITY, reduceKlineViewport, type KlineViewportAction } from "../market/market-model.ts";

afterEach(cleanup);

test("K 线默认最新窗口不可复位，放大、缩小或左移后可复位", () => {
  const total = 180;
  const initial = { capacity: MOBILE_KLINE_DEFAULT_CAPACITY, offsetFromEnd: 0 };
  const props = { total, viewport: initial, onAction() {} };
  const initialHtml = renderToStaticMarkup(createElement(KlineViewportControls, props));
  assert.match(initialHtml, /aria-label="复位K线窗口"[^>]*disabled=""/);
  for (const action of ["zoom-in", "zoom-out", "pan-left"] as const) {
    const viewport = reduceKlineViewport(initial, total, action);
    const html = renderToStaticMarkup(createElement(KlineViewportControls, { ...props, viewport }));
    assert.match(html, /aria-label="复位K线窗口"/);
    assert.doesNotMatch(html, /aria-label="复位K线窗口"[^>]*disabled/);
    assert.deepEqual(reduceKlineViewport(viewport, total, "reset"), initial);
  }
});

test("K 线控件交付真实 reset 操作，并在最大缩小时仍可复位", () => {
  const actions: KlineViewportAction[] = [];
  const view = render(createElement(KlineViewportControls, {
    total: 180, viewport: { capacity: 120, offsetFromEnd: 0 },
    onAction: action => { actions.push(action); },
  }));
  const reset = view.getByRole("button", { name: "复位K线窗口" });
  const zoomOut = view.getByRole("button", { name: "缩小K线" });
  assert.ok(zoomOut.hasAttribute("disabled"));
  assert.ok(!reset.hasAttribute("disabled"));
  fireEvent.click(zoomOut);
  fireEvent.click(reset);
  assert.deepEqual(actions, ["reset"]);
});
