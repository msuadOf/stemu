import assert from "node:assert/strict";
import { test } from "vitest";
import { RenderFrameMeter } from "./render-frame-meter.ts";

test("按 1 秒窗口统计真实绘制帧率", { timeout: 10000 }, () => {
  const meter = new RenderFrameMeter();
  for (let index = 0; index <= 60; index++) meter.record(index * 1000 / 60);
  assert.equal(Math.round(meter.fps(1000)), 60);
  assert.equal(meter.frames(), 61);
});

test("窗口外的旧帧被剔除，停止绘制后帧率归零", { timeout: 10000 }, () => {
  const meter = new RenderFrameMeter();
  meter.record(0); meter.record(16);
  assert.equal(meter.fps(3000), 0);
  assert.equal(meter.frames(), 2);
});

test("时间戳倒退或非法窗口显式失败", { timeout: 10000 }, () => {
  const meter = new RenderFrameMeter();
  meter.record(10);
  assert.throws(() => meter.record(5), /倒退/);
  assert.throws(() => meter.record(Number.NaN), /有限数/);
  assert.throws(() => new RenderFrameMeter(0), /正的有限毫秒数/);
});

test("同一动画帧内多个图层的绘制只计一帧", { timeout: 10000 }, () => {
  const meter = new RenderFrameMeter();
  for (let index = 0; index <= 30; index++) { meter.record(index * 1000 / 30); meter.record(index * 1000 / 30); }
  assert.equal(meter.frames(), 31);
  assert.equal(Math.round(meter.fps(1000)), 30);
});
