import { expect } from "@playwright/test";
import { test } from "./session.ts";
import { browserControls, registerMarketTest, type MarketControls } from "./market.ts";

registerMarketTest(test.extend<{ market: MarketControls }>({
  market: async ({ game }, runTest) => runTest(browserControls(game.page())),
}));

test.describe("手机触屏", () => {
  test.use({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  test("从行情进入个股并返回列表", async ({ game }) => {
    const first = game.locator(".mobile-market-row").first();
    await first.tap();
    const detail = game.locator(".mobile-detail-page");
    await expect(detail.getByLabel("五档盘口，数量单位为手")).toBeVisible();
    await detail.getByRole("button", { name: "返回股票列表" }).tap();
    await expect(first).toBeVisible();
    expect(await game.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  });
});
