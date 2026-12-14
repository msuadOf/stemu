// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import assert from "node:assert/strict";
import * as views from "./HostStatusViews.tsx";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";

const failure = {
  code: "STEP_FATAL",
  where: "engine.commit_tick",
  message: "收据校验失败",
  context: {
    tick: 12,
    seq: 42,
    token: "private-token",
    nested: { requestId: 7, password: "private-password" },
    rawSnippet: "private-save-contents",
  },
  cause: new Error("外层校验失败", { cause: new Error("内部收据不一致") }),
  recoverable: false,
  recoveryActions: ["复制反馈后检查运行环境"],
};

afterEach(cleanup);

test("结构化错误显示真实详情、原因链与建议，context 完整且不改变原对象", () => {
  let html = "";
  assert.doesNotThrow(() => { html = renderToStaticMarkup(createElement(views.FatalHostError, { error: failure, onRetry: () => {} })); });
  assert.match(html, /STEP_FATAL/);
  assert.match(html, /engine\.commit_tick/);
  assert.match(html, /收据校验失败/);
  assert.match(html, /外层校验失败/);
  assert.match(html, /内部收据不一致/);
  assert.match(html, /tick/);
  assert.match(html, /42/);
  assert.match(html, /不可直接恢复/);
  assert.match(html, /复制反馈后检查运行环境/);
  assert.match(html, /复制错误反馈/);
  for (const value of ["private-token", "private-password", "private-save-contents"]) assert.ok(html.includes(value));
  assert.equal(failure.context.token, "private-token");
});

test("仅三字段或字符串的错误仍可见，未提供的原因和恢复能力明确未知", () => {
  let html = "";
  assert.doesNotThrow(() => { html = renderToStaticMarkup(createElement(views.FatalHostError, {
    error: { code: "PROTOCOL_CURSOR", where: "protocol.seq", message: "序号不连续" },
    onRetry: () => {},
  })); });
  assert.match(html, /PROTOCOL_CURSOR/);
  assert.match(html, /原因链：未提供/);
  assert.match(html, /上下文：未提供/);
  assert.match(html, /恢复能力：未知/);
  const legacy = renderToStaticMarkup(createElement(views.FatalHostError, { error: "worker 请求超时", onRetry: () => {} }));
  assert.match(legacy, /worker 请求超时/);
  assert.match(legacy, /错误码：未提供/);
  assert.match(legacy, /刷新页面重试/);
});

test("复制回调使用注入 Clipboard 并报告真实成功，剪贴板保留原始 context", async () => {
  const copied: string[] = [];
  let release!: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  const view = render(createElement(views.FatalHostError, {
    error: failure, onRetry: () => {},
    clipboard: { writeText: async value => { copied.push(value); await pending; } },
  }));
  const button = view.getByRole("button", { name: "复制错误反馈" });
  fireEvent.click(button);
  assert.ok(button.hasAttribute("disabled"));
  assert.match(view.getByRole("status").textContent, /正在复制/);
  fireEvent.click(button);
  release();
  await view.findByText(/错误反馈已复制/);
  assert.ok(!button.hasAttribute("disabled"));
  assert.equal(copied.length, 1);
  assert.match(copied[0]!, /STEP_FATAL/);
  assert.match(copied[0]!, /engine\.commit_tick/);
  assert.match(copied[0]!, /内部收据不一致/);
  for (const value of ["private-token", "private-password", "private-save-contents"]) assert.ok(copied[0]!.includes(value));
});

test("剪贴板拒绝或不可用显式提示失败、真实原因与手动反馈动作", async () => {
  for (const clipboard of [null, { writeText: async () => { throw new Error("Permission denied"); } }]) {
    const view = render(createElement(views.FatalHostError, { error: "可见错误", onRetry: () => {}, clipboard }));
    const button = view.getByRole("button", { name: "复制错误反馈" });
    fireEvent.click(button);
    const error = await view.findByText(/复制失败/);
    assert.equal(error.getAttribute("role"), "alert");
    assert.match(error.textContent, /手动复制/);
    assert.match(error.textContent, clipboard === null ? /Clipboard.*不可用/ : /Permission denied/);
    assert.ok(!button.hasAttribute("disabled"));
    view.unmount();
  }
});
