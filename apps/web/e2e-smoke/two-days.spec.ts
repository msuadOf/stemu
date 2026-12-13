import { expect } from "@playwright/test";
import { browserControls } from "./market.ts";
import { test } from "./session.ts";

test("正式默认开局连续完成两个交易日并进入第三日", async ({ game }, info) => {
  const page = game.page();
  const generation = await game.getAttribute("data-game-generation");
  expect(generation).toBeTruthy();
  await expect(game).toHaveAttribute("data-game-day", "0");
  await game.locator(".controls select").first().selectOption("Infinity");
  const savedDays = new Set<string>();
  const local = info.project.name === "wasm-days";
  let advancedOnThirdDay = false;
  let day = 0;
  let tick = 0;
  // 同一次读取取得时钟和错误，避免在两次跨进程读取之间发生日切。
  for (;;) {
    const state = await page.locator(".app-root, .app-error, .notice").evaluateAll(elements => {
      const root = elements.find(element => element.matches(".app-root"));
      return {
        notice: elements.find(element => element.matches(".notice"))?.textContent,
        error: elements.find(element => element.matches(".app-error"))?.textContent,
        generation: root?.getAttribute("data-game-generation"),
        day: Number(root?.getAttribute("data-game-day")),
        tick: Number(root?.getAttribute("data-game-tick")),
      };
    });
    if (state.error) throw new Error(state.error);
    if (state.notice?.includes("失败")) throw new Error(state.notice);
    if (state.notice?.startsWith("日终存档已更新") && !savedDays.has(state.notice)) {
      savedDays.add(state.notice);
      console.log(state.notice);
    }
    expect(state.generation).toBe(generation);
    expect(state.day).toBeGreaterThanOrEqual(day);
    expect(state.day).toBeLessThanOrEqual(day + 1);
    expect(state.tick).toBeGreaterThanOrEqual(tick);
    expect(state.day).toBeLessThanOrEqual(2);
    if (!advancedOnThirdDay && day === 2 && state.tick > tick) {
      advancedOnThirdDay = true;
      // 已验证第三日可继续推进，暂停行情等待第二份存档落盘。
      const market = browserControls(page);
      await market.pause();
      await market.paused();
    }
    if (advancedOnThirdDay && (!local || savedDays.size === 2)) break;
    if (state.day !== day) console.log(`进入第 ${state.day + 1} 个交易日，tick ${state.tick}`);
    ({ day, tick } = state);
    await page.waitForTimeout(250);
  }
  await expect(page.locator(".app-error")).toHaveCount(0);
});
