// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import assert from "node:assert/strict";
import * as views from "./HostStatusViews.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

afterEach(cleanup);

test("致命错误显示完整上下文并提供可调用的恢复操作", () => {
  let retries = 0;
  const props = {
    error: "协议错误 SequenceGap @ remote.ws: 缺少事件 12",
    onRetry: () => { retries += 1; },
  };
  const html = renderToStaticMarkup(createElement(views.FatalHostError, props));
  assert.match(html, /role="alert" aria-live="assertive"/);
  assert.match(html, /行情引擎或协议无法继续/);
  assert.match(html, /<pre>协议错误 SequenceGap @ remote\.ws: 缺少事件 12<\/pre>/);
  assert.match(html, /刷新页面重试/);
  const view = render(createElement(views.FatalHostError, props));
  fireEvent.click(view.getByRole("button", { name: "刷新页面重试" }));
  assert.equal(retries, 1);
});

test("倍速采样失败明确显示原始原因，正常状态不渲染错误", () => {
  assert.equal(renderToStaticMarkup(createElement(views.SpeedMetricsAlert, { error: null })), "");
  const html = renderToStaticMarkup(createElement(views.SpeedMetricsAlert, {
    error: "实际倍速读取失败：worker 请求 17 超时",
  }));
  assert.match(html, /class="speed-metrics-error" role="alert"/);
  assert.match(html, /实际倍速读取失败：worker 请求 17 超时/);
});

test("Publisher 控件只展示宿主提供的模式并将操作交付上层回调", () => {
  const changes: string[] = [];
  const props = {
    mode: "push" as const,
    modes: ["push", "pull"] as const,
    labels: { push: "推送", pull: "拉取" },
    onChange: (mode: string) => { changes.push(mode); },
  };
  assert.equal(renderToStaticMarkup(createElement(views.DeliveryModeControl, { ...props, mode: null })), "");
  assert.equal(renderToStaticMarkup(createElement(views.DeliveryModeControl, { ...props, modes: [] })), "");
  const html = renderToStaticMarkup(createElement(views.DeliveryModeControl, props));
  assert.match(html, /aria-label="客户端 Publisher 刷新模式"/);
  assert.match(html, /<option label="推送" value="push" selected="">推送<\/option>/);
  assert.match(html, /<option label="拉取" value="pull">拉取<\/option>/);
  const singleMode = renderToStaticMarkup(createElement(views.DeliveryModeControl, { ...props, modes: ["push"] }));
  assert.doesNotMatch(singleMode, /value="pull"/);
  const view = render(createElement(views.DeliveryModeControl, props));
  fireEvent.change(view.getByRole("combobox", { name: "客户端 Publisher 刷新模式" }), { target: { value: "pull" } });
  assert.deepEqual(changes, ["pull"]);
});

test("spawn failure 报告逐条显示结构化详情，与 fatal 同时可见，关闭动作交给用户", { timeout: 10000 }, () => {
  const failures = [1, 2].map((requestId) => ({ code: "WORKER_SPAWN_FAILED", where: "wasm.spawn", message: `spawn错误${requestId}`,
    cause: { name: "Error", message: `原因${requestId}` }, context: { requestId, token: "private-value" }, recoverable: true }));
  let dismissed = 0;
  const props = { failures, onDismiss: () => { dismissed++; }, children: createElement(views.FatalHostError, { error: "fatal错误", onRetry() {} }) };
  const html = renderToStaticMarkup(createElement(views.HostSpawnFailureReport, props));
  assert.match(html, /role="alert"/);
  assert.match(html, /2 条/);
  for (const index of [1, 2]) {
    assert.match(html, new RegExp(`spawn错误${index}`));
    assert.match(html, new RegExp(`原因${index}`));
  }
  assert.match(html, /requestId/);
  assert.match(html, /复制错误反馈/);
  assert.doesNotMatch(html, /private-value/);
  assert.match(html, /fatal错误/);
  const view = render(createElement(views.HostSpawnFailureReport, props));
  fireEvent.click(view.getByRole("button", { name: "关闭报告" }));
  assert.equal(dismissed, 1);
  const empty = renderToStaticMarkup(createElement(views.HostSpawnFailureReport, { ...props, failures: [] }));
  assert.doesNotMatch(empty, /spawn错误|关闭报告/);
  assert.match(empty, /fatal错误/);
});
