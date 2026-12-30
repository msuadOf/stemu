// 完整图廊验收。复核最终版本标识、离线链接、两个独立基线和四版五日定位及所有股票日的做 T 数据。
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("@playwright/test");
const root = path.resolve(process.argv[2]);
const versions = {bug:["main","可见价风控"], learn:["R25 组合","退出能力学习"]};
const read = name => JSON.parse(fs.readFileSync(path.join(root, name, "focus.json"), "utf8"));
const url = name => pathToFileURL(path.join(root,name,"index.html")).href;
const num = n => n.toLocaleString("en-US");

async function visit(browser, name, start) {
  const page = await browser.newPage({viewport:{width:1680,height:1050}});
  const errors=[];
  page.on("pageerror", error=>errors.push(String(error)));
  await page.goto(start, {timeout:90000});
  async function ready() {
    await page.waitForFunction(()=>["yes","error"].includes(document.body.dataset.ready));
    assert.equal(await page.locator("#error").textContent(),"");
  }
  await ready();
  const expected = read(name);
  for (let i=0;i<5;i++) {
    const day=String(i+21);
    if (i) {
      await page.selectOption("#day",day);
      await ready();
    }
    const state=await page.evaluate(()=>({
      query:["price","seed","code","day"].map(k=>$(k).value),
      names:[...document.querySelectorAll("article h2")].map(v=>v.textContent),
      buys:[...document.querySelectorAll("#buyT span")].map(v=>v.textContent),
      stats:chart.charts.map(r=>[r.qty,r.close]),
    }));
    assert.deepEqual(state.query,["200","2001","000812",day]);
    assert.deepEqual(state.names,versions[name]);
    for (const side of [0,1]) {
      const [accepted, filled, qty, lower, close]=expected[i][side];
      assert.deepEqual(state.stats[side],[qty,close]);
      assert.ok(state.buys[side].includes(num(accepted)+" / "+num(filled)+" 股"));
      assert.ok(state.buys[side].endsWith(num(lower)+" 股"));
    }
  }
  await page.screenshot({path:path.join(root,name,"preview.png")});
  const counts=await page.evaluate(async()=>{
    let total=0;
    for(const price of ["original","200"]){
      const rows=Object.entries(data[price].blocks);
      for(let i=0;i<rows.length;i+=12){
        await Promise.all(rows.slice(i,i+12).map(async([key,block])=>{
          const stream=new Blob([Uint8Array.from(atob(block),s=>s.charCodeAt(0))]).stream()
            .pipeThrough(new DecompressionStream("gzip"));
          const pair=await new Response(stream).json();
          for (const side of [0,1]){
            const [accepted,filled,qty,lower,close]=facts[price+"/"+key][side];
            const r=pair[side];
            if (qty!==r.qty || close!==r.close || r.pts.length!==239 ||
                filled>accepted || filled>qty || lower>qty || Math.min(accepted,filled,lower)<0)
              throw new Error("股票日数量异常 "+price+"/"+key);
            total++;
          }
        }));
      }
    }
    return [total,Object.keys(facts).length];
  });
  assert.deepEqual(counts,[13500,6750]);
  assert.deepEqual(errors,[]);
  assert.equal(await page.locator("header a").getAttribute("href"),"../index.html");
  console.log(name,counts,"逐日做 T、分时、版本与五日联动核对通过");
  await page.close();
}

async function home(browser) {
  const page = await browser.newPage({viewport:{width:1450,height:1000}});
  await page.goto(url(""));
  const links=await page.locator("tbody a").evaluateAll(list=>list.map(a=>a.href));
  assert.equal(links.length,20);
  const starts={};
  for (const [i,name] of Object.values(versions).flat().entries()) {
    const target=i<2?"bug":"learn";
    const side=i%2;
    assert.ok((await page.locator("tbody th").nth(i).textContent()).startsWith(name));
    const days=read(target);
    for (let j=0;j<5;j++) {
      const link=links[i*5+j];
      assert.equal(link,url(target)+"?price=200&seed=2001&code=000812&day="+(21+j));
      if (side && !j) starts[target]=link;
      const cell=page.locator("tbody a").nth(i*5+j);
      const [accepted,filled,qty,lower,close]=days[j][side];
      assert.equal(await cell.locator("strong").textContent(),(close/100).toFixed(2));
      assert.equal((await cell.locator("svg circle").count())>0,qty>0);
      assert.equal((await cell.locator("svg circle.t0").count())>0,filled>0);
      assert.deepEqual((await cell.locator("small").allTextContents()).map(s=>s.split("　")[1]),[accepted,filled,qty].map(num));
      assert.deepEqual(await cell.locator("i").allTextContents(),lower?["触跌"]:qty?[]:["无成交"]);
    }
  }
  const history=page.locator("#history button");
  assert.equal(await history.count(),80);
  const proof=await page.locator("#risk article strong").allTextContents();
  assert.deepEqual(proof,["23.06 元","20.80 元","9.33%","1,100 股 · 20.79 元"]);
  assert.equal(await page.locator("#replay").textContent(),
    "本轮两次独立回放同日同拍前也均无成交。main 昨收 45.80 元，卖一 45.06 元。可见价风控 昨收 20.85 元，卖一 18.80 元。两条市场路径已经分化。");
  const ledger=JSON.parse(fs.readFileSync(path.join(root,"history.json"),"utf8"));
  for(const [i,cell] of (await history.all()).entries()){
    const d=i%20+21, arm=Math.floor(i/20);
    const rec=ledger[arm][d-1];
    assert.equal(await cell.textContent(),(rec.close/100).toFixed(2));
    assert.equal(await cell.getAttribute("data-day"),String(d));
    const label=await cell.getAttribute("aria-label");
    assert.ok(label.startsWith(Object.values(versions).flat()[arm]+"　第 "+d+" 日"));
    assert.ok(label.includes(rec.qty?"本股成交 "+num(rec.qty)+" 股":"全天无成交"));
    assert.equal(await cell.evaluate(el=>el.classList.contains("idle")),rec.qty===0);
    assert.equal(await cell.evaluate(el=>el.classList.contains("touch")),Boolean(rec.touch));
    assert.ok(label.includes("全部机构 "+num(rec.total)+"　512 户 "+num(rec.T)));
    assert.ok(label.includes(num(rec.bought)+" / "+num(rec.sold)+"　收盘持仓 "+num(rec.held)+" 股"));
  }
  for (const i of [0,10,19,20,30,39,40,50,59,60,70,79]) {
    const cell=history.nth(i);
    await cell.click();
    assert.equal(await cell.getAttribute("data-day"),String(21+i%20));
    assert.equal(await cell.getAttribute("aria-pressed"),"true");
    assert.equal(await page.locator("#detail").textContent(), await cell.getAttribute("aria-label"));
  }
  await page.screenshot({path:path.join(root,"overview.png"),fullPage:true});
  await page.setViewportSize({width:410,height:900});
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.screenshot({path:path.join(root,"narrow.png"),fullPage:true});
  await page.close();
  return starts;
}

(async()=>{
  const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]});
  try {
    const name=process.argv[3];
    const starts=name?{[name]:url(name)+"?price=200&seed=2001&code=000812&day=21"}:await home(browser);
    if (name==="home") { await home(browser); return; }
    console.log("Chromium 并发页数",Object.keys(starts).length,"每页 12 路解压");
    await Promise.all(Object.entries(starts).map(([key,address])=>visit(browser,key,address)));
  } finally {
    await browser.close();
  }
})();
