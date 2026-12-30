// 全量离线验收。两页并行解压两组共 6750 对数据，逐行对照分时表，另做视窗与逐笔交互。
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("@playwright/test");

async function verify(browser, root, price) {
  const page = await browser.newPage({ viewport: { width: 1700, height: 1100 } });
  const errors = [];
  page.on("pageerror", error => errors.push(String(error)));
  const url = pathToFileURL(path.join(root,"index.html"));
  url.search = price === "original" ? "?price=original&seed=2004&code=600610&day=1" : "?price=200&seed=2001&code=000812&day=21";
  await page.goto(url.href, {timeout: 90000});
  async function ready() {
    await page.waitForFunction(() => ["yes","error"].includes(document.body.dataset.ready));
    assert.equal(await page.locator("#error").textContent(), "");
    assert.equal(await page.locator("main article").count(), 2);
    assert.match(await page.locator("#info").textContent(), /R23 异质相对R22 统一/);
  }
  await ready();
  await page.screenshot({ path: path.join(root, price+".png"), fullPage:true });
  if (price === "original") {
    await page.click("tbody button");
    assert.equal(await page.locator("#lock").textContent(), "解除锁定");
  }
  await page.selectOption("#range","pulse");
  assert.equal(await page.locator("#slider").getAttribute("max"), "23");
  await page.selectOption("#axis","zoom");
  await page.click("#next");
  await ready();
  await page.selectOption("#code","300260");
  await ready();
  await page.selectOption("#day","15");
  await ready();
  assert.match(await page.locator("#summary").textContent(), /300260.*第 15 日/);
  const csv = fs.readFileSync(path.join(root,"daily.csv"),"utf8").trim().split("\n");
  const cols = csv.shift().split(",");
  const expected = csv.filter(line => line.startsWith(price+",")).map(line => line.split(","));
  const actual = await page.evaluate(async ({price,cols}) => {
    const entries = Object.entries(data[price].blocks);
    const result = [];
    for (let i=0;i<entries.length;i+=12) {
      const rows = await Promise.all(entries.slice(i,i+12).map(async ([key,block]) => {
        const stream = new Blob([Uint8Array.from(atob(block),s=>s.charCodeAt(0))]).stream()
          .pipeThrough(new DecompressionStream("gzip"));
        const pair = await new Response(stream).json();
        if (pair.length!==2 || pair.some(r=>r.pts.length!==239)) throw new Error("缺少双侧分时 "+key);
        const [seed,day,code] = key.split("/");
        return pair.map((r,v)=>cols.map(k=>String(({...r,price,seed,day,code,version:v?"memory":"base"})[k])));
      }));
      result.push(...rows.flat());
    }
    return result;
  }, { price,cols });
  assert.equal(actual.length,6750);
  assert.equal(expected.length,6750);
  for (let i=0;i<actual.length;i++) assert.deepEqual(actual[i],expected[i]);
  assert.deepEqual(errors,[]);
  console.log(price, "核对通过", actual.length);
}
(async()=>{
  console.log("完整图廊验收，两个浏览器页面，各 12 路解压");
  const browser=await chromium.launch({ args:["--disable-dev-shm-usage","--disable-gpu"] });
  try {
    await Promise.all(["original","200"].map(price=>verify(browser, process.argv[2],price)));
  } finally {
    await browser.close();
  }
})();
