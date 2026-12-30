// 两页并行核对所有底层路径，另开一页交互检查六组对照。
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const {fileURLToPath,pathToFileURL}=require("node:url");
const {chromium}=require("@playwright/test");
const folder=path.resolve(process.argv[2]);
const url=pathToFileURL(path.join(folder,"index.html")).href;
const sub=pathToFileURL(path.join(folder,"extra/index.html")).href;

async function open(browser) {
    const page=await browser.newPage({viewport:{width:1450,height:920}});
    const errors=[];
    page.on("pageerror",e=>errors.push(e.message));
    page.on("request",r=>{
        if(!r.url().startsWith("file:")||!fileURLToPath(r.url()).startsWith(folder+path.sep))errors.push(r.url());
    });
    return [page,errors];
}
async function ready(page){
    await page.waitForFunction(()=>["yes","error"].includes(document.body.dataset.ready));
    assert.equal(await page.locator("#error").textContent(),"");
}
async function ui(browser){
    const [p,errors]=await open(browser);
    await p.goto(url);
    await ready(p);
    const link=p.locator('a[href="extra/index.html"]');
    assert.equal(await link.count(),1);
    await link.click();
    await ready(p);
    assert.equal(p.url(),sub);
    assert.equal(await p.locator("#home").evaluate(a=>a.href),url);
    assert.equal(await p.locator("#group option").count(),6);
    assert.equal(await p.locator("#seed option").count(),27);
    assert.equal(await p.locator("#code option").count(),5);
    assert.equal(await p.locator("#day option").count(),25);
    assert.equal(await p.locator("#dots button").count(),25);
    assert.equal(await p.locator("#cards svg").count(),2);
    const totals={"matched-edge":[470400,432400],edge:[0,0],"matched-trend":[470400,0],"matched-permute":[470400,0],"matched-cross":[470400,584100],ask:[0,0]};
    for(const [group,expected] of Object.entries(totals)){
        await p.selectOption("#group",group);
        for(const price of ["200","original"]){
            await p.selectOption("#price",price);
            await ready(p);
            const isScaled=group.startsWith("matched-")&&price==="200";
            const menu=await p.locator("#group option:checked").textContent();
            assert.equal(menu.includes("同尺度"),isScaled);
            const label=await p.locator("#cards h3").allTextContents();
            assert.equal(label[0],isScaled?"估值同尺度":"主线（main）");
            assert.equal(label[1].includes("估值同尺度"),isScaled);
            assert.equal(label[1].includes("R29"),group==="ask");
            assert.equal(await p.locator("#aggregate tbody tr").count(),price==="200"?8:6);
            if(price==="200")assert.deepEqual(await p.evaluate(()=>visible.map(r=>r.day.qty)),expected);
        }
    }
    await p.selectOption("#group","matched-edge");
    await p.selectOption("#price","200");
    await ready(p);
    for (const [index,label] of [[0,"09:25"],[1,"09:30"],[120,"11:29"],[121,"13:00"],[237,"14:56"],[238,"15:00"]]){
        await p.locator("#cursor").fill(String(index));
        assert.equal(await p.locator("#clock").textContent(),label);
    }
    await p.locator("#cursor").fill("142");
    await p.screenshot({path:path.join(folder,"extra/desktop.png"),fullPage:true});
    await p.locator("#dots button").last().click();
    await ready(p);
    assert.equal(await p.locator("#day").inputValue(),"25");
    await p.selectOption("#code","000812");
    await p.selectOption("#seed","2020");
    await ready(p);
    await p.locator("#relative").click();
    await p.locator("#quotes").click();
    assert.ok(await p.locator("#cards svg").first().evaluate(el=>el.textContent.includes("%")));
    const next=await p.locator("#link").evaluate(a=>a.href);
    await p.goto(next);
    await ready(p);
    assert.deepEqual(await p.evaluate(()=>[...["group","price","seed","code","day","cursor"].map(k=>document.getElementById(k).value)]),["matched-edge","200","2020","000812","25","142"]);
    await p.setViewportSize({width:390,height:900});
    assert.ok(await p.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    await p.screenshot({path:path.join(folder,"extra/mobile.png"),fullPage:true});
    await p.goto(sub+"?price=missing");
    await p.waitForFunction(()=>document.body.dataset.ready==="error");
    assert.match(await p.locator("#error").textContent(),/price/);
    assert.deepEqual(errors,[]);
    console.log("原入口、六组双价、两档对照文字、联动、定位、宽窄屏均通过");
    await p.close();
}
async function unpack(browser,slot){
    const [p,errors]=await open(browser);
    await p.goto(sub);
    await ready(p);
    const count=await p.evaluate(async slot=>{
        const must=(condition,why)=>{if(!condition)throw new Error(why)};
        const variants=Object.keys(meta.totals);
        must(variants.length===14,"重复路径未去重");
        let count=0;
        for(const k of variants.filter((_,j)=>j%2===slot)){
            const out=Object.fromEntries(Object.keys(meta.totals[k]).map(f=>[f,0]));
            for(const seed of meta.seeds) {
                const bag=await load(k+"-"+seed);
                const keys=Object.keys(bag);
                must(keys.length===125,k+" 种子不全");
                for(let off=0;off<keys.length;off+=12){
                    await Promise.all(keys.slice(off,off+12).map(async key=>{
                        const [d,block]=bag[key];
                        const ticks=await decode(block);
                        const test=(ok,msg)=>must(ok,[k,seed,key,msg].join("/"));
                        test(ticks.length===239,"时点数");
                        let qty=0,two=0,zero=0,one=0,both=0,missing=0,empty=0,buy=0,sell=0;
                        for(const [i,[t,price,avg,q,b,a,bb,ss]] of ticks.entries()){
                            test(t===(i===0?10:i===238?255:i+15),"时钟");
                            qty+=q;
                            test(q>=0&&Boolean(qty)===(price>0)&&Boolean(qty)===(avg>0),"无量或均价");
                            buy+=bb;sell+=ss;
                            if(i>0&&i<238){
                                test(q>=bb+ss&&(!a||!b||a>b),"盘口");
                                two+=Number(Boolean(bb&&ss));zero+=Number(!q);missing+=Number(!b);empty+=Number(!b&&!a);
                                both+=Number(Boolean(b&&a));one+=Number(b!==null&&a-b===1);
                            }
                        }
                        test((ticks[238][1]===null?d.prev:ticks[238][1])===d.close,"收盘");
                        for(const [f,v] of Object.entries({qty,two,zero,one,both,missing_bid:missing,both_missing:empty,active_buy:buy,active_sell:sell,no_trade:Number(!qty)}))test(d[f]===v,f);
                        for(const f of Object.keys(out))out[f]+=f==="zero101"?Number(key.startsWith("600101/")&&!qty):d[f];
                        count++;
                    }));
                }
            }
            for(const [f,n] of Object.entries(out))must(n===meta.totals[k][f],"全组统计不符 "+k+"/"+f);
        }
        return count;
    },slot);
    assert.equal(count,23625);
    assert.deepEqual(errors,[]);
    await p.close();
    console.log("并行页",slot+1,"完整核对",count,"个股票日");
    return count;
}
(async()=>{
    assert.equal(fs.readdirSync(path.join(folder,"extra/packs")).length,378);
    const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]});
    try{
        const [n,m]=await Promise.all([unpack(browser,0),unpack(browser,1),ui(browser)]);
        assert.equal(n+m,47250);
    } finally{await browser.close()}
})();
