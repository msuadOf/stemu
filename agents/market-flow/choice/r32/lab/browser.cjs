// 用本地 Chromium 并行检查宽窄布局和逐拍数据。页面应完全离线可读。
const {chromium}=require("@playwright/test")
const {pathToFileURL}=require("node:url")
const assert=require("node:assert/strict")
async function verify(browser,folder,width,height,label) {
  const page=await browser.newPage({viewport:{width,height}})
  const errors=[]
  page.on("pageerror",e=>errors.push(String(e)))
  page.on("request",r=>{if (!r.url().startsWith("file:")) errors.push(r.url())})
  await page.goto(pathToFileURL(folder+"/index.html").href)
  assert.equal(await page.locator("option").count(),9)
  for(let i=0;i<9;i++) {
    await page.selectOption("select",String(i))
    assert.equal(await page.locator("svg").count(),2)
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
    const initial=await page.locator("output").innerText()
    if(i===4) {
      assert.match(initial,/14:35.*231/)
      assert.match(await page.locator(".legs").nth(1).innerText(),/游资 528 卖 4,600/)
      assert.match(await page.locator(".legs").first().innerText(),/无成交/)
      await page.screenshot({path:folder+"/"+label+".png",fullPage:true})
    }
    if(i===6) assert.match(await page.locator("article .meta").last().innerText(),/成交 0 股/)
    const prints=await page.locator(".legs").last().innerText()
    if(i===3) assert.match(prints,/523 卖 2,400 股 × 289.01 元（对手 522）/)
    if(i===7) assert.match(prints,/335 买 300 股 × 25.42.*335 买 2,000 股 × 25.42.*450 卖 1,200 股 × 25.16/s)
    if(i===8) assert.match(prints,/510 卖 300 股 × 203.04 元（对手 2）/)
    await page.click("#next")
    assert.notEqual(await page.locator("output").innerText(),initial)
    await page.click("#prev")
    assert.equal(await page.locator("output").innerText(),initial)
    for(const [n,t] of [[0,"09:25"],[1,"09:30"],[120,"11:29"],[121,"13:00"],[237,"14:56"],[238,"15:00"]]){
      await page.locator("input").fill(String(n))
      assert.ok((await page.locator("output").innerText()).startsWith(t))
    }
  }
  assert.deepEqual(errors,[])
  await page.close()
  console.log(label,"九对通过")
}
async function main(){
  const browser=await chromium.launch({args:["--disable-dev-shm-usage","--disable-gpu"]})
  try {
    await Promise.all([verify(browser,process.argv[2],1380,880,"desktop"),verify(browser,process.argv[2],390,840,"mobile")])
  }finally {await browser.close()}
}
main().catch(e=>{console.error(e);process.exitCode=1})
