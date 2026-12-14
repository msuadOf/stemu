import assert from "node:assert/strict";
import { test } from "vitest";

test("构建反馈是纯函数，不捏造未知字段，展示原始 code/where/message", async () => {
  const { buildErrorFeedback } = await import("./error-details.ts");
  const failure = { code: "STEP_FATAL", where: "engine.commit_tick", message: "校验失败" };
  const text = buildErrorFeedback(failure);
  assert.equal(text, buildErrorFeedback(failure));
  assert.match(text, /错误码：STEP_FATAL/);
  assert.match(text, /位置：engine\.commit_tick/);
  assert.match(text, /错误：校验失败/);
  assert.match(text, /原因链：未提供/);
  assert.match(text, /上下文：未提供/);
  assert.match(text, /恢复能力：未知/);
  assert.match(buildErrorFeedback("原始可见错误"), /错误：原始可见错误/);
});

test("循环 context/cause、未知原因与无法访问的详情不会导致错误视图再次崩溃", async () => {
  const { buildErrorFeedback } = await import("./error-details.ts");
  const context: Record<string, unknown> = { tick: 12 };
  context.nested = context;
  const cause: Record<string, unknown> = { message: "真实原因", code: "INNER" };
  cause.cause = cause;
  const base = { code: "STEP_FATAL", where: "engine.step", message: "失败" };
  const text = buildErrorFeedback({ ...base, context, cause });
  assert.match(text, /循环引用/);
  assert.match(text, /真实原因/);
  const unreadable = new Proxy({}, { ownKeys: () => { throw new Error("details access denied"); } });
  assert.match(buildErrorFeedback({ ...base, context: unreadable }), /详情读取失败.*details access denied/);
  assert.match(buildErrorFeedback({ ...base, cause: null, context: null, recoverable: null }), /原因链：未提供/);
  assert.match(buildErrorFeedback({ ...base, cause: 17 }), /17/);
});

test("未注入 Clipboard 时使用浏览器接口，复制成功前不宣布成功", async () => {
  const { copyErrorFeedback } = await import("./error-details.ts");
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const copied: string[] = [];
  const statuses: string[] = [];
  let finishCopy: () => void = () => { throw new Error("Clipboard 尚未调用"); };
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: { clipboard: { writeText: (text: string) => {
      copied.push(text);
      return new Promise<void>((resolve) => { finishCopy = resolve; });
    } } },
  });
  try {
    const copying = copyErrorFeedback("浏览器错误", (status) => statuses.push(status.kind));
    assert.deepEqual(statuses, ["copying"]);
    assert.equal(copied.length, 1);
    assert.match(copied[0]!, /浏览器错误/);
    finishCopy();
    await copying;
    assert.deepEqual(statuses, ["copying", "copied"]);
  } finally {
    if (descriptor === undefined) Reflect.deleteProperty(globalThis, "navigator");
    else Object.defineProperty(globalThis, "navigator", descriptor);
  }
});

test("错误反馈保留原始诊断键、嵌套对象和 Worker panic 文本", async () => {
  const { buildErrorFeedback } = await import("./error-details.ts");
  const text = buildErrorFeedback({ code: "WASM_RUNTIME_TRAP", where: "worker", message: "unreachable",
    context: { memoryBytes: 2147483648, tombstone: { message: "engine.rs:123:45" }, raw: { id: 949357n } } });
  for (const value of ["2147483648", "engine.rs:123:45", "949357"]) assert.ok(text.includes(value));
  assert.doesNotMatch(text, /脱敏/);
});

test("复制的错误反馈与页面一致，保留原始字段及嵌套调用栈", async () => {
  const { buildErrorFeedback, copyErrorFeedback } = await import("./error-details.ts");
  const cause = new Error("外层", { cause: new Error("内层") });
  const context = { operation: "自定义操作", "动态键": { path: "/src/market.rs", tick: 123546 }, tombstoneReadError: "原始读取失败" };
  const failure = { code: "FATAL", where: "engine", message: "失败", cause, context };
  const text = buildErrorFeedback(failure);
  assert.deepEqual(JSON.parse(text.split("上下文：")[1]!.split("\n恢复能力")[0]!), context);
  assert.ok(text.includes("调用栈：\n" + cause.stack));
  assert.equal(text.split(cause.stack!).length, 2);
  assert.match(text, /内层/);
  let copied = "";
  await copyErrorFeedback(failure, () => {}, { async writeText(value) { copied = value; } });
  assert.equal(copied, text);
});

test("反馈区分实际报错层与运行模式，连接异常不归咎于 Server", async () => {
  const { buildErrorFeedback, copyErrorFeedback } = await import("./error-details.ts");
  for (const [mode, code, where, source] of [
    ["wasm", "WASM_RUNTIME_TRAP", "wasm-worker.market-runner", "浏览器本地 WASM 行情引擎"],
    ["remote", "UI_RENDER_FAILED", "render-app.React", "前端 React"],
    ["remote", "REMOTE_SOCKET", "remote-host.reconnect", "前端与 Server 的连接"],
    ["remote", "STEP_FATAL", "session.authority.civil_day", "远程 Server 后端"],
    ["tauri", "STEP_FATAL", "session.authority.civil_day", "桌面 Tauri 后端"],
    ["remote", "UNKNOWN", "unknown", "未确定"],
  ] as const) {
    const failure = { code, where, message: "失败", cause: new Error("底层异常") };
    const text = buildErrorFeedback(failure, [], undefined, mode);
    assert.ok(text.includes("错误来源：" + source), text);
    assert.ok(text.includes("调用栈：\n" + failure.cause.stack), text);
    let copied = "";
    await copyErrorFeedback(failure, () => {}, { async writeText(value) { copied = value; } }, [], undefined, mode);
    assert.equal(copied, text);
  }
});
