// 完整图廊验收。并发打开两个价格组，逐单复算同步杀跌，核对所有内嵌分时与 daily.csv。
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
  url.search = "?price="+price+"&seed=2001&code=000812&day=21";
  await page.goto(url.href, {timeout: 90000});
  async function ready() {
    await page.waitForFunction(() => ["yes","error"].includes(document.body.dataset.ready));
    assert.equal(await page.locator("#error").textContent(), "");
    assert.equal(await page.locator("main article").count(), 2);
    assert.match(await page.locator("#info").textContent(), /R24 候选相对R22 统一/);
  }
  await ready();
  await page.selectOption("#range","pulse");
  assert.equal(await page.locator("#slider").getAttribute("max"), "23");
  await page.selectOption("#axis","zoom");
  await page.click("#next");
  await ready();
  const totals=[];
  for (const id of [0,1]) {
    await page.selectOption("#syncEdition",String(id));
    totals[id]=(await page.locator("#syncEvent option").count())-1;
    if (!totals[id]) continue;
    const [value]=await page.selectOption("#syncEvent",{index:1});
    await ready();
    const [seed,day,code,t]=value.split("/");
    const pick=await page.evaluate(()=>[
      $("seed").value,$("day").value,$("code").value,String(windowTicks[Number($("slider").value)])
    ]);
    assert.deepEqual(pick,[seed,day,code,t]);
    assert.match(await page.locator("#syncDetails").textContent(),/追卖/);
    assert.equal(await page.locator("#range").inputValue(),"sync");
    const hits=page.locator("#orders section").nth(id).locator("tr.chase");
    assert.ok(await hits.count()>=2);
    assert.equal(await page.locator("#sort").inputValue(),"sync");
    const top=page.locator("#orders section").nth(id).locator("tbody tr").first();
    assert.equal(await top.getAttribute("class"),"chase");
    assert.equal(await top.locator("button").first().getAttribute("data-time"),t);
    await top.locator("button").first().click();
    assert.equal(await page.locator("#lock").textContent(),"解除锁定");
  }
  await page.screenshot({path:path.join(root,price+".png"),fullPage:true});
  const csv=fs.readFileSync(path.join(root,"daily.csv"),"utf8").trim().split("\n");
  const cols=csv.shift().split(",");
  const expected=csv.filter(line=>line.startsWith(price+",")).map(line=>line.split(","));
  const actual=await page.evaluate(async ({price,cols})=>{
    // 主动方向取真实成交腿，五分钟窗口不跨午休。只累计低于前一分钟末价的股数。
    function recompute(r){
      const pts=new Map(r.pts.map(p=>[p[0],p]));
      const byTick=new Map();
      for(const [t,owner,side,,fills] of r.orders){
        if(side!=="S"||t<(t<=135?22:142)||!pts.get(t-6)[3]||!pts.get(t-1)[3])continue;
        const ref=pts.get(t-1)[1];
        if(pts.get(t-6)[1]<=ref)continue;
        let down=true;
        for(let j=t-5;j<t;j++)if(pts.get(j)[1]>pts.get(j-1)[1])down=false;
        if(!down)continue;
        const qty=fills.reduce((n,[at,q,p,role])=>n+(at===t&&role==="A"&&p<ref?q:0),0);
        if(qty){
          if(!byTick.has(t))byTick.set(t,[[],0]);
          const entry=byTick.get(t);
          entry[0].push(owner);
          entry[1]+=qty;
        }
      }
      const hits={};
      for(const [t,[owners,q]] of byTick){
        if(owners.length>=2)hits[t]=[owners.sort((a,b)=>a-b),q];
      }
      return hits;
    }
    const entries=Object.entries(data[price].blocks);
    const result=[],count=[0,0];
    for(let i=0;i<entries.length;i+=12){
      const rows=await Promise.all(entries.slice(i,i+12).map(async ([key,block])=>{
        const stream=new Blob([Uint8Array.from(atob(block),s=>s.charCodeAt(0))]).stream()
          .pipeThrough(new DecompressionStream("gzip"));
        const pair=await new Response(stream).json();
        if(pair.length!==2||pair.some(r=>r.pts.length!==239))throw new Error("缺少双侧分时 "+key);
        const [seed,day,code]=key.split("/");
        return pair.map((r,v)=>{
          const hits=recompute(r);
          const expected=sellEvents[price][key]?sellEvents[price][key][v]:{};
          if(JSON.stringify(hits)!==JSON.stringify(expected))throw new Error("逐笔核算失配 "+key+" 版本 "+v);
          count[v]+=Object.keys(hits).length;
          return cols.map(k=>String(({...r,price,seed,day,code,version:v?"memory":"base"})[k]));
        });
      }));
      result.push(...rows.flat());
    }
    return {result,count};
  },{price,cols});
  assert.deepEqual(actual.count,totals);
  assert.equal(actual.result.length,6750);
  assert.equal(expected.length,6750);
  for(let i=0;i<actual.result.length;i++)assert.deepEqual(actual.result[i],expected[i]);
  assert.deepEqual(errors,[]);
  console.log(price,"核对通过",actual.result.length,"同步杀跌",actual.count);
}
(async()=>{
  console.log("两页并发，各 12 路解压，核对逐笔、分时和事件联动");
  const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]});
  try {
    await Promise.all(["original","200"].map(price=>verify(browser,process.argv[2],price)));
  } finally {
    await browser.close();
  }
})();
