// 真实浏览器实测桌面个股页分时图的绘制帧率（只读观测正式生产构建，不修改游戏状态以外的任何东西）。
// 用法（在 worktree 根目录）：
//   node scripts/run-long-validation.mjs 300000 -- node agents/web-unified-ui/measure-intraday-fps.mjs <baseUrl> <output.json> [label]
// 需先以 `vite preview` 提供 apps/web/dist（带 COOP/COEP，WASM 需要 crossOriginIsolated）。
import { chromium } from "../../apps/web/node_modules/@playwright/test/index.mjs";
import { writeFile } from "node:fs/promises";

const [baseUrl, output, label = "current"] = process.argv.slice(2);
if (!baseUrl || !output) throw new Error("用法：measure-intraday-fps.mjs <baseUrl> <output.json> [label]");
const SPEEDS = (process.env.FPS_SPEEDS ?? "60,720,Infinity").split(",");
const SAMPLE_MS = Number(process.env.FPS_SAMPLE_MS ?? 5000);
const result = { label, baseUrl, viewport: { width: 1440, height: 900 }, sampleMs: SAMPLE_MS, startedAt: new Date().toISOString(), samples: [], errors: [] };
const browser = await chromium.launch({ headless: true, args: ["--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows"] });
try {
  const page = await browser.newPage({ viewport: result.viewport, deviceScaleFactor: 1 });
  page.on("pageerror", error => result.errors.push(String(error)));
  await page.goto(baseUrl);
  await page.getByRole("button", { name: "启动游戏" }).click();
  await page.locator('.app-root[data-engine-ready="true"]').waitFor({ timeout: 60000 });
  await page.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "个股", exact: true }).click();
  await page.locator(".desktop-intraday").waitFor({ timeout: 10000 });
  result.hasCanvas = await page.locator("canvas.intraday-price-canvas").count() > 0;
  await page.evaluate(() => {
    const root = document.querySelector(".app-root");
    const state = { active: false, raf: [], longTasks: [], signatures: 0 };
    window.__fps = state;
    const step = (time) => { if (state.active) state.raf.push(time); requestAnimationFrame(step); };
    requestAnimationFrame(step);
    new PerformanceObserver(list => { if (state.active) state.longTasks.push(...list.getEntries().map(entry => entry.duration)); }).observe({ type: "longtask" });
    // 旧版 SVG 没有绘制计数器：以分时组件 data-signature 变化（= 一次带新数据的 React 提交）作为对照口径。
    const chart = document.querySelector(".desktop-intraday");
    new MutationObserver(() => { if (state.active) state.signatures += 1; }).observe(chart, { attributes: true, attributeFilter: ["data-signature"] });
    state.root = root;
  });
  const select = page.locator(".controls select").first();
  const toggle = page.locator(".controls .simulation-button");
  for (const speed of SPEEDS) {
    await select.selectOption(speed);
    if ((await toggle.textContent())?.includes("继续")) await toggle.click();
    await page.waitForTimeout(1500);
    const start = await page.evaluate(() => {
      const state = window.__fps; state.active = true; state.raf = []; state.longTasks = []; state.signatures = 0;
      const canvas = document.querySelector("canvas.intraday-price-canvas");
      return { at: performance.now(), tick: Number(document.querySelector(".app-root").dataset.gameTick), frames: canvas ? Number(canvas.dataset.renderFrames ?? 0) : null };
    });
    await page.waitForTimeout(SAMPLE_MS);
    const end = await page.evaluate(() => {
      const state = window.__fps; state.active = false;
      const canvas = document.querySelector("canvas.intraday-price-canvas");
      return { at: performance.now(), tick: Number(document.querySelector(".app-root").dataset.gameTick), frames: canvas ? Number(canvas.dataset.renderFrames ?? 0) : null, raf: state.raf, longTasks: state.longTasks, signatures: state.signatures, fpsText: document.querySelector(".render-fps")?.textContent ?? null };
    });
    const seconds = (end.at - start.at) / 1000;
    const intervals = end.raf.slice(1).map((time, index) => time - end.raf[index]).sort((a, b) => a - b);
    const pct = (p) => intervals.length === 0 ? null : intervals[Math.min(intervals.length - 1, Math.floor(intervals.length * p))];
    result.samples.push({
      speed,
      seconds,
      gameTicksPerSecond: (end.tick - start.tick) / seconds,
      canvasDrawsPerSecond: start.frames === null ? null : (end.frames - start.frames) / seconds,
      chartDataCommitsPerSecond: end.signatures / seconds,
      rafPerSecond: end.raf.length / seconds,
      rafIntervalP50Ms: pct(0.5),
      rafIntervalP95Ms: pct(0.95),
      rafIntervalMaxMs: intervals.at(-1) ?? null,
      longTaskCount: end.longTasks.length,
      longTaskTotalMs: end.longTasks.reduce((sum, value) => sum + value, 0),
      statusBarFps: end.fpsText,
    });
  }
  if ((await toggle.textContent())?.includes("暂停")) await toggle.click();
  await page.screenshot({ path: output.replace(/\.json$/, ".png") });
} finally {
  await browser.close();
}
await writeFile(output, JSON.stringify(result, null, 2));
console.log(JSON.stringify(result.samples, null, 2));
if (result.errors.length > 0) { console.error("页面异常：", result.errors); process.exitCode = 1; }
