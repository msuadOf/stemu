// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, test } from "vitest";
import { createElement } from "react";
import { cleanup, fireEvent, render, within } from "@testing-library/react";
import { QuickTrading } from "./quick-trading.ts";
import { SplitOrderPanel } from "./SplitOrderPanel.tsx";
import { pricingText } from "./split-order.ts";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import type { Snapshot } from "../types/engine.ts";

afterEach(cleanup);
const snapshot: Snapshot = { tick: 0, seq: 0, day: 0, phase: "Continuous", mirror_origin: { authority_epoch: 1, install_sequence: 2, source_tick: 0, source_generation: 0, day_end_stage: "tick", non_tick_revision: 0, mirror_phase: "Continuous" }, markets: {
  "600101": { last_price: "1000", last_close: "1000", best_bid: "999", best_ask: "1000", bids: [], asks: [] },
}, accounts: { 0: { cash: "20000000", reserved_cash: "0", positions: {}, reserved_sell_qty: {} } }, daily_candles: {}, active_daily_candles: {} };
function setup() {
  const notices: string[] = [];
  const trading = new QuickTrading({ setup: () => DEFAULT_SETUP, snapshot: () => snapshot, autoAllowed: () => true, submit: async () => {} });
  const view = render(createElement(SplitOrderPanel, { trading, code: "600101", notice: (message: string) => { notices.push(message); } }));
  return { trading, view, notices };
}

test("创建拆单任务后列表显示已提交进度与冻结的价格方式", { timeout: 10000 }, () => {
  const { trading, view, notices } = setup();
  fireEvent.change(view.getByLabelText("总量（手）"), { target: { value: "6" } });
  fireEvent.change(view.getByLabelText("每笔（手）"), { target: { value: "4" } });
  assert.match(view.getByText(/预计 2 笔/).textContent ?? "", /价格方式：限价 10\.00 元/);
  fireEvent.click(view.getByRole("button", { name: "开始拆单买入" }));
  assert.equal(trading.splitJobs().length, 1);
  assert.match(notices[0]!, /进度为已提交数量/);
  const list = view.getByRole("list", { name: "拆单任务列表" });
  const progress = within(list).getByRole("progressbar");
  assert.equal(progress.getAttribute("aria-valuetext"), "已提交 0 / 6 手");
  assert.ok(within(list).getByText(/每笔 4 手 · 间隔 5 游戏秒 · 限价 10\.00 元 · 等待挂单完结/));
  fireEvent.click(within(list).getByRole("button", { name: "暂停" }));
  assert.equal(trading.splitJobs()[0]!.status, "paused");
  fireEvent.click(within(list).getByRole("button", { name: /停止/ }));
  fireEvent.click(within(list).getByRole("button", { name: "移除记录" }));
  assert.equal(trading.splitJobs().length, 0);
});

test("非法数量显示字段错误且不创建任务；方向按钮有独立可访问名", { timeout: 10000 }, () => {
  const { trading, view } = setup();
  fireEvent.click(view.getByRole("button", { name: "拆单方向卖出" }));
  fireEvent.change(view.getByLabelText("每笔（手）"), { target: { value: "20" } });
  fireEvent.click(view.getByRole("button", { name: "开始拆单卖出" }));
  assert.equal(view.getByRole("alert").textContent, "每笔数量不能大于总量");
  assert.equal(view.getByLabelText("每笔（手）").getAttribute("aria-invalid"), "true");
  assert.equal(trading.splitJobs().length, 0);
  assert.equal(view.queryByRole("button", { name: "买入" }), null);
});

test("价格方式文案区分市价、指定价与盘口跟随", { timeout: 10000 }, () => {
  assert.equal(pricingText({ orderKind: "market", priceMode: "fixed", priceText: "1" }), "市价委托");
  assert.equal(pricingText({ orderKind: "limit", priceMode: "bid", priceText: "1" }), "限价 · 买一价（每笔提交时取当前）");
});
