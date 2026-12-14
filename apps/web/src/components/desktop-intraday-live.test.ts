// @vitest-environment jsdom
import assert from "node:assert/strict";
import { afterEach, beforeEach, test, vi } from "vitest";
import { createElement, Profiler } from "react";
import { act, cleanup, render } from "@testing-library/react";
import { DesktopIntradayChart, type LiveIntradaySource } from "./DesktopIntradayChart.tsx";
import { MobileIntradayProjection } from "../mobile/market-model.ts";
import { IntradayFeed } from "../app/intraday-feed.ts";
import type { PricePoint } from "./PriceChart.tsx";

let frames: FrameRequestCallback[] = [];
let clock = 0;
const lines: number[][] = [];
const ctx = new Proxy({ lineWidth: 1, strokeStyle: "", fillStyle: "", lineJoin: "round", lineCap: "round" } as Record<string, unknown>, {
  get(target, key) {
    if (key in target) return target[key as string];
    if (key === "lineTo") return (x: number, y: number) => { lines.push([x, y]); };
    return () => {};
  },
  set(target, key, value) { target[key as string] = value; return true; },
});
beforeEach(() => {
  frames = []; lines.length = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.push(callback); return frames.length; });
  vi.stubGlobal("cancelAnimationFrame", () => {});
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => ctx as unknown as RenderingContext);
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 100, height: 100, left: 0, top: 0, right: 100, bottom: 100, x: 0, y: 0, toJSON: () => ({}) });
  for (const [name, value] of [["--chart-line", "#111"], ["--chart-average", "#a70"], ["--up", "#e00"], ["--down", "#0a0"]]) document.documentElement.style.setProperty(name!, value!);
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });
function flush() { clock += 16; const pending = frames; frames = []; act(() => { pending.forEach(callback => callback(clock)); }); }

function liveSource(feed: IntradayFeed): LiveIntradaySource {
  return {
    subscribe: feed.subscribe,
    read: () => {
      const frame = feed.current();
      const projection = MobileIntradayProjection.fromInputs({ market: { last_close: "1000" }, minutePoints: frame.minutePoints, auctionPoints: frame.auctionPoints, trades: [], elapsedMinutes: frame.minutePoints.length, totalMinutes: 240, gameDay: 0, gameTick: 0 });
      return { projection, lastClose: "1000", indicator: "none", result: { kind: "idle" } };
    },
  };
}

test("同一分钟内的价格变化只重绘 Canvas，不重新渲染图表组件；刻度变化时才更新文字", { timeout: 10000 }, () => {
  const feed = new IntradayFeed();
  const points = (values: number[]): PricePoint[] => values.map((value, time) => ({ time, value, volume: 100 }));
  feed.publish("600101", points([10.6, 10.5]), []);
  const source = liveSource(feed);
  let commits = 0;
  const view = render(createElement(Profiler, { id: "chart", onRender: () => { commits += 1; } }, createElement(DesktopIntradayChart, { live: source })));
  flush();
  const firstCommits = commits;
  const firstY = lines.at(-1)![1];
  // 同一分钟内最新价 10.5 → 10.55：价域不变，只有 Canvas 重绘。
  act(() => { feed.publish("600101", points([10.6, 10.55]), []); });
  flush();
  assert.notEqual(lines.at(-1)![1], firstY);
  assert.equal(commits, firstCommits);
  assert.ok(view.container.textContent!.includes("10.60"));
  // 新高 11.00 扩大对称价域：刻度文字随之更新。
  act(() => { feed.publish("600101", points([10.6, 11]), []); });
  flush();
  assert.ok(commits > firstCommits);
  assert.ok(view.container.textContent!.includes("11.00"));
  assert.equal(view.container.querySelector(".desktop-intraday")!.getAttribute("data-signature"), "0:continuous:1:11:100");
});
