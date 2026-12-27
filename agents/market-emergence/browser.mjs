// 本地浏览器长验收。先构建本工作树的 apps/web/wasm-pkg，然后从仓库根目录执行
// node scripts/run-long-validation.mjs 300000 -- node agents/market-emergence/browser.mjs
// 仅在独立验证包内缩小账户规模，保留真实表单解析、WASM、Worker、撮合及 IndexedDB。
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
const web = fileURLToPath(new URL("../../apps/web/", import.meta.url));
const fromWeb = createRequire(resolve(web, "package.json"));
const { chromium } = fromWeb("@playwright/test");
const { build, preview } = await import(fromWeb.resolve("vite"));
const outDir = resolve(web, ".tmp/market-emergence");
let configured = false;
const fixture = {
  name: "market-emergence-browser-fixture",
  enforce: "pre",
  transform(code, id) {
    if (!id.endsWith("/src/config/defaults.ts")) return;
    for (const [field, n] of [["retail_count", 128], ["inst_count", 10], ["hot_count", 6]]) {
      const pattern = new RegExp(field + ": [0-9_]+,", "g");
      assert.equal(code.match(pattern)?.length, 1, "缺少唯一的开局配置 " + field);
      code = code.replace(pattern, field + ": " + n + ",");
    }
    configured = true;
    return { code, map: null };
  }
};
process.chdir(web);
await build({root: web, logLevel: "warn", plugins: [fixture], build: {outDir, sourcemap: false, emptyOutDir: true}});
assert.ok(configured, "未应用小规模配置");
const server = await preview({root: web, build: {outDir}, preview: {host: "127.0.0.1", port: 0}});
const url = server.resolvedUrls.local[0];
const browser = await chromium.launch({headless: true});
const modes = ["quick", "full", "reload"];
async function run(mode) {
  const page = await browser.newPage({viewport: {width: 1500, height: 960}});
  page.setDefaultTimeout(30000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  page.on("console", e => { if (e.type() === "error") console.error(mode, e.text().slice(0, 600)); });
  const button = name => page.getByRole("button", {name, exact: true});
  const game = page.locator('.app-root[data-engine-ready="true"]');
  const heading = page.getByRole("heading", {name: "股票模拟游戏 · 启动选择"});
  async function quickSlot() {
    return page.evaluate(async () => {
      const request = req => new Promise((resolve, reject) => {
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => reject(req.error);
      });
      const db = await request(indexedDB.open("stock-market-game-saves"));
      try {
        const data = await request(db.transaction("slots").objectStore("slots").get("stock-game-save"));
        const json = await new Response(data.compressed.stream().pipeThrough(new DecompressionStream("gzip"))).json();
        const candles = Object.values(json.snapshot.daily_candles).map(series => series.at(-1));
        return {
          seed: data.seed, seq: data.seq, tick: json.snapshot.tick, days: json.retained_market_days.map(day => day.date),
          traded: candles.filter(c => c.trade_stats && Number(c.volume) > 0).length,
          count: candles.length, receipts: data.receiptPages, npcs: json.setup.npcs.retail_count,
        };
      } finally { db.close(); }
    });
  }
  async function staged() {
    return page.evaluate(async () => {
      const request = req => new Promise((resolve, reject) => {
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => reject(req.error);
      });
      const db = await request(indexedDB.open("stock-market-game-saves"));
      try {
        const store = db.transaction("slots").objectStore("slots");
        const [keys, writer] = await Promise.all([request(store.getAllKeys()), request(store.get("stock-game-save:writer"))]);
        return {
          saved: keys.includes("stock-game-save"), pages: keys.filter(k => k.startsWith("stock-game-save:history:")).length,
          initializing: writer?.initializing === true,
        };
      } finally { db.close(); }
    });
  }
  async function setup(days) {
    await page.locator(".setup-schema-form").waitFor();
    await button("1 分钟/tick（极速）").click();
    await page.locator('.setup-schema-form input[type="date"]').first().fill("2030-01-07");
    assert.ok(await page.getByRole("radio", {name: /快速初始化/}).isChecked({timeout: 5000}));
    if (days > 0) {
      await page.getByRole("radio", {name: /全量初始化/}).check();
      const duration = page.getByLabel("预模拟交易日数");
      assert.deepEqual(await duration.locator("option").evaluateAll(options => options.map(o => o.value)), ["1", "5", "20", "360"]);
      await duration.selectOption(String(days));
    }
  }
  async function delivered() {
    await game.waitFor({timeout: 90000});
    assert.equal(await page.locator(".app-error").count(), 0);
    const state = await game.evaluate(el => ({day: el.dataset.gameDay, tick: el.dataset.gameTick}));
    console.log(mode, JSON.stringify(state));
    return state;
  }
  try {
    await page.goto(url);
    await heading.waitFor();
    assert.ok(await page.evaluate(() => crossOriginIsolated && typeof SharedArrayBuffer === "function"));
    await setup(mode === "quick" ? 0 : mode === "reload" ? 360 : 1);
    await button("启动游戏").click();
    if (mode === "quick") {
      const state = await delivered();
      assert.equal(state.day, "0");
    } else if (mode === "reload") {
      await page.getByText(/正在全量初始化，已完成 2 \/ 360 个交易日/).first().waitFor({timeout: 180000});
      const deadline = performance.now() + 10000;
      let pending = await staged();
      while (!pending.pages && performance.now() < deadline) {
        await page.waitForTimeout(100);
        pending = await staged();
      }
      console.log("刷新前暂存", JSON.stringify(pending));
      assert.ok(!pending.saved && pending.initializing && pending.pages > 0);
      await page.reload();
      await setup(0);
      await button("启动游戏").click();
      assert.equal((await delivered()).day, "0");
      const fresh = await staged();
      assert.equal(fresh.pages, 0);
      assert.equal(fresh.initializing, false);
      console.log("刷新后重新开局", JSON.stringify(fresh));
    } else {
      await page.getByText(/全量初始化完成/).first().waitFor({timeout: 90000});
      const state = await delivered();
      assert.equal(state.day, "1");
      assert.equal(state.tick, "255");
      await game.locator(".controls").getByRole("button", {name: "继续", exact: true}).waitFor();
      const original = await quickSlot();
      console.log("交付日终", JSON.stringify(original));
      assert.equal(original.npcs, 128);
      assert.deepEqual(original.days, ["2030-01-07"]);
      assert.ok(original.traded > 0, "预模拟后至少一只股票应有真实成交");
      await page.reload();
      await button("开始新游戏").click();
      await page.getByText(/新局首次日终保存成功后/).waitFor();
      await setup(360);
      await page.getByText(/全部预模拟交易日完成并提交成功后/).waitFor();
      await button("确认新开局").click();
      const cancel = page.getByRole("button", {name: /取消加载，返回启动选择/});
      await page.getByText(/正在全量初始化，已完成 [1-9]\d* \/ 360 个交易日/).first().waitFor({timeout: 90000});
      console.log("取消时进度", await page.locator(".app-loading [role=status]").first().innerText());
      await cancel.click();
      await heading.waitFor();
      assert.deepEqual(await quickSlot(), original, "取消后快速槽必须保持原状");
      await button("继续游戏").click();
      const resumed = await delivered();
      assert.equal(resumed.day, state.day);
    }
    assert.deepEqual(errors, []);
  } catch (error) {
    console.error(mode, errors, (await page.locator("body").innerText()).slice(0, 1600));
    throw error;
  } finally {
    await page.close();
  }
}
try {
  console.log("浏览器", browser.version(), "并发上下文", modes.length);
  const results = await Promise.allSettled(modes.map(run));
  const failed = results.filter(r => r.status === "rejected");
  if (failed.length) throw new AggregateError(failed.map(r => r.reason), "真机初始化验收失败");
} finally {
  await browser.close();
  await server.close();
}
