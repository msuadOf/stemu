import { expect, test, type Locator, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import { gunzipSync } from "node:zlib";
import { readQuickArchive } from "./quick-archive.ts";

const STOCK_CODE = "600101";
const AUCTION_PRICE = "10.08";
const CONTINUOUS_PRICE = "10.98";
type E2EGlobal = typeof globalThis & {
  __STOCK_GAME_E2E__?: {
    advanceToTick(target: number): Promise<number>;
    snapshot(): { tick: number; accounts: Record<string, { cash: string; reserved_cash: string }> };
  };
};

async function expectEngineReady(page: Page): Promise<void> {
  await expect(page.locator(".app-root")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".app-error")).toHaveCount(0);
  await expect(page.locator(".app-root")).toHaveAttribute("data-engine-ready", "true");
  await page.waitForFunction(() => Boolean((globalThis as E2EGlobal).__STOCK_GAME_E2E__));
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "0");
}

async function openGame(page: Page): Promise<void> {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto("/?tradingE2E=1");
  await expectEngineReady(page);
  await page.getByRole("navigation", {name:"桌面主导航"}).getByRole("button", {name:"交易", exact:true}).click();
}

async function expectArchivedTick(page: Page, tick: number): Promise<void> {
  await expect.poll(async () => {
    const raw = await readQuickArchive(page, true);
    if (!raw?.startsWith("gzip:")) return null;
    const slot = JSON.parse(gunzipSync(Buffer.from(raw.slice(5), "base64")).toString("utf8")) as { snapshot?: { tick?: number } };
    return slot.snapshot?.tick ?? null;
  }).toBe(tick);
}

async function advanceToTick(page: Page, target: number): Promise<number> {
  return page.evaluate(async (nextTick) => {
    const controls = (globalThis as E2EGlobal).__STOCK_GAME_E2E__;
    if (!controls) throw new Error("E2E engine controls are unavailable");
    return controls.advanceToTick(nextTick);
  }, target);
}

function orderPanel(page: Page): Locator {
  return page.locator('#section-order .trade-ticket[data-side="Buy"]');
}

async function fillLimitBuy(page: Page, price: string, quantity = "100"): Promise<void> {
  const panel = orderPanel(page);
  await panel.getByLabel("委托类型").selectOption("limit");
  await panel.getByPlaceholder("委托价").fill(price);
  await panel.getByPlaceholder("买入按手；零股一次卖完").fill(String(Number(quantity) / 100));
  await panel.getByRole("button", { name: "买入", exact: true }).click();
}

function playerOrder(page: Page): Locator {
  return page.locator(".player-order-item").filter({ hasText: STOCK_CODE });
}

function availableCash(page: Page): Locator {
  return page.locator(".assets .asset").filter({ hasText: "可用资金" }).locator(".value");
}

function normalizeVisibleText(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}


test("开盘集合竞价明确拒绝市价委托", async ({ page }) => {
  await openGame(page);
  const panel = orderPanel(page);
  await panel.getByLabel("委托类型").selectOption("market");
  await expect(panel.getByPlaceholder("市价委托无需价格")).toBeDisabled();
  await panel.getByRole("button", { name: "买入", exact: true }).click();
  await expect(page.locator(".notice")).toContainText("集合竞价仅接受限价委托");

  await advanceToTick(page, 1);

  await expect(panel.locator(".trade-ticket-feedback")).toContainText("集合竞价仅接受限价委托");
  await expect(playerOrder(page)).toHaveCount(0);
});

test("09:15–09:20 的未成交限价委托可撤销并释放冻结", async ({ page }) => {
  await openGame(page);
  await fillLimitBuy(page, AUCTION_PRICE);
  await advanceToTick(page, 1);

  const order = playerOrder(page);
  await expect(order).toContainText("资金已冻结");
  await expect(order).toContainText(`${AUCTION_PRICE} 元`);
  await expect(order).toContainText("100 股");
  await order.getByRole("button", { name: "撤单" }).click();
  await advanceToTick(page, 2);

  await expect(order).toHaveCount(0);
  await expect(page.getByText("暂无活动委托；限价单未成交时会显示在这里。")).toBeVisible();
});

test("09:20–09:25 的集合竞价委托不可撤销且继续冻结", async ({ page }) => {
  await openGame(page);
  await fillLimitBuy(page, AUCTION_PRICE);
  await advanceToTick(page, 1);
  const order = playerOrder(page);
  await expect(order).toContainText("资金已冻结");

  await advanceToTick(page, 3);
  await expect(page.locator(".day-tag time")).toHaveText("09:20:00");
  await order.getByRole("button", { name: "撤单" }).click();
  await advanceToTick(page, 4);

  await expect(page.locator(".notice")).toContainText("集合竞价委托当前不可撤销");
  await expect(order).toContainText("资金已冻结");

  await advanceToTick(page, 9);
  await expect(order).toHaveAttribute("data-order-venue", "Continuous");
  await order.getByRole("button", { name: "撤单" }).click();
  await advanceToTick(page, 10);
  await expect(order).toHaveCount(0);
});

test("连续竞价展示活动委托冻结，并明确拒绝资金不足的买单", async ({ page }, testInfo) => {
  await openGame(page);
  await advanceToTick(page, 31);
  await expectArchivedTick(page, 30);
  const savedArchive = await readQuickArchive(page);
  if (!savedArchive?.startsWith("gzip:")) throw new Error("缺少可读取的日终快速槽存档");
  const archive = JSON.parse(gunzipSync(Buffer.from(savedArchive.slice("gzip:".length), "base64")).toString("utf8")) as {
    snapshot?: { accounts?: Record<string, { cash?: string }> };
  };
  const player = archive.snapshot?.accounts?.["0"];
  if (!player) throw new Error("日终存档缺少当前玩家账户");
  player.cash = "200000";
  const lowCashSavePath = testInfo.outputPath("low-cash-save.json");
  await writeFile(lowCashSavePath, JSON.stringify(archive));
  await page.getByRole("button", { name: "游戏与存档" }).click();
  await page.evaluate(() => Object.defineProperty(globalThis, "showOpenFilePicker", { configurable: true, value: undefined }));
  const fileChooserPromise = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "从文件读取" }).click();
  await (await fileChooserPromise).setFiles(lowCashSavePath);
  await expect(page.locator(".notice")).toContainText("已读档");
  const restored = await page.evaluate(() => {
    const controls = (globalThis as E2EGlobal).__STOCK_GAME_E2E__;
    if (!controls) throw new Error("E2E engine controls are unavailable");
    return controls.snapshot();
  });
  expect(restored.tick).toBe(30);
  expect(restored.accounts["0"]?.cash).toBe("200000");
  expect(restored.accounts["0"]?.reserved_cash).toBe("0");
  await expect(page.locator(".player-order-item")).toHaveCount(0);
  await page.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "交易", exact: true }).click();
  await advanceToTick(page, 39);
  const beforeOrder = await page.evaluate(() => {
    const controls = (globalThis as E2EGlobal).__STOCK_GAME_E2E__;
    if (!controls) throw new Error("E2E engine controls are unavailable");
    return controls.snapshot().accounts["0"];
  });
  if (!beforeOrder) throw new Error("当前玩家账户快照不可用");
  const availableBefore = BigInt(beforeOrder.cash) - BigInt(beforeOrder.reserved_cash);

  await fillLimitBuy(page, CONTINUOUS_PRICE);
  await advanceToTick(page, 40);

  const order = playerOrder(page);
  await expect(page.locator(".app-error")).toHaveCount(0);
  await expect(page.locator(".day-tag time")).toHaveText("09:43:10");
  await expect(order).toContainText("资金已冻结");
  const afterOrder = await page.evaluate(() => {
    const controls = (globalThis as E2EGlobal).__STOCK_GAME_E2E__;
    if (!controls) throw new Error("E2E engine controls are unavailable");
    return controls.snapshot().accounts["0"];
  });
  if (!afterOrder) throw new Error("当前玩家账户快照不可用");
  const availableAfter = BigInt(afterOrder.cash) - BigInt(afterOrder.reserved_cash);
  expect(BigInt(afterOrder.reserved_cash)).toBeGreaterThan(BigInt(beforeOrder.reserved_cash));
  expect(availableAfter).toBeLessThan(availableBefore);

  await fillLimitBuy(page, "11.20", "100");
  await advanceToTick(page, 41);

  await expect(page.locator(".notice")).toContainText("资金不足");
  await expect(order).toContainText("资金已冻结");
});

test("日内不写档，日终委托失效后存档经刷新读档保留资金和持仓，并可继续推进", async ({ page }) => {
  const metadataRequests: string[] = [];
  page.on("request", request => {
    if (/\/(?:verified-restore-capability|wasm-build-provenance)\.json$/.test(new URL(request.url()).pathname)) metadataRequests.push(request.url());
  });
  await openGame(page);
  await advanceToTick(page, 9);
  await fillLimitBuy(page, CONTINUOUS_PRICE);
  await advanceToTick(page, 10);
  await expect(playerOrder(page)).toContainText("资金已冻结");

  // 1 月 1 日是休市自然日，进入次日可能已自动归档；日内保存必须逐字节保留该存档。
  const priorArchive = await readQuickArchive(page);
  await page.getByRole("button", {name:"游戏与存档"}).click();
  await page.getByRole("button", {name:"日终存档说明"}).click();
  await page.getByRole("navigation", {name:"桌面主导航"}).getByRole("button", {name:"交易", exact:true}).click();
  await expect(page.locator(".notice")).toContainText("日内不写档");
  expect(await readQuickArchive(page)).toBe(priorArchive);

  // fixture 每日 30 tick，tick 31 前的 CivilUpdate 屏障只归档 tick 30。
  await advanceToTick(page, 31);
  await expect(page.locator(".notice")).toContainText("日终存档已更新");
  await expect(page.locator(".player-order-item")).toHaveCount(0);
  await expect(page.locator(".player-orders-empty")).toBeVisible();
  const savedTick = 30;
  const savedCash = await availableCash(page).innerText();
  const positions = page.locator("#section-positions tbody");
  const savedPositions = normalizeVisibleText(await positions.innerText());
  await expectArchivedTick(page, 30);
  const archived = await readQuickArchive(page);
  expect(archived).toMatch(/^gzip:/);
  await advanceToTick(page, 32);
  expect(await readQuickArchive(page)).toBe(archived);

  await page.reload();
  await expectEngineReady(page);
  await page.getByRole("button", {name:"游戏与存档"}).click();
  await page.getByRole("button", {name:"读取本地进度"}).click();
  await page.getByRole("navigation", {name:"桌面主导航"}).getByRole("button", {name:"交易", exact:true}).click();
  await expect(page.locator(".notice")).toContainText("已读档");
  expect(metadataRequests).toEqual([]);
  await expect(availableCash(page)).toHaveText(savedCash);
  await expect.poll(async () => normalizeVisibleText(await positions.innerText())).toBe(savedPositions);
  await expect(page.locator(".player-order-item")).toHaveCount(0);
  await expect(page.locator(".player-orders-empty")).toBeVisible();
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", String(savedTick));
  await expect(page.locator(".day-tag time")).toHaveText("09:15:00");

  await advanceToTick(page, savedTick + 1);
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", String(savedTick + 1));
});

test("LocalStorage 存档容量不足时日终快速槽仍可写入并在刷新后读档", async ({ page }) => {
  await page.addInitScript(() => {
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function(key: string, value: string) {
      if (key === "stock-game-save") throw new DOMException("存档超过 LocalStorage 容量", "QuotaExceededError");
      return original.call(this, key, value);
    };
  });
  await openGame(page);
  await advanceToTick(page, 31);
  await expect(page.locator(".notice")).toContainText("日终存档已更新");
  await expect(page.locator(".notice")).not.toContainText("失败");
  await expectArchivedTick(page, 30);
  await page.reload();
  await expectEngineReady(page);
  await page.getByRole("button", { name: "游戏与存档" }).click();
  await page.getByRole("button", { name: "读取本地进度" }).click();
  await expect(page.locator(".notice")).toContainText("已读档");
  await expect(page.locator(".app-root")).toHaveAttribute("data-game-tick", "30");
  await expect(page.locator(".app-error")).toHaveCount(0);
});

test("连续两次日结写入快速槽，刷新后恢复第二次日结并推进到第三天首拍", async ({ page }) => {
  await openGame(page);
  // 开局休市也会写档，必须检查实际写入的日终 tick，不能只看成功提示。
  for (const close of [30, 60]) {
    await advanceToTick(page, close + 1);
    await expectArchivedTick(page, close);
    await expect(page.locator(".app-error")).toHaveCount(0);
  }
  await page.reload();
  await expectEngineReady(page);
  await page.getByRole("button", { name: "游戏与存档" }).click();
  await page.getByRole("button", { name: "读取本地进度" }).click();
  await expect(page.locator(".notice")).toContainText("已读档（第 3 个交易日）");
  const root = page.locator(".app-root");
  await expect(root).toHaveAttribute("data-game-tick", "60");
  await advanceToTick(page, 61);
  await expect(root).toHaveAttribute("data-game-tick", "61");
  await expect(root).toHaveAttribute("data-game-day", "2");
  await expect(page.locator(".app-error")).toHaveCount(0);
});
