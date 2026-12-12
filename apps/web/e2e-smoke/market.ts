import { expect, type Page, type TestType } from "@playwright/test";

// 宿主只负责操作控件和读取页面，玩家流程与断言由三端共用。
export interface MarketControls {
  tick(): Promise<string | null>;
  pause(): Promise<void>;
  paused(): Promise<void>;
  openTrade(): Promise<void>;
  quantityVisible(): Promise<void>;
}

export function registerMarketTest<T extends { market: MarketControls }, W extends object>(test: TestType<T, W>) {
  test("桌面从首页启动游戏，推进行情、暂停并查看交易面板", async ({ market }) => {
    await expect.poll(() => market.tick(), { message: "行情应推进到首个 tick", intervals: [100] }).toMatch(/^[1-9]\d*$/);
    await market.pause();
    await market.paused();
    await market.openTrade();
    await market.quantityVisible();
  });
}

export function browserControls(page: Page): MarketControls {
  const game = page.locator(".app-root");
  const controls = game.locator(".controls");
  return {
    tick: () => game.getAttribute("data-game-tick"),
    pause: () => controls.getByRole("button", { name: "暂停", exact: true }).click(),
    paused: () => expect(controls.getByRole("button", { name: "继续", exact: true })).toBeEnabled(),
    openTrade: () => game.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "交易", exact: true }).click(),
    quantityVisible: () => expect(game.locator('.trade-ticket[data-side="Buy"]').getByLabel("数量（手）")).toBeVisible(),
  };
}
