// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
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
    expect(reopened.previous).toContain("tick 30601");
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
  expect(output.mock.calls.flat().join(" ")).toMatch(/tick 3.*tick 4/);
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

test("Worker 的文件行列出现在反馈里，链接参数不进入反馈", () => {
  const report = buildErrorFeedback({code:"WASM_WORKER_EVENT", where:"engine", message:"异常",
    cause: { filename:"https://example.org/assets/engine.js?token=private", lineno:22, colno:7 }});
  expect(report).toContain("engine.js:22:7");
  expect(report).not.toContain("private");
});

test("持续运行不会用行情挤掉最近一次异常，错误显示最新 tick 而非上次采样值", () => {
  const log = createRuntimeLog(window);
  log.market({ day: 0, tick: 1, seq: 1 }, "tick-batch");
  log.market({ day: 0, tick: 7, seq: 7 }, "tick-batch");
  log.failure("模拟图表错误");
  for (let index = 0; index < 90; index++) log.record("后续事件 " + index);
  const saved = createRuntimeLog(window).previous;
  expect(saved).toContain("模拟图表错误");
  expect(saved).toContain("tick 7");
  expect(saved).toContain("后续事件 89");
  expect(saved).not.toContain("后续事件 0\n");
});

test("调用位置保留 JavaScript 行列和 WASM 指令偏移", () => {
  const error = new Error("模拟异常");
  error.stack = "Error: 模拟异常\n    at update (https://example.org/assets/game.js:52:17)\n    at wasm://wasm/abc:wasm-function[71]:0x33ff";
  const report = buildErrorFeedback({ code: "UI_RENDER_FAILED", where: "render-app.React", message: error.message, cause: error });
  expect(report).toContain("game.js:52:17");
  expect(report).toContain("wasm-function[71]:0x33ff");
  expect(report).not.toContain("example.org");
});
