import { test, expect } from "@playwright/test";
import { spawn } from "node:child_process";
import { createServer } from "node:net";
import { resolve } from "node:path";
import { registerMarketTest, type MarketControls } from "./market.ts";

async function driverPort() {
  const listener = createServer();
  await new Promise<void>((done, fail) => listener.once("error", fail).listen(0, "127.0.0.1", done));
  const address = listener.address();
  await new Promise<void>((done, fail) => listener.close(error => error ? fail(error) : done()));
  if (!address || typeof address === "string") throw new Error("未分配 WebDriver 端口");
  return String(address.port);
}

// 仅连接独立测试程序中的 WebdriverIO 内嵌驱动。Playwright 负责调度、断言和报告。
const desktop = test.extend<{ market: MarketControls }>({
  market: async ({ request }, runTest, info) => {
    const port = await driverPort();
    const base = `http://127.0.0.1:${port}`;
    const bin = resolve("../../target/smoke", process.platform === "win32" ? "ui-smoke.exe" : "ui-smoke");
    const app = spawn(bin, [info.outputPath("archive.sqlite3")], {
      env: { ...process.env, TAURI_WEBDRIVER_PORT: port },
      stdio: "inherit",
    });
    const closed = new Promise<void>(done => app.once("close", () => done()));
    let launchError: Error | undefined;
    app.once("error", error => { launchError = error; });
    try {
      await expect(async () => {
        if (launchError) throw launchError;
        expect(app.exitCode, "Tauri 窗口提前退出").toBeNull();
        expect((await request.get(base + "/status", { timeout: 500 })).ok()).toBe(true);
      }).toPass({ timeout: 4000, intervals: [80] });
      const session = await request.post(base + "/session", { data: { capabilities: {} }, failOnStatusCode: true });
      const url = base + "/session/" + (await session.json()).value.sessionId;
      async function post(path: string, data: object) {
        const response = await request.post(url + path, { data, failOnStatusCode: true });
        return (await response.json()).value;
      }
      const execute = (script: string) => post("/execute/sync", { script, args: [] });
      async function click(xpath: string) {
        const element = await post("/element", { using: "xpath", value: xpath });
        const id = element["element-6066-11e4-a52e-4f735466cecf"];
        await post(`/element/${id}/click`, {});
      }
      async function waitFor(condition: string) {
        await expect.poll(() => execute("return Boolean(" + condition + ")"), { message: condition, intervals: [80] }).toBe(true);
      }
      const root = 'document.querySelector(".app-root")';
      const toggle = 'document.querySelector(".controls .simulation-button")';
      await waitFor('window.__TAURI_INTERNALS__ && document.querySelector("#startup-title")');
      await waitFor('document.querySelector("input[value=local]")?.checked');
      await waitFor('document.querySelector(".startup-slot button[type=submit]")');
      await click('//button[@type="submit" and (text()="启动游戏" or text()="继续游戏")]');
      await waitFor(`${root}?.dataset.engineReady === "true" && !document.querySelector(".app-error")`);
      await runTest({
        tick: () => execute(`return ${root}.dataset.gameTick`),
        async pause() {
          await waitFor(`${toggle}?.innerText.trim() === "暂停" && !${toggle}.disabled`);
          await click('//button[contains(@class,"simulation-button")]');
        },
        paused: () => waitFor(`${toggle}?.innerText.trim() === "继续" && !${toggle}.disabled`),
        openTrade: () => click('//nav[@aria-label="桌面主导航"]/button[text()="交易"]'),
        quantityVisible: () => waitFor('document.querySelector(".trade-ticket[data-side=Buy] input[id$=quantity]")?.getClientRects().length'),
      });
      await request.delete(url, { failOnStatusCode: true });
    } finally {
      app.kill();
      await closed;
    }
  },
});

registerMarketTest(desktop);
