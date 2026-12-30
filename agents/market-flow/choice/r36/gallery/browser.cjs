// 桌面与手机同时断网验收。检查 21 笔复核、共用刻度、成交双方与新报日期归属。
const assert = require('node:assert/strict')
const {pathToFileURL} = require('node:url')
const {chromium} = require('@playwright/test')
const {readFileSync} = require('node:fs')
async function test(browser, file, output, width, height, name) {
  const page=await browser.newPage({viewport:{width,height},offline:true})
  page.setDefaultTimeout(10000)
  const errors=[]
  page.on('pageerror', e=>errors.push(String(e)))
  page.on('request',req=>{if(!req.url().startsWith('file:'))errors.push(req.url())})
  await page.goto(pathToFileURL(file).href)
  await page.waitForFunction(()=>document.querySelector('article, [role=alert]'))
  assert.equal(await page.locator('[role=alert]').count(),0)
  const opts=await page.locator('#case option').count()
  assert.ok(opts>=8)
  assert.equal(await page.locator('#reviews tbody tr').count(),21)
  assert.equal(await page.locator("circle.reversal").count(),21)
  await page.click("#toReviews")
  assert.ok(await page.locator("#reviews").evaluate(el=>el.open))
  await page.click("#reviews summary")
  const choices=await page.locator('[data-choice]').evaluateAll(buttons=>buttons.map(x=>x.dataset.choice))
  assert.ok(choices.includes("wait_budget"))
  assert.equal(choices.length,10)
  assert.equal(await page.locator('#market tbody tr').count(),2*(choices.length+2))
  assert.ok(['flip_open','wait_open','wait_adapt','flip_test','t_adapt','combined'].every(k=>choices.includes(k)))
  await page.click('#market summary')
  assert.match(await page.locator('#market').innerText(),/40\.17%\s+6\.99%/)
  assert.match(await page.locator('#market').innerText(),/39\.74%\s+6\.35%/)
  assert.match(await page.locator('#market').innerText(),/43\.59%\s+7\.77%/)
  await page.click('#market summary')
  const cards=page.locator('article')
  assert.equal(await cards.count(),2)
  assert.match(await cards.first().innerText(),/全天无成交/)
  assert.match(await cards.first().innerText(),/197.*197/)
  assert.match(await page.locator('.story').innerText(),/21/)
  assert.ok(await page.isChecked('#depth'))
  await page.click('[data-choice="wait_open"]')
  await page.click("#event")
  assert.match(await cards.last().locator(".change").innerText(),/散户.*撤单|散户.*排队|散户.*等待/)
  await page.click('[data-choice="t_adapt"]')
  await page.click("#event")
  assert.match(await cards.last().locator(".change").innerText(),/做 T.*候选/)
  await page.locator("#tick").fill("4")
  await page.click('[data-choice="flip_open"]')
  await page.screenshot({path:output+'/'+name+'.png',fullPage:true})
  await page.click('#reviews summary')
  assert.match(await page.locator('#reviews tbody tr').first().innerText(),/209.*33,500.*-2,182.*800.*300/)
  await page.locator('#reviews tbody button').last().click()
  assert.match(await page.locator('output').innerText(),/14:55.*251/)
  assert.match(await page.locator('.focus').innerText(),/308.*116/)
  await page.screenshot({path:output+'/review-'+name+'.png',fullPage:true})
  await page.click('#reviews summary')
  let sample=0
  for(let i=0;i<opts;i++){
    await page.selectOption('#case',String(i))
    const selected=await page.locator('[aria-pressed=true]').getAttribute('data-choice')
    const orig=await page.locator('output').innerText()
    if(i===3){
      assert.match(orig,/10:28.*74/)
      assert.match(await cards.last().locator(".jump").innerText(),/32\.27.*28\.67.*-11\.16%/)
      assert.match(await cards.last().locator(".legs").innerText(),/主卖.*28\.67 元 × 600 股.*267 买.*230 卖/)
      assert.match(await cards.last().locator(".change").innerText(),/230 户.*等待/)
      await page.screenshot({path:output+'/jump-'+name+'.png',fullPage:true})
    }
    if(i===5)assert.match(await cards.last().locator(".legs").innerText(),/主卖.*11\.36 元 × 4,600 股.*526 买.*528 卖/)
    await page.click('#next')
    assert.notEqual(await page.locator('output').innerText(),orig)
    await page.click('#prev')
    assert.equal(await page.locator('output').innerText(),orig)
    await page.check('#depth')
    assert.equal(await page.locator('svg path[stroke="#2a69c2"]').count(),2)
    await page.uncheck('#depth')
    assert.equal(await page.locator('svg path[stroke="#2a69c2"]').count(),0)
    if(i===1)await page.screenshot({path:output+'/chart-'+name+'.png',fullPage:true})
    for(const v of choices){
      await page.click('[data-choice="'+v+'"]')
      assert.equal(await page.locator('[aria-pressed=true]').getAttribute('data-choice'),v)
      assert.equal(await page.locator("circle.reversal").count(),i===0&&["wait_open","flip_open"].includes(v)?21:0)
      const labels=await page.locator('.axis').allTextContents()
      assert.equal(labels.length,10)
      assert.ok(labels.every(x=>/^-?\+?\d+\.\d+%$/.test(x)))
      assert.deepEqual(labels.slice(0,5),labels.slice(5))
      assert.equal(new Set(labels).size,5)
      const info=await cards.allTextContents()
      assert.ok(info.every(x=>x.includes('bp')&&x.includes('昨收')&&x.includes('无量')&&x.includes('散户')))
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    }
    await page.click('[data-choice="'+selected+'"]')
    for(const [n,label] of [[0,'09:25'],[1,'09:30'],[120,'11:29'],[121,'13:00'],[237,'14:56'],[238,'15:00']]){
      await page.locator('#tick').fill(String(n))
      assert.ok((await page.locator('output').innerText()).startsWith(label))
    }
    for(let t=1;t<=237;t+=7){
      await page.locator('#tick').fill(String(t))
      const detail=await cards.last().locator('.legs').innerText()
      if(detail.includes('股')){
        assert.match(detail,/主[买卖].*\d+\.\d\d 元 × [\d,]+ 股.*\d+ 买.*\d+ 卖/)
        sample++
        break
      }
    }
  }
  assert.ok(sample>=4)
  assert.deepEqual(errors,[])
  await page.close()
  console.log(name,opts,'组，每组',choices.length,'对验证通过')
}
async function main(){
  const file=process.argv[2]+'/index.html'
  assert.ok(readFileSync(file).length<1000000)
  const browser=await chromium.launch({args:['--disable-dev-shm-usage','--disable-gpu']})
  try {
    await Promise.all([[1400,920,'desktop'],[390,844,'mobile']].map(args=>test(browser,file,process.argv[3],...args)))
  } finally {await browser.close()}
}
main().catch(e=>{console.error(e);process.exitCode=1})
