import { expect, test, type Page } from "@playwright/test";
import { gunzipSync } from "node:zlib";
import { readQuickArchive } from "./quick-archive.ts";

test.setTimeout(10_000);

async function preparePendingWrite(page: Page) {
  // 归档写入发生在独立 Worker；通过同源 BroadcastChannel 延迟真实写入，不替换档案或 IndexedDB 输出。
  await page.addInitScript({ content: `(() => {
    const channel = new BroadcastChannel("stock-game-save-write-test");
    let stage = null;
    const entered = new Promise(resolve => {
      channel.onmessage = event => {
        if (event.data?.type !== "entered") return;
        stage = event.data.stage;
        resolve(stage);
      };
    });
    globalThis.__STOCK_GAME_SAVE_WRITE_TEST__ = {
      arm() { stage = null; channel.postMessage({ type: "arm" }); },
      entered,
      release(fail) {
        if (stage === null) throw new Error("没有正在等待的压缩写入");
        channel.postMessage({ type: "release", fail });
      }
    };
  })();` });
  await page.setViewportSize({ width: 902, height: 833 });
  await page.goto("/?tradingE2E=1");
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "0");
  await page.evaluate(`globalThis.__STOCK_GAME_E2E__.advanceToTick(1)`);
  await expect.poll(async () => {
    const raw = await readQuickArchive(page);
    if (raw === null) return null;
    const slot = JSON.parse(gunzipSync(Buffer.from(raw.slice(5), "base64")).toString("utf8")) as { snapshot: { tick: number } };
    return slot.snapshot.tick;
  }, { intervals: [50, 100, 150] }).toBe(0);
  const previous = await readQuickArchive(page);
  await page.evaluate(`globalThis.__STOCK_GAME_E2E__.advanceToTick(30)`);
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "30");
  await page.evaluate(`globalThis.__STOCK_GAME_SAVE_WRITE_TEST__.arm()`);
  await page.evaluate(`globalThis.__STOCK_GAME_E2E__.advanceToTick(31)`);
  expect(await page.evaluate(`globalThis.__STOCK_GAME_SAVE_WRITE_TEST__.entered`)).toBe("compressed");
  expect(await readQuickArchive(page)).toBe(previous);
  await page.getByRole("button", { name: "游戏与存档", exact: true }).click();
  await page.getByRole("button", { name: "读取本地进度", exact: true }).click();
  return previous;
}

test("日终压缩尚未完成时点击读档，等待提交后载入当日快速槽", async ({ page }, testInfo) => {
  await preparePendingWrite(page);
  await expect(page.locator(".notice")).toContainText("正在读取日终快速存档");
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "31");
  await page.screenshot({ path: testInfo.outputPath("quick-load-waiting.png") });
  await page.evaluate(`globalThis.__STOCK_GAME_SAVE_WRITE_TEST__.release(false)`);
  await expect(page.locator(".notice")).toContainText("已读档");
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "30");
  await page.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "个股", exact: true }).click();
  await page.getByRole("button", { name: "公司资料 F10", exact: true }).click();
  await expect(page.getByLabel("当前模拟日历")).toContainText("2030-01-03");
});

test("读档等待的真实压缩写入失败时保留当前局与上一有效快速槽", async ({ page }) => {
  const previous = await preparePendingWrite(page);
  await expect(page.locator(".notice")).toContainText("正在读取日终快速存档");
  await page.evaluate(`globalThis.__STOCK_GAME_SAVE_WRITE_TEST__.release(true)`);
  await expect(page.getByRole("status").filter({ hasText: "读取日终存档失败" })).toHaveText(/^读取日终存档失败：日终归档 \d+ 写入失败：写入浏览器存档失败：验收压缩写入失败$/);
  await expect(page.locator(".app-error")).toHaveAttribute("data-game-tick", "31");
  expect(await readQuickArchive(page)).toBe(previous);
});

test("跨日后导出已落盘的日结，当前日内进度不写入历史", async ({ page }) => {
  await page.goto("/?tradingE2E=1");
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "0");
  await page.evaluate("globalThis.__STOCK_GAME_E2E__.advanceToTick(31)");
  const saved = await page.evaluate<{ snapshot: { tick: number; seq: number }; civil_clock: { settled_through: string } }>(
    `globalThis.__STOCK_GAME_E2E__.exportDayEnd().then(({snapshot, civil_clock}) => ({
      snapshot: { tick: snapshot.tick, seq: snapshot.seq },
      civil_clock: { settled_through: civil_clock.settled_through }
    }))`,
  );
  expect(saved.snapshot.tick).toBe(30);
  const raw = await readQuickArchive(page, true);
  if (!raw) throw new Error("快速槽没有已确认的日结");
  const stored = JSON.parse(gunzipSync(Buffer.from(raw.slice(5), "base64")).toString("utf8"));
  expect(saved.snapshot.seq).toBe(stored.snapshot.seq);
  expect(saved.civil_clock.settled_through).toBe(stored.civil_clock.settled_through);
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "31");
});
