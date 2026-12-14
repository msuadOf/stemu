// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, beforeEach, test, vi } from "vitest";
import { Component, createElement, type ReactNode } from "react";
import { act, cleanup, render } from "@testing-library/react";
import { CanvasLayer, type CanvasPaint } from "./CanvasLayer.tsx";
import { RenderFrameMeter } from "./render-frame-meter.ts";

let frames: FrameRequestCallback[] = [];
let frameClock = 0;
const context = {};
beforeEach(() => {
  frames = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.push(callback); return frames.length; });
  vi.stubGlobal("cancelAnimationFrame", () => {});
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => context as unknown as RenderingContext);
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 300, height: 120, left: 0, top: 0, right: 300, bottom: 120, x: 0, y: 0, toJSON: () => ({}) });
  document.documentElement.style.setProperty("--chart-line", "#111");
  document.documentElement.style.setProperty("--chart-average", "#ad7900");
  document.documentElement.style.setProperty("--up", "#e00");
  document.documentElement.style.setProperty("--down", "#0a0");
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
function flush() { frameClock += 16; const pending = frames; frames = []; act(() => { pending.forEach(callback => callback(frameClock)); }); }

test("同一动画帧内多次更新只绘制最后一次，并记录真实绘制帧", { timeout: 10000 }, () => {
  const meter = new RenderFrameMeter();
  const calls: string[] = [];
  const paint = (label: string): CanvasPaint => (_ctx, size, palette) => { calls.push(`${label}:${size.width}x${size.height}:${palette.line}`); };
  const view = render(createElement(CanvasLayer, { className: "layer", paint: paint("a"), meter }));
  view.rerender(createElement(CanvasLayer, { className: "layer", paint: paint("b"), meter }));
  view.rerender(createElement(CanvasLayer, { className: "layer", paint: paint("c"), meter }));
  assert.equal(frames.length, 1);
  flush();
  assert.deepEqual(calls, ["c:300x120:#111"]);
  assert.equal(meter.frames(), 1);
  const canvas = view.container.querySelector("canvas")!;
  assert.equal(canvas.dataset.renderFrames, "1");
  assert.equal(canvas.getAttribute("aria-hidden"), "true");
  assert.equal(canvas.width, Math.round(300 * (window.devicePixelRatio || 1)));
});

class Boundary extends Component<{ children: ReactNode }, { message: string | null }> {
  state = { message: null as string | null };
  static getDerivedStateFromError(error: Error) { return { message: error.message }; }
  render() { return this.state.message === null ? this.props.children : createElement("p", { role: "alert" }, this.state.message); }
}

test("绘制异常交给错误边界显式展示，不静默吞掉", { timeout: 10000 }, () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const view = render(createElement(Boundary, null, createElement(CanvasLayer, { className: "layer", paint: () => { throw new Error("坐标越界"); }, meter: new RenderFrameMeter() })));
  flush();
  assert.equal(view.getByRole("alert").textContent, "坐标越界");
});

test("无法获得 2D 上下文时显式报错", { timeout: 10000 }, () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => null);
  const view = render(createElement(Boundary, null, createElement(CanvasLayer, { className: "layer", paint: () => {}, meter: new RenderFrameMeter() })));
  flush();
  assert.match(view.getByRole("alert").textContent ?? "", /Canvas 2D/);
});
