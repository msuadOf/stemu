import { expect, test, type Page } from "@playwright/test";

test.setTimeout(60_000);

async function expectEngineReady(page: Page): Promise<void> {
  const root = page.locator(".app-root");
  await expect(root).toBeVisible({ timeout: 30_000 });
  await expect(root).toHaveAttribute("data-engine-ready", "true", { timeout: 45_000 });
  await expect(page.locator(".app-error")).toHaveCount(0);
}

test("在启动选择界面开启公司系统默认预设后创建真实 WASM 新局，公司资料出现公司契约能力面", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto("/?tradingE2E=1");
  await expectEngineReady(page);
  await page.getByRole("button", { name: "游戏与存档", exact: true }).click();
  await page.getByRole("button", { name: "返回启动选择", exact: true }).click();
  await expect(page.getByRole("heading", { name: "股票模拟游戏 · 启动选择" })).toBeVisible({ timeout: 30_000 });
  const advanced = page.locator("details.new-game-advanced");
  await expect(advanced.locator("summary")).toHaveText("高级设置 · 季度财报（默认） · 公司系统关闭（默认）");
  await advanced.locator("summary").click();
  await expect(advanced.getByRole("switch", { name: /公司系统 Simulation 模式/ })).toBeDisabled();
  await advanced.getByRole("switch", { name: /启用公司系统/ }).click();
  await expect(advanced.locator("summary")).toHaveText("高级设置 · 季度财报（默认） · 公司系统：默认预设 · 简税");
  await expect(advanced.getByRole("switch", { name: /配股／增发/ })).toBeDisabled();
  await expect(advanced.getByRole("switch", { name: /发行人回购/ })).toBeEnabled();
  await expect(advanced.getByRole("table", { name: "默认公司预设（每季度基准）" })).toBeVisible();
  await page.getByRole("button", { name: "启动游戏", exact: true }).click();
  await expectEngineReady(page);
  await page.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "个股", exact: true }).click();
  await page.getByRole("button", { name: "公司资料 F10", exact: true }).click();
  const panel = page.getByRole("region", { name: "公司信息" });
  await expect(panel.getByRole("region", { name: "公司共同契约能力面" })).toBeVisible({ timeout: 30_000 });
  await expect(panel.locator(":scope > p[role=alert]")).toHaveCount(0);
  // 局内设置只读展示当前局已固化的开局配置。
  await page.getByRole("button", { name: "游戏与存档", exact: true }).click();
  await expect(page.getByRole("region", { name: "当前局配置" })).toContainText("公司系统：已启用");
});
