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

test("运行异常显示文件行列，刷新后仍可查看上一次记录并关闭详细日志", async ({ page }) => {
  await page.locator(".runtime-diagnostics summary").click();
  const verbose = page.getByRole("checkbox", { name: /Console/ });
  await verbose.check();
  await page.evaluate(`
    window.dispatchEvent(new ErrorEvent("error", {
      filename: "chart.js", lineno: 27, colno: 8, message: "图表异常演练",
    }));
  `);
  await expect(page.getByRole("alert")).toContainText("chart.js:27:8");
  await page.getByRole("button", { name: "关闭提示" }).click();
  await page.reload();
  await page.locator(".runtime-diagnostics summary").click();
  await expect(verbose).toBeChecked();
  await expect(page.locator(".runtime-diagnostics pre")).toContainText("图表异常演练");
  await verbose.uncheck();
  await page.reload();
  await page.locator(".runtime-diagnostics summary").click();
  await expect(verbose).not.toBeChecked();
});

test("损坏的快速槽可在启动前删除，保留其他偏好并允许直接新开局", async ({ page }) => {
  await page.evaluate(`localStorage.setItem('stock-game-save', 'broken'); localStorage.setItem('other', 'keep')`);
  await page.reload();
  await expect(page.getByRole("button", { name: "继续游戏" })).toBeVisible();
  await page.getByRole("button", { name: "删除存档" }).click();
  await page.getByRole("button", { name: "取消", exact: true }).click();
  expect(await page.evaluate(`localStorage.getItem('stock-game-save')`)).toBe("broken");
  await page.getByRole("button", { name: "删除存档" }).click();
  await page.getByRole("button", { name: "确认删除" }).click();
  await expect(page.getByText(/暂无日终存档/)).toBeVisible();
  expect(await page.evaluate(`localStorage.getItem('stock-game-save')`)).toBeNull();
  expect(await page.evaluate(`localStorage.getItem('other')`)).toBe("keep");
  await page.evaluate(`localStorage.setItem('stock-game-save', 'broken')`);
  await page.reload();
  await page.getByRole("button", { name: "开始新游戏" }).click();
  await page.getByRole("button", { name: "确认新开局" }).click();
  await readyGame(page);
  expect(await page.evaluate(`localStorage.getItem('stock-game-save')`)).toBe("broken");
});
