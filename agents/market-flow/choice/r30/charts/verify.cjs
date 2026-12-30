// 用 Chromium 检验本地文件访问、跨组联动、全部逐拍数据和双版分时。
const assert = require("node:assert/strict");
const path = require("node:path");
const {pathToFileURL,fileURLToPath} = require("node:url");
const {chromium} = require("@playwright/test");
const root = path.resolve(process.argv[2]);
const name = process.argv[3];
const url = section => pathToFileURL(path.join(root,section,"index.html")).href;

function localFiles(page,errors) {
    page.on("request",request=>{
        const file=request.url();
        if(!file.startsWith("file:")||!fileURLToPath(file).startsWith(root+path.sep)) errors.push(file);
    });
}
async function ready(page) {
    await page.waitForFunction(() => ["yes","error"].includes(document.body.dataset.ready));
    assert.equal(await page.locator("#error").textContent(),"");
}
async function home(browser) {
    const page = await browser.newPage({viewport:{width:1460,height:1040}});
    const errors = [];
    page.on("pageerror",e=>errors.push(e.message));
    localFiles(page,errors);
    await page.goto(url("")+"?group="+name);
    await ready(page);
    assert.equal(await page.locator("#group").inputValue(),name);
    assert.equal(await page.locator("#seed option").count(),27);
    assert.equal(await page.locator("#grid .cell button").count(),250);
    assert.equal(await page.locator("#day option").count(),25);
    assert.deepEqual(await page.evaluate(() => [selected(), summary()[0].one, summary()[0].qty,summary()[0].b,summary()[0].s]),[
        {group:name,price:"200",seed:"503",code:"600101",day:"11"},237,0,209,292
    ]);
    assert.equal(await page.evaluate(()=>visible[0].every(([b,a,q,l])=>b===30214&&a===30215&&q===0&&l===null)),true);
    assert.match(await page.locator("#cards article").first().innerText(),/0\.331 bp/);
    for (const [i,clock] of [[0,"09:30"],[119,"11:29"],[120,"13:00"],[236,"14:56"]]) {
        await page.locator("#cursor").fill(String(i));
        assert.equal(await page.locator("#clock").textContent(),clock);
    }
    await page.locator("#cursor").fill("30");
    await page.locator("#single summary").click();
    assert.equal(await page.locator("#oneReview tbody tr").count(),await page.evaluate(()=>Object.values(isolate).reduce((n,r)=>n+r.children.length,0)));
    assert.match(await page.locator("#oneReview").textContent(),/12884909382/);
    assert.match(await page.locator("#oneReview").textContent(),/09:34/);
    assert.match(await page.locator("#singleResult").textContent(),/285,607/);
    assert.match(await page.locator("#singleResult").textContent(),/287,507/);
    assert.match(await page.locator("#singleResult").textContent(),/双向 0 分钟/);
    assert.equal(await page.locator("#replays tbody tr").count(),9);
    assert.match(await page.locator("#replayNote").textContent(),/原价 4 个零成交日中没有符合条件的委托/);
    assert.match(await page.locator("#replayNote").textContent(),/200 元档 42 个零成交日中有 9 个符合条件/);
    assert.deepEqual(await page.evaluate(()=>replays["200"].trials.map(r=>Number(r.two))),Array(9).fill(0));
    assert.deepEqual(await page.locator("#oneReview tbody tr").nth(2).locator("td").allTextContents(),
        ["单次复核","09:35","12884909397","卖","302.14","302.14 / 302.15","1,700","1,700 / 0 / 0","09:35","全部成交","0"]);
    assert.equal(await page.locator("#minuteLink").evaluate(el=>el.search),"?group="+name+"&price=200&seed=503&code=600101&day=11&tick=46");
    await page.screenshot({path:path.join(root,name,"book.png"),fullPage:true});
    await page.locator("#replays button").first().click();
    await ready(page);
    assert.deepEqual(await page.evaluate(()=>[selected().seed,selected().day,$("clock").textContent,summary()[0].qty]),["7","10","09:41",0]);
    await page.locator("#highCase").click();
    await ready(page);
    await page.locator("#original").click();
    await ready(page);
    assert.equal(await page.evaluate(()=>summary()[0].qty>0),true);
    assert.equal(await page.locator("#single").isVisible(),false);
    await page.locator("#lowCase").click();
    await ready(page);
    assert.deepEqual(await page.evaluate(()=>[selected(),summary()[0].both,summary()[0].one,summary()[0].qty]),[
        {group:name,price:"original",seed:"2001",code:"600101",day:"24"},236,216,0
    ]);
    await page.locator("#highCase").click();
    await ready(page);
    assert.equal(await page.locator("#evidence").isVisible(),true);
    assert.equal(await page.locator("#orders tbody tr").count(),501);
    assert.deepEqual(await page.evaluate(()=>tapeCounts().map(r=>r.slice(0,3))[0]),[501,498,0]);
    await page.selectOption("#filterOrder","touch");
    assert.equal(await page.locator("#orders tbody tr").count(),0);
    await page.selectOption("#filterOrder","gap");
    assert.equal(await page.locator("#orders tbody tr").count(),498);
    await page.selectOption("#filterOrder","all");
    assert.equal(await page.locator("#orders tbody tr").count(),515);
    await page.selectOption("#filterOrder","continuous");
    await page.selectOption("#filterSide","Buy");
    assert.equal(await page.locator("#orders tbody tr").count(),209);
    await page.selectOption("#filterSide","both");
    await page.selectOption("#filterGroup",name);
    assert.equal(await page.locator("#orders tbody tr").count(),await page.evaluate(()=>summary()[1].b+summary()[1].s));
    await page.locator("#orders tbody button").first().click();
    assert.equal(await page.locator("#cursor").inputValue(),await page.locator("#orders tbody button").first().getAttribute("data-index"));
    await page.selectOption("#filterGroup","main");
    const link = await page.locator("#detail").evaluate(a=>a.href);
    assert.equal(link,url(name)+"?price=200&seed=503&code=600101&day=11");
    assert.equal(await page.locator("#peaks tbody tr").count(),2);
    for (const price of ["original","high"]) {
        await page.locator("#"+price).click();
        await ready(page);
        for (const index of [0,1,2,3,4,5]){
            await page.locator("#peaks tbody button").nth(index).click();
            await ready(page);
            const ok=await page.evaluate(i=>{
                const hit=peakList()[i],{code,day,seed}=selected();
                return hit.code===code && hit.seed===seed && +day===hit.day &&
                        +$("cursor").value===hit.last_tick-16 && $("caseNote").textContent.includes(hit.first_order);
            },index);
            assert.ok(ok,"极端日和成交时点相符");
        }
    }
    await page.locator("#highCase").click();
    await ready(page);
    await page.setViewportSize({width:390,height:920});
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    await page.screenshot({path:path.join(root,name,"narrow.png"),fullPage:true});
    await page.locator('button[data-code="000812"][data-day="21"]').first().click();
    await ready(page);
    assert.equal(await page.locator("#grid .picked").count(),2);
    assert.equal(await page.locator("#evidence").isVisible(),false);
    assert.deepEqual(await page.evaluate(()=>[selected().code,selected().day]),["000812","21"]);
    await page.setViewportSize({width:1460,height:1040});
    await page.goto(url("")+"?group="+name+"&price=original&seed=2001&code=600101&day=24&tick=136");
    await ready(page);
    assert.deepEqual(await page.evaluate(()=>[selected().seed,selected().day,$("clock").textContent]),["2001","24","13:00"]);
    const verified = await page.evaluate(async () => {
        let count=0;
        const check = (ok,msg)=>{if(!ok) throw new Error("逐拍核验失败 "+msg)};
        for(const price of ["original","200"]) {
            const sideKeys=["main",selected().group];
            for(const seed of seeds) {
                $("seed").value=seed;
                $("price").value=price;
                matrix();
                check(document.querySelectorAll("#grid .cell button").length===250,"股票日数量");
                const pairs=await Promise.all(sideKeys.map(side=>loadPack(selected().group,side,price,seed)));
                for(const [i,side] of sideKeys.entries()) {
                    const keys=Object.keys(pairs[i]);
                    check(keys.length===125,"种子 "+seed);
                    const summary=books[price][side].sample[seed];
                    for(let j=0;j<keys.length;j+=12) {
                        await Promise.all(keys.slice(j,j+12).map(async key=>{
                            const [code,d]=key.split("/");
                            const ticks=await decode(pairs[i][key]);
                            const day=summary.stocks[code][d-1];
                            const tally=(pred)=>ticks.filter(pred).length;
                            const total=(n)=>ticks.reduce((a,r)=>a+r[n],0);
                            check(ticks.length===237&&ticks.every(r=>r.length===12),"时间轴 "+key);
                            check(total(6)===day.b&&total(7)===day.s&&total(10)===day.tb&&total(11)===day.ts,"申报 "+key);
                            check(tally(([b,a])=>b&&a)===day.both&&tally(([b,a])=>b&&a-b===1)===day.one,"双边 "+key);
                            check(tally(([b])=>!b)===day.missing_bid&&tally(([b,a])=>!b&&!a)===day.both_missing,"缺买 "+key);
                            check(tally(r=>r[4]&&r[5])===day.two&&total(2)<=day.qty,"实成 "+key);
                            if(code==="600101" && ((seed===503 && +d===11) || (seed===2001 && +d===24))) {
                                const tape=tapes[price+"/"+side+"/"+seed+"/"+d];
                                const orders=Array.from({length:237},()=>Array(7).fill(0));
                                for(const r of tape) {
                                    if(r.phase!=="Continuous")continue;
                                    const row=orders[r.tick-16],offset=Number(r.side==="Sell");
                                    row[offset]++;row[2+offset]+=r.qty;
                                    if(r.source==="T")row[4+offset]++;
                                    row[6]+=r.aggressive;
                                }
                                for(const [i,tick] of ticks.entries()){
                                    const observed=[...tick.slice(6),tick[2]];
                                    check(observed.every((num,index)=>num===orders[i][index]),"典型日逐笔申报和实成 "+[price,side,seed,key,i]);
                                }
                            }
                            count++;
                        }));
                    }
                }
            }
        }
        return count;
    });
    assert.equal(verified,13500);
    assert.deepEqual(errors,[]);

    console.log(name,"离线 108 局逐笔与全部",verified,"个股票日复核通过");
    await page.close();

}

async function detail(browser) {
    const page=await browser.newPage({viewport:{width:1520,height:1020}});
    const errors=[];
    page.on("pageerror",e=>errors.push(e.message));
    localFiles(page,errors);
    await page.goto(url(name)+"?price=200&seed=503&code=600101&day=11",{timeout:90000});
    await ready(page);
    assert.deepEqual(await page.evaluate(()=>[...document.querySelectorAll("article h2")].map(h=>h.textContent)),["main",require("node:fs").readFileSync(path.join(root,name,"label.txt"),"utf8")]);
    assert.equal(await page.evaluate(()=>chart.charts[0].qty),0);
    await page.screenshot({path:path.join(root,name,"detail.png")});
    const count=await page.evaluate(async()=>{
        let n=0;
        for(const price of ["original","200"]) {
            const entries=Object.entries(data[price].blocks);
            for(let i=0;i<entries.length;i+=12) {
                await Promise.all(entries.slice(i,i+12).map(async ([key,block])=>{
                    const raw=Uint8Array.from(atob(block),s=>s.charCodeAt(0));
                    const pair=await new Response(new Blob([raw]).stream().pipeThrough(new DecompressionStream("gzip"))).json();
                    for(const j of [0,1]) {
                        const [submitted,filled,qty,lower,close]=facts[price+"/"+key][j];
                        const r=pair[j];
                        if(r.qty!==qty||close!==r.close||r.pts.length!==239||filled>submitted||filled>qty||lower>qty) throw new Error("详细分时数量异常 "+key);
                        n++;
                    }
                }));
            }
        }
        return n;
    });
    assert.equal(count,13500);
    assert.deepEqual(errors,[]);
    console.log(name,"双版详细分时 6,750 对股票日解包通过");
    await page.close();
}
(async()=>{
    const fs=require("node:fs");
    const guide=fs.readFileSync(path.join(root,name,"daily.csv"),"utf8").trimEnd().split("\n");
    assert.ok(guide.shift().includes(",submitted,"));
    assert.equal(guide.length,13500);
    for(const [i,row] of guide.entries()) assert.equal(row.split(",")[4],i%2?name:"main");
    const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]});
    try {
        const tasks=[home(browser)];
        if(process.argv[4]!=="home") tasks.push(detail(browser));
        await Promise.all(tasks);
    } finally {await browser.close()}
})();
