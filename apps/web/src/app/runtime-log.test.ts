// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
import { DEFAULT_SETUP } from "../config/defaults.ts";
import { createRuntimeLog } from "./runtime-log.ts";
import { buildErrorFeedback } from "./error-details.ts";

afterEach(() => { localStorage.clear(); vi.restoreAllMocks(); });

test("日志在页面突然终止前就已保存，重新打开能看见最后一个交易日和异常位置", () => {
  const log = createRuntimeLog(window);
  const stop = log.listen();
  try {
    log.market({ day: 2, tick: 30601, seq: 32100 }, "tick-batch");
    window.dispatchEvent(new ErrorEvent("error", { message: "图表更新失败", filename: "https://example.org/assets/chart.js", lineno: 15, colno: 9 }));
    const reopened = createRuntimeLog(window);
    expect(reopened.previous).toContain("第 3 个交易日");
    expect(reopened.previous).toContain("日内 1 秒");
    expect(reopened.previous).toContain("chart.js:15:9");
    expect(reopened.previous).toContain("图表更新失败");
  } finally { stop(); }
});

test("详细模式逐批输出，可关闭，普通模式不按每批写入存储", () => {
  const log = createRuntimeLog(window);
  const output = vi.spyOn(console, "info").mockImplementation(() => {});
  const write = vi.spyOn(Storage.prototype, "setItem");
  const apply = (tick: number) => log.market({ day: 0, tick, seq: tick }, "tick-batch");
  apply(1);
  write.mockClear();
  apply(2);
  expect(write).not.toHaveBeenCalled();
  expect(output).not.toHaveBeenCalled();
  log.setVerbose(true);
  apply(3); apply(4);
  expect(output.mock.calls.flat().join(" ")).toMatch(/日内 3 秒.*日内 4 秒/);
  expect(createRuntimeLog(window).verbose).toBe(true);
  log.setVerbose(false);
  output.mockClear();
  apply(5);
  expect(output).not.toHaveBeenCalled();
});

test("存储不可用时仍能记录未处理的 Promise 错误，卸载后停止监听", () => {
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("存储已满"); });
  const log = createRuntimeLog(window);
  const stop = log.listen();
  const event = Object.assign(new Event("unhandledrejection"), { reason: new Error("读档任务失败") });
  window.dispatchEvent(event);
  expect(log.text()).toContain("读档任务失败");
  expect(log.storageError).toContain("存储已满");
  stop();
  const previous = log.text();
  window.dispatchEvent(event);
  expect(log.text()).toEqual(previous);
});

test("Worker 的文件行列出现在反馈里，保留原始链接参数", () => {
  const report = buildErrorFeedback({code:"WASM_WORKER_EVENT", where:"engine", message:"异常",
    cause: { filename:"https://example.org/assets/engine.js?token=private", lineno:22, colno:7 }});
  expect(report).toContain('"lineno": 22');
  expect(report).toContain('"colno": 7');
  expect(report).toContain("private");
});

test("持续运行不会用行情挤掉最近一次异常，错误显示最新 tick 而非上次采样值", () => {
  const log = createRuntimeLog(window);
  log.market({ day: 0, tick: 1, seq: 1 }, "tick-batch");
  log.market({ day: 0, tick: 7, seq: 7 }, "tick-batch");
  log.failure("模拟图表错误");
  for (let index = 0; index < 90; index++) log.record("后续事件 " + index);
  const saved = createRuntimeLog(window).previous;
  expect(saved).toContain("模拟图表错误");
  expect(saved).toContain("日内 7 秒");
  expect(saved).toContain("后续事件 89");
  expect(saved).not.toContain("后续事件 0\n");
});

test("调用位置保留 JavaScript 行列和 WASM 指令偏移", () => {
  const error = new Error("模拟异常");
  error.stack = "Error: 模拟异常\n    at update (https://example.org/assets/game.js:52:17)\n    at wasm://wasm/abc:wasm-function[71]:0x33ff";
  const report = buildErrorFeedback({ code: "UI_RENDER_FAILED", where: "render-app.React", message: error.message, cause: error });
  expect(report).toContain("game.js:52:17");
  expect(report).toContain("wasm-function[71]:0x33ff");
  expect(report).toContain("example.org");
});

test("第九天异常按日内秒数显示，跨日从零开始", () => {
  const log = createRuntimeLog(window);
  log.market({ day: 8, tick: 122400, seq: 1 }, "baseline");
  log.market({ day: 8, tick: 123546, seq: 949357 }, "tick-batch");
  log.failure("unreachable");
  expect(log.text()).toContain("第 9 个交易日 · 日内 0 秒");
  expect(log.text()).toContain("第 9 个交易日 · 日内 1146 秒 · seq 949357");
});

test("短交易日沿用游戏时钟的阶段比例，收盘后下一天从零秒开始", () => {
  const log = createRuntimeLog(window);
  const setup = { ...DEFAULT_SETUP, ticks_per_day: 30, auction_ticks: 9, closing_auction_ticks: 3 };
  log.market({ day: 1, tick: 39, seq: 51 }, "baseline", setup);
  expect(log.progress).toBe("第 2 个交易日 · 日内 900 秒 · seq 51");
  log.market({ day: 2, tick: 60, seq: 63 }, "civil-update", setup);
  expect(log.progress).toBe("第 3 个交易日 · 日内 0 秒 · seq 63");
});

test("开盘复盘保留有效申报和实际成交，跳过收盘竞价及无成交的虚拟价格", () => {
  const log = createRuntimeLog(window);
  const auction = {
    code: "300260", phase: "CallAuction" as const, seq: 10, tick: 600,
    clearing_price: "900", matched_volume: 200,
    opening_book: { reference: "1000", buy_at_reference: 100, sell_at_reference: 900,
      buy_at_open: 300, sell_at_open: 250, largest_buy_at_open: 200, largest_sell_at_open: 150 },
  };
  log.opening(0, [{ AuctionCompleted: auction }, { AuctionCompleted: { ...auction, phase: "ClosingAuction" } }]);
  for (let i = 0; i < 70; i++) log.record("行情推进");
  const text = createRuntimeLog(window).previous;
  expect(text.match(/300260/g)).toHaveLength(1);
  expect(text).toContain("低开 10.00%");
  expect(text).toContain("参考价 10.00 元：买 100 股，卖 900 股");
  expect(text).toContain("开盘价 9.00 元：买 300 股，卖 250 股");
  expect(text).toContain("实际成交 200 股");
  log.opening(1, [{ AuctionCompleted: { ...auction, matched_volume: 0 } }]);
  expect(log.text()).toContain("未成交");
  expect(log.text()).not.toContain("低开");
});

test("高开由参考价和实际开盘价比较得出，不把限价申报量写成成交量", () => {
  const log = createRuntimeLog(window);
  log.opening(2, [{ AuctionCompleted: {
    code: "600101", phase: "CallAuction", seq: 11, tick: 600,
    clearing_price: "1080", matched_volume: 400,
    opening_book: { reference: "1000", buy_at_reference: 3000, sell_at_reference: 100,
      buy_at_open: 500, sell_at_open: 400, largest_buy_at_open: 300, largest_sell_at_open: 200 },
  } }]);
  expect(log.text()).toContain("高开 8.00%");
  expect(log.text()).toContain("最大单笔买 300 股，卖 200 股");
  expect(log.text()).toContain("实际成交 400 股");
});

test("按委托记录真实动机，同户两次决策和未成交单分别显示", () => {
  const log = createRuntimeLog(window);
  const orders = [
    { account: "18", side: "Sell" as const, limit: "900", qty: 200, filled: 100, category: "止损", motive: "触发止损线，减仓" },
    { account: "18", side: "Sell" as const, limit: "990", qty: 100, filled: 0, category: "看空", motive: "个人分析看空" },
  ];
  log.opening(0, [{ AuctionCompleted: {
    code: "300260", phase: "CallAuction", seq: 10, tick: 600, clearing_price: "900", matched_volume: 100,
    opening_book: { reference: "1000", buy_at_reference: 0, sell_at_reference: 300,
      buy_at_open: 100, sell_at_open: 200, largest_buy_at_open: 100, largest_sell_at_open: 200, orders },
  } }]);
  expect(log.text()).toContain("卖出 · 止损，申报 1 户 200 股，成交 1 户 100 股");
  expect(log.text()).toContain("卖出 · 看空，申报 1 户 100 股，成交 0 户 0 股");
  expect(createRuntimeLog(window).previous).not.toContain("账户 18");
  expect(log.text()).toContain("账户 18 卖出 200 股，限价 9.00 元，成交 100 股，触发止损线，减仓");
  expect(log.text()).toContain("账户 18 卖出 100 股，限价 9.90 元，成交 0 股，个人分析看空");
});
