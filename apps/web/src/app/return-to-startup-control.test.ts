// @vitest-environment jsdom
import { cleanup, fireEvent, render } from "@testing-library/react";
import assert from "node:assert/strict";
import { createElement } from "react";
import { ReturnToStartupControl } from "./ReturnToStartupControl.tsx";
import { afterEach, test } from "vitest";

afterEach(cleanup);

test("ready 游戏与存档区域的返回控件传递本局停止回调，清楚显示提示和失败", { timeout: 10000 }, () => {
  const stopSession = async () => {};
  const error = "返回启动选择失败：原宿主停止失败；尚未开始下一局，请反馈此错误或重新打开应用。";
  const selected: Array<typeof stopSession> = [];
  const view = render(createElement(ReturnToStartupControl, {
    onSelectHost: async stop => { selected.push(stop); }, stopSession, error,
  }));
  const region = view.getByRole("region", { name: "返回启动选择" });
  assert.match(region.textContent, /未保存的日内进度会丢失/);
  assert.equal(view.getByRole("alert").textContent, error);
  assert.equal(selected.length, 0);
  fireEvent.click(view.getByRole("button", { name: "返回启动选择" }));
  assert.deepEqual(selected, [stopSession]);
});
