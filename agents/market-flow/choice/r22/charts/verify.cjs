// 使用本机 Playwright 验证生成的离线文件。避免写入源树，截图单独存于缓存。
const { test } = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("@playwright/test");

test("两价格、日线切换、视窗和逐笔联动", { timeout: 10000 }, async () => {
  const out = path.resolve(process.env.GALLERY);
  const browser = await chromium.launch({ headless: true, args: ["--disable-dev-shm-usage", "--disable-gpu"] });
  try {
    const page = await browser.newPage({ viewport: { width: 1750, height: 1200 } });
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const ready = async () => {
      await page.waitForFunction(() => document.body.dataset.ready === "yes" || document.body.dataset.ready === "error");
      assert.equal(await page.locator("#error").textContent(), "");
      assert.equal(await page.locator("main article").count(), 2);
      assert.match(await page.locator("#info").textContent(), /计划主动股数/);
      assert.doesNotMatch(await page.locator("body").innerText(), /undefined|NaN/);
    };
    const url = pathToFileURL(path.join(out, "index.html"));
    url.search = "?price=original&seed=2004&day=1&code=600610";
    await page.goto(url.href);
    await ready();
    assert.match(await page.locator("#summary").textContent(), /600610/);
    await page.screenshot({ path: path.join(out, "original.png"), fullPage: true });
    await page.click("tbody button");
    assert.equal(await page.locator("#lock").textContent(), "解除锁定");
    await page.selectOption("#range", "pulse");
    assert.equal(await page.locator("#slider").getAttribute("max"), "23");
    await page.selectOption("#axis", "zoom");
    await page.click("#next");
    await ready();
    await page.selectOption("#price", "200");
    await ready();
    await page.selectOption("#code", "300260");
    await page.selectOption("#day", "15");
    await ready();
    assert.match(await page.locator("#summary").textContent(), /300260.*第 15 日/);
    await page.screenshot({ path: path.join(out, "200.png"), fullPage: true });
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
});
