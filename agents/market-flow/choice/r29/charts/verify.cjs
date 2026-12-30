// 用 Chromium 检查离线热图、分时跳转与全部逐日解包结果。
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { chromium } = require("@playwright/test");
const root = path.resolve(process.argv[2]);
const url = (name) => pathToFileURL(path.join(root,name,"index.html")).href;
const label=fs.readFileSync(path.join(root,"trial/label.txt"),"utf8");
const versions = {trial:["main",label]};
const num = n => n.toLocaleString("en-US");
const read = name => JSON.parse(fs.readFileSync(path.join(root,name,"focus.json"),"utf8"));

async function home(browser) {
  const page=await browser.newPage({viewport:{width:1450,height:1000}});
  const errors=[];
  page.on("pageerror",e=>errors.push(String(e)));
  await page.goto(url(""));
  assert.deepEqual(await page.evaluate(()=>names),versions.trial);
  assert.equal(await page.locator("#seed option").count(),27);
  assert.equal(await page.locator("#matrix tbody tr").count(),6);
  assert.equal(await page.locator("#grid .cell").count(),250);
  await page.evaluate(()=>{
    const equal=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
    for(const p of ["original","200"]) {
      $("price").value=p;
      for(const s of seeds){
        $("seed").value=String(s);render();
        const rows=[...$("matrix").tBodies[0].rows];
        const groups=[...prices.original,...prices["200"],...pair()];
        groups.forEach(({summary:r},i)=>{
          const expected=[names[i%2],priceName(i<2?"original":i<4?"200":p),i<4?"全部":String(s),num(r.two),r.cv===null?"—":r.cv.toFixed(4),...[r.missing_bid,r.both_missing,r.bid60,r.frozen60,r.touch,r.no_trade].map(num)];
          if(!equal([...rows[i].cells].map(c=>c.textContent),expected)) throw new Error("汇总矩阵异常 "+s);
        });
        const grid=[...$("grid").tBodies[0].rows];
        codes.forEach((c,index)=>pair().forEach(({stocks},side)=>{
          const row=grid[2*index+side];
          const sum=field=>num(stocks[c].reduce((a,r)=>a+r[field],0));
          if(!equal([...row.cells].slice(0,4).map(td=>td.textContent),[c+" · "+names[side],sum("missing_bid"),sum("frozen60"),sum("no_trade")])) throw new Error("股票合计异常 "+c);
          stocks[c].forEach((r,d)=>{
            const td=row.cells[4+d], button=td.firstElementChild;
            const t=[...r.timeline];
            if(t.length!==237 || t.some(v=>!(v in states)) || t.filter(v=>"EGQB".includes(v)).length!==r.missing_bid ||
              t.filter(v=>"TB".includes(v)).length!==r.two || td.textContent!==String(r.missing_bid||"·") ||
              td.classList.contains("freeze")!==Boolean(r.frozen60) || td.classList.contains("touch")!==Boolean(r.touch) ||
              td.classList.contains("empty")!==Boolean(r.no_trade) || button.dataset.code!==c || Number(button.dataset.day)!==d+1)
              throw new Error("热图逐日不符 "+[p,s,c,d]);
          });
        }));
      }
    }
  });
  await page.locator("#stress").click();
  assert.ok(await page.evaluate(()=>document.querySelector("#grid").scrollWidth<=document.querySelector("#grid").parentNode.clientWidth+1),"宽屏应显示全部 25 日");
  for(const m of ["two","both_missing","missing_bid"]){
    await page.selectOption("#metric",m);
    assert.equal(await page.evaluate(()=>[...document.querySelectorAll("#grid .cell button")].every((b,k)=>b.textContent===String(pair()[Math.floor(k/25)%2].stocks[b.dataset.code][Number(b.dataset.day)-1][$("metric").value]||"·"))),true);
  }
  for(const [k,t] of [[0,"09:30"],[119,"11:29"],[120,"13:00"],[236,"14:56"]]){
    await page.locator("#cursor").fill(String(k));
    assert.ok((await page.locator("#readout").textContent()).startsWith(t));
    assert.deepEqual(await page.locator(".pointer").evaluateAll(els=>els.map(el=>+el.getAttribute("x"))),[k,k]);
  }
  await page.locator("#cursor").fill("113");
  await page.screenshot({path:path.join(root,"overview.png"),fullPage:true});
  await page.locator("#showStress").click();
  assert.ok(await page.locator("#stressPanel").isVisible());
  assert.equal(await page.locator("#matrixPanel").isVisible(),false);
  assert.equal(await page.locator("#breakdown tbody tr").count(),10);
  assert.equal(await page.locator("#styles thead th").count(),7);
  assert.deepEqual(await page.evaluate(()=>{
    const parse=td=>Number(td.textContent.replaceAll(",",""));
    const rows=id=>[...document.querySelectorAll("#"+id+" tbody tr")];
    const check=(id,start)=>rows(id).reduce((total,tr)=>{
      const sum=[...tr.cells].slice(start).map(parse).reduce((a,b)=>a+b,0);
      if(sum!==parse(tr.cells[1])) throw new Error("归因分项不符");
      return total+sum;
    },0);
    return [check("breakdown",3),check("styles",2)];
  }),[5914,147850]);
  await page.locator("#edges").click();
  for (const [i,t] of [272,526,527].entries()){
    if(i) await page.locator("#next").click();
    assert.ok((await page.locator("#when").textContent()).includes("第 "+t+" 拍"));
    assert.ok((await page.locator("#when").textContent()).includes("600101"));
    assert.ok((await page.locator("#accountFacts").textContent()).includes("未暂停的折价机会 1 户"));
    assert.equal(await page.locator("#distribution b").evaluateAll(els=>els.reduce((a,b)=>a+parseInt(b.textContent),0)),25);
  }
  assert.ok(await page.locator("#next").isDisabled());
  await page.locator("#prior").click();
  await page.screenshot({path:path.join(root,"pressure.png"),fullPage:true});
  await page.selectOption("#category","risk");
  assert.ok((await page.locator("#hits").textContent()).includes("659"));
  await page.selectOption("#stock","3");
  assert.equal(await page.locator("#sample").isVisible(),false);
  await page.locator("#reset").click();
  assert.equal(await page.locator("#position").getAttribute("max"),"5913");
  await page.setViewportSize({width:410,height:900});
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.locator("#showMatrix").click();
  await page.setViewportSize({width:410,height:900});
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  await page.screenshot({path:path.join(root,"narrow.png"),fullPage:true});
  await page.locator('button[data-code="000812"][data-day="21"]').first().click();
  const start=await page.locator("#jump").evaluate(el=>el.href);
  assert.equal(start,url("trial")+"?price=200&seed=2001&code=000812&day=21");
  assert.equal(await page.locator(".cell.picked").count(),2);
  assert.deepEqual(errors,[]);
  await page.close();
  console.log("总览 108 局、13,500 个股票日的盘口和活跃度核对通过");
  return start;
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
    const start=await home(browser);
    if (process.argv[3]!=="home") await visit(browser,"trial",start);
  } finally {
    await browser.close();
  }
})();
