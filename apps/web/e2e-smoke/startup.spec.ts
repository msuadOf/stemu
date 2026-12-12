import { expect } from "@playwright/test";
import { test, startLocal, readyGame } from "./session.ts";

test("远程地址非法时留在启动选择，允许改选本地", async ({ page }) => {
  await page.getByRole("radio", { name: "远程 Server" }).check();
  await page.getByRole("textbox", { name: "Server HTTP(S) 地址" }).fill("not-a-url");
  await page.getByRole("button", { name: "启动游戏" }).click();
  await expect(page.getByRole("alert")).toContainText("Server 地址必须是完整 HTTP(S) 基地址");
  await expect(page.locator(".app-root")).toHaveCount(0);
  await page.getByRole("radio", { name: "本地", exact: true }).check();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await startLocal(page);
  await readyGame(page);
});
