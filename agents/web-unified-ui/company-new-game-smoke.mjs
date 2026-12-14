// 真实浏览器：在设置中心展开高级设置、开启公司系统并创建新局，确认 WASM 会话创建成功、能推进行情且公司资料有数据。
// 用法：node agents/web-unified-ui/company-new-game-smoke.mjs <baseUrl> <screenshot.png>
import { chromium } from "../../apps/web/node_modules/@playwright/test/index.mjs";

const [baseUrl, shot] = process.argv.slice(2);
const browser = await chromium.launch({ headless: true });
const errors = [];
try {
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.on("pageerror", error => errors.push(String(error)));
  const consoleLines = [];
  page.on("console", message => { consoleLines.push(`[${message.type()}] ${message.text()}`.slice(0, 400)); });
  page.on("worker", worker => worker.on("console", message => consoleLines.push(`[worker ${message.type()}] ${message.text()}`.slice(0, 400))));
  await page.goto(baseUrl);
  await page.getByRole("button", { name: "启动游戏" }).click();
  await page.locator('.app-root[data-engine-ready="true"]').waitFor({ timeout: 90000 });
  // 首局启动后的快速槽归档仍在进行时立即替换会话，本机环境会触发宿主释放失败（与公司系统无关，见自查）；先等待归档空闲。
  await page.waitForTimeout(Number(process.env.SETTLE_MS ?? 15000));
  await page.getByRole("button", { name: "游戏与存档", exact: true }).click();
  await page.locator("details.new-game-advanced > summary").click();
  if (process.env.COMPANY !== "0") await page.getByRole("checkbox", { name: /启用公司系统/ }).check();
  const summary = await page.locator("details.new-game-advanced > summary").textContent();
  console.log("摘要：", summary);
  await page.getByRole("button", { name: "创建新游戏", exact: true }).click();
  try {
    await page.locator('.app-root[data-engine-ready="true"]').waitFor({ timeout: 120000 });
  } catch (error) {
    await page.screenshot({ path: shot.replace(/\.png$/, "-timeout.png") });
    console.log("超时时页面：", (await page.locator("body").innerText()).slice(0, 1500));
    console.log("控制台：\n" + consoleLines.slice(-60).join("\n"));
    throw error;
  }
  await page.waitForFunction(() => document.querySelector(".notice")?.textContent?.includes("创建新模拟会话"), null, { timeout: 120000 });
  console.log("通知：", await page.locator(".notice").textContent());
  const toggle = page.locator(".controls .simulation-button");
  await page.locator(".controls select").first().selectOption("Infinity");
  if ((await toggle.textContent())?.includes("继续")) await toggle.click();
  const startTick = Number(await page.locator(".app-root").getAttribute("data-game-tick"));
  await page.waitForTimeout(8000);
  const endTick = Number(await page.locator(".app-root").getAttribute("data-game-tick"));
  if ((await toggle.textContent())?.includes("暂停")) await toggle.click();
  console.log("tick：", startTick, "→", endTick);
  await page.getByRole("navigation", { name: "桌面主导航" }).getByRole("button", { name: "个股", exact: true }).click();
  await page.getByRole("button", { name: /公司资料/ }).first().click();
  await page.waitForTimeout(1500);
  const company = (await page.locator(".terminal-slot-section-company").innerText()).slice(0, 600);
  console.log("公司资料：", company.replace(/\s+/g, " "));
  if (await page.locator(".app-error").count()) throw new Error("页面显示运行错误：" + await page.locator(".app-error").innerText());
  if (!(endTick > startTick)) throw new Error("开启公司系统后行情未推进");
  await page.screenshot({ path: shot });
} finally {
  await browser.close();
}
if (errors.length) { console.error("页面异常：", errors); process.exitCode = 1; }
