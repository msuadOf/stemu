import { expect } from "@playwright/test";
import { browserControls } from "./market.ts";
import { readyGame, test } from "./session.ts";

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
    if (advancedOnThirdDay) {
      if (!local) break;
      // 休市自然日也会写档，已完成 0 个交易日的回执不能算作第一个交易日。通知可能被下一条覆盖。
      const history = await page.evaluate<string>('localStorage.getItem("stock-game.runtime-log") ?? ""');
      const receipts = [...history.matchAll(/快速槽写入完成 · (\d{4}-\d{2}-\d{2}) · 已完成 (\d+) 个交易日 · seq (\d+)/g)];
      const completed = new Set(receipts.map(match => Number(match[2])).filter(value => value > 0));
      if (completed.size === 2 && savedDays.size >= 2) {
        expect([...completed].sort()).toEqual([1, 2]);
        expect(new Set(receipts.filter(match => Number(match[2]) > 0).map(match => match[1])).size).toBeGreaterThanOrEqual(2);
        break;
      }
    }
    if (state.day !== day) console.log(`进入第 ${state.day + 1} 个交易日，tick ${state.tick}`);
    ({ day, tick } = state);
    await page.waitForTimeout(250);
  }
  await expect(page.locator(".app-error")).toHaveCount(0);
  if (local) {
    // 重新启动同一个浏览器上下文，验证第二次日结写出的快速槽确实可以恢复。
    const started = Date.now();
    await page.reload();
    await page.getByRole("button", { name: "继续游戏", exact: true }).click();
    // 大档恢复使用本用例剩余的时间，避免普通定位断言在恢复中途提前结束。
    const result = page.locator('.app-root[data-engine-ready="true"], .app-error');
    await result.waitFor({ state: "attached", timeout: info.timeout });
    if (await page.locator(".app-error").count()) throw new Error(await page.locator(".app-error").innerText());
    const restored = await readyGame(page);
    const elapsed = Date.now() - started;
    console.log(`刷新并恢复第二份日终档耗时 ${elapsed} ms`);
    if (elapsed > 5000) console.warn("大档恢复超过 5 秒目标");
    await expect(restored).toHaveAttribute("data-game-day", "2");
    await expect(page.locator(".notice")).toContainText("已读档（第 3 个交易日）");
  }
});
