import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { startServer } from "./server.ts";

export const test = base.extend<{ game: Locator }>({
  page: async ({ page }, runTest) => {
    await page.goto("/");
    await expect(page.getByRole("heading", { name: "股票模拟游戏 · 启动选择" })).toBeVisible();
    await expect(page.getByRole("radio", { name: "本地", exact: true })).toBeChecked();
    await expect(page.locator(".app-root")).toHaveCount(0);
    await runTest(page);
    expect((await page.pageErrors()).map(error => error.message), "页面出现未捕获异常").toEqual([]);
  },
  game: async ({ page }, runTest, info) => {
    const server = ["remote", "remote-days"].includes(info.project.name) ? await startServer(info.outputPath("market.sqlite")) : null;
    try {
      if (server) {
        await page.getByRole("radio", { name: "远程 Server" }).check();
        await page.getByRole("textbox", { name: "Server HTTP(S) 地址" }).fill(server.url);
        await page.getByRole("button", { name: "启动游戏" }).click();
        await page.getByRole("button", { name: "明确创建匿名身份并登录" }).click();
        await page.getByLabel("确认创建共享市场并理解全局影响").check();
        const [socket] = await Promise.all([
          page.waitForEvent("websocket", ws => new URL(ws.url()).host === new URL(server.url).host),
          page.getByRole("button", { name: "创建共享市场", exact: true }).click(),
        ]);
        expect(socket.isClosed()).toBe(false);
      } else {
        await startLocal(page);
      }
      await runTest(await readyGame(page));
    } finally {
      await server?.stop();
    }
  },
});

export async function startLocal(page: Page) {
  expect(await page.evaluate("crossOriginIsolated && typeof SharedArrayBuffer === 'function'")).toBe(true);
  await page.getByRole("button", { name: "启动游戏" }).click();
}

export async function readyGame(page: Page) {
  const game = page.locator(".app-root");
  await expect(game).toHaveAttribute("data-engine-ready", "true");
  await expect(page.locator(".app-error")).toHaveCount(0);
  return game;
}
