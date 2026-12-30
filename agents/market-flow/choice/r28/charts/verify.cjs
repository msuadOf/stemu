// 核对 R28 四版库存与缺档面板，以及两套矩阵解压后的每个股票日。
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("@playwright/test");
const root = path.resolve(process.argv[2]);
const url = (name) => pathToFileURL(path.join(root,name,"index.html")).href;
const versions = {
  history:["R26 · 当前持仓","R27 · 开局持仓"],
  a:["R27 · 开局持仓","A · 持仓取小"],
  b:["A · 持仓取小","B · 做 T 风险预算"]
};
const num = n => n.toLocaleString("en-US");
const read = name => JSON.parse(fs.readFileSync(path.join(root,name,"focus.json"),"utf8"));

async function home(browser) {
  const page = await browser.newPage({viewport:{width:1450,height:1060}});
  const errors = [];
  page.on("pageerror", e=>errors.push(String(e)));
  await page.goto(url(""));
  const links = await page.locator("nav a").evaluateAll(els=>els.map(el=>el.href));
  assert.deepEqual(links,[url("a"),url("b")]);
  const starts={};
  assert.equal(await page.locator("summary").count(),1);
  await page.locator("summary").click();
  assert.deepEqual(await page.evaluate(()=>[arms.current.total,arms.opening.total].map(r=>[r.missing_bid,r.touch,r.no_trade])),
    [[1735,1,2],[5468,10,7]]);
  const table=page.locator("#matrix tbody tr");
  assert.equal(await table.count(),8);
  for (const [i,arm] of (await page.evaluate(()=>matrix)).entries()) {
    const line=table.nth(i);
    const side=i%2;
    assert.equal(await line.locator("th").textContent(),versions[i<4?"a":"b"][side]);
    const obs=await line.locator("td").allTextContents();
    assert.deepEqual(obs,[(i%4)<2?"原价":"200 元",num(arm.two),num(arm.missing_bid),
      num(arm.bid60),num(arm.frozen60),num(arm.touch),num(arm.no_trade),
      num(arm.next_sold),arm.sold_pct.toFixed(2)+"%",num(arm.unsold),arm.open_bp===null?"—":arm.open_bp.toFixed(2),arm.total_bp.toFixed(2)]);
  }
  await page.locator("summary").click();
  for (const [key,labels] of Object.entries(versions)) {
    await page.locator('[data-pair="'+key+'"]').click();
    assert.deepEqual(await page.locator("#overview tbody th").allTextContents(),labels);
    await page.evaluate(()=>{
      const rows=[...document.querySelectorAll("#stocks tbody tr")];
      if(rows.length!==10) throw new Error("五股窗口缺行");
      for(const [i,arm] of data[group].entries()){
        const total={missing_bid:0,touch:0,no_trade:0,two:0};
        const codes=Object.keys(arm.stocks).sort();
        for(const [j,code] of codes.entries()){
          const row=rows[j*2+i], days=arm.stocks[code];
          const cells=row.querySelectorAll(".cell");
          if(days.length!==25 || cells.length!==25 || !row.querySelector("th").textContent.includes(code))
            throw new Error("五股日期或代码不符 "+code);
          const sum=k=>days.reduce((a,r)=>a+r[k],0);
          const values=[...row.querySelectorAll("td")].slice(0,3).map(td=>td.textContent);
          if(values.join("/")!==["missing_bid","touch","no_trade"].map(k=>num(sum(k))).join("/"))
            throw new Error("单股加总不符 "+code);
          for(const [d,r] of days.entries()){
            const cell=cells[d], link=cell.querySelector("a");
            if(cell.textContent!==String(r.missing_bid||"·") ||
               cell.classList.contains("touch")!==Boolean(r.touch) ||
               cell.classList.contains("empty")!==Boolean(r.no_trade) ||
               (group==="history" ? link!==null :
               link?.getAttribute("href")!==group+"/index.html?price=200&seed=2001&code="+code+"&day="+(d+1)))
              throw new Error("热图缺档、触跌、零成交或跳转不符 "+code+" "+(d+1));
          }
          for(const k in total) total[k]+=sum(k);
        }
        const totals=[...document.querySelectorAll("#totals span")[i].querySelectorAll("b")].map(b=>b.textContent);
        if(totals.join("/")!==[num(total.missing_bid),total.touch,total.no_trade].join("/") ||
           Object.keys(total).some(k=>total[k]!==arm.total[k])) throw new Error("五股加总不符");
      }
    });
    const sums = await page.evaluate(()=>data[group].map(({rows})=>{
      if(rows.length!==40) throw new Error("长局日期不全");
      const total = (field,part=rows) => part.reduce((a,r)=>a+r[field],0);
      const batch = rows.slice(25,39);
      for (const r of rows) {
        if (r.points.length!==239 || r.points[0][0]!==10 || r.points[238][0]!==255 ||
            r.points.slice(1,238).some((p,i)=>p[0]!==16+i) ||
            total(2,r.points)!==r.qty || total(5,r.points)!==r.my_t ||
            r.points.slice(1,238).filter(p=>p[3]===null).length!==r.missing)
          throw new Error("分时时点、成交、做 T 或缺买一不同");
      }
      return {bought:total("bought",batch), bought_all:total("bought_all",batch),
        next_sold:total("next_sold",batch), end_pnl:total("end_pnl",batch),
        held:rows[39].held, close:rows[39].close, missing:total("missing"),
        touch:total("touch"), zero:rows.filter(r=>!r.qty).length};
    }));
    assert.deepEqual(await page.evaluate(()=>data[group].map(x=>x.agg)),sums);
    for(let i=0;i<2;i++){
      const s=sums[i];
      assert.deepEqual(await page.locator("#overview tbody tr").nth(i).locator("td").allTextContents(),
        [num(s.bought),s.bought_all?(s.bought/s.bought_all*100).toFixed(2)+"%":"—",
         num(s.next_sold),num(s.held),(s.end_pnl/1e6).toFixed(2),num(s.missing),String(s.touch),String(s.zero),
         (s.close/100).toFixed(2)]);
    }
    for (const day of [1,21,25,26,31,39,40]) {
      await page.locator("#day").fill(String(day));
      const state=await page.evaluate(()=>data[group].map((x,side)=>{
        const box=document.querySelectorAll(".panel")[side];
        const r=x.rows[day-1];
        return {label:box.querySelector("h3").textContent,ledger:box.querySelector(".ledger").textContent,
          counts:["circle.hit","circle.trade","rect.gap",".lower"].map(s=>box.querySelectorAll(s).length),
          held:r.held,need:[r.points.filter(p=>p[5]).length,r.points.filter(p=>p[2]).length,r.missing,r.touch]};
      }));
      for(const [side,r] of state.entries()) {
        assert.equal(r.label,labels[side]);
        assert.ok(r.ledger.includes(num(r.held)));
        assert.deepEqual(r.counts,r.need);
      }
      if (["a","b"].includes(key) && day<=25) {
        const a=await page.locator("#jump").evaluate(el=>el.href);
        assert.equal(a,url(key)+"?price=200&seed=2001&code=000812&day="+day);
        if(day===21) starts[key]=a;
      } else assert.equal(await page.locator("#jump").isVisible(),false);
    }
  }
  await page.locator('[data-pair="a"]').click();
  await page.locator("#day").fill("31");
  await page.locator("#minute").fill("150");
  assert.ok((await page.locator(".readout").first().textContent()).includes("165"));
  await page.screenshot({path:path.join(root,"overview.png"),fullPage:true});
  await page.setViewportSize({width:410,height:900});
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.screenshot({path:path.join(root,"narrow.png"),fullPage:true});
  assert.deepEqual(errors,[]);
  await page.close();
  console.log("四版共 160 个交易日的库存、退出与缺档逐拍复核通过");
  return starts;
}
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

(async()=>{
  const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]});
  try {
    const starts=await home(browser);
    if (process.argv[3]==="home") return;
    console.log("两份分时并发，每页 12 路解压");
    await Promise.all(Object.entries(starts).map(([key,address])=>visit(browser,key,address)));
  } finally {
    await browser.close();
  }
})();
