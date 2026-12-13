import assert from "node:assert/strict";
import { test } from "vitest";
import { InitializationDeadline } from "./initialization-deadline.ts";

test("初始化进度允许重复和跳过阶段，只保留统一期限且关闭后不可重启", { timeout: 10000 }, () => {
  const tasks = new Map<number, { callback: () => void; ms: number }>(); let next = 0; const failures: string[] = []; const progress: string[] = [];
  let now = 0;
  const deadline = new InitializationDeadline((phase) => failures.push(phase), (phase) => progress.push(phase), {
    now: () => now, schedule: (ms, callback) => { const id = ++next; tasks.set(id, { callback, ms }); return () => tasks.delete(id); },
  });
  assert.equal(tasks.get(1)?.ms, 120_000);
  deadline.advance("loading"); now = 45_000;
  deadline.advance("engine"); assert.equal(tasks.get(1)?.ms, 120_000); assert.equal(tasks.size, 1);
  deadline.advance("engine");
  assert.deepEqual(progress, ["正在加载行情引擎", "正在初始化行情引擎", "正在初始化行情引擎"]);
  tasks.get(1)!.callback(); assert.deepEqual(failures, ["正在初始化行情引擎"]);
  deadline.dispose(); assert.equal(tasks.size, 0);
  deadline.advance("restore");
  assert.equal(progress.length, 3, "关闭后忽略迟来的进度");
});

test("进度迟于总期限时不能因 timer 尚未调度而续期", { timeout: 10000 }, () => {
  let now = 0; const tasks = new Map<number, () => void>(); let id = 0; const failures: string[] = [];
  const d = new InitializationDeadline((phase) => failures.push(phase), () => {}, { now: () => now, schedule: (_ms, fn) => { const key = ++id; tasks.set(key, fn); return () => tasks.delete(key); } });
  d.advance("loading"); now = 120_001;
  assert.throws(() => d.advance("engine"), /超时/);
  assert.deepEqual(failures, ["正在加载行情引擎"]); d.dispose();
});

test("完成迟于总期限时不能清除尚未调度的超时", { timeout: 10000 }, () => {
  let now = 0; const failures: string[] = [];
  const d = new InitializationDeadline((phase) => failures.push(phase), () => {}, { now: () => now, schedule: () => () => {} });
  d.advance("restore"); now = 120_001;
  assert.equal(d.complete(), false);
  assert.deepEqual(failures, ["正在建立市场会话"]); d.dispose();
});
