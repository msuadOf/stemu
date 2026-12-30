// 同时用桌面和手机布局读取最终静态文件，校验联动、时钟、百分比坐标和逐笔身份。
const assert=require('node:assert/strict')
const {pathToFileURL}=require('node:url')
const {chromium}=require('@playwright/test')
async function inspect(browser,folder,width,height,name){
  const page=await browser.newPage({viewport:{width,height},offline:true})
  const errors=[]
  page.on('pageerror',e=>errors.push(String(e)))
  page.on('request',r=>{if(!r.url().startsWith('file:')) errors.push(r.url())})
  await page.goto(pathToFileURL(folder+'/index.html').href)
  const count=await page.locator('option').count()
  assert.equal(count,9)
  assert.equal(await page.locator('tbody tr').count(),10)
  await page.click('summary')
  assert.match(await page.locator('tbody').innerText(),/66.27%/)
  assert.match(await page.locator('tbody').innerText(),/56.55%/)
  await page.click('summary')
  for(let i=0;i<count;i++){
    await page.selectOption('#case',String(i))
    assert.equal(await page.locator('article svg').count(),2)
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    const initial=await page.locator('output').innerText()
    await page.click('#next')
    assert.notEqual(await page.locator('output').innerText(),initial)
    await page.click('#prev')
    assert.equal(await page.locator('output').innerText(),initial)
    if(!i) {
      assert.match(await page.locator(".story").innerText(),/0\.50 bp.*0\.07 元.*0\.66 元/)
      await page.click('[data-choice="3"]')
      await page.screenshot({path:process.argv[3]+'/'+name+'.png',fullPage:true})
      assert.match(await page.locator('.story').innerText(),/0.50 bp.*0.07 元.*0.15 元/)
      assert.match(await page.locator('article').last().locator('.legs').innerText(),/主卖.*203.18 元 × 9,900 股.*505 买.*510 卖/)
    }
    if(i===6) assert.match(await page.locator('article').first().innerText(),/无量 237 分钟/)
    if(i===8) {
      assert.match(initial,/11:04.*110/)
      const card=await page.locator('article').last().innerText()
      assert.match(card,/731.92 bp/)
      assert.match(card,/834.30 元 × 600 股.*212 买.*413 卖/)
      await page.screenshot({path:process.argv[3]+'/jump-'+name+'.png',fullPage:true})
    }
    await page.check('#depth')
    assert.equal(await page.locator('svg path[stroke="#2a69c2"]').count(),2)
    await page.uncheck('#depth')
    assert.equal(await page.locator('svg path[stroke="#2a69c2"]').count(),0)
    for(const v of [1,2,3,4]){
      await page.click('[data-choice="'+v+'"]')
      const labels=await page.locator('.axis').allTextContents()
      assert.equal(labels.length,10)
      assert.ok(labels.every(x=>/^-?\+?\d+\.\d+%$/.test(x)))
      assert.deepEqual(labels.slice(0,5),labels.slice(5))
      assert.equal(new Set(labels).size,5)
      const cards=await page.locator('article').allTextContents()
      if(!i&&v===4){
        assert.match(cards[1],/33\.00/)
        assert.match(await page.locator(".story").innerText(),/0\.66 元/)
        await page.screenshot({path:process.argv[3]+"/wide-"+name+".png",fullPage:true})
      }
      assert.ok(cards.every(x=>x.includes('bp')&&x.includes('昨收')&&x.includes('无量')))
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    }
    for(const [n,label] of [[0,'09:25'],[1,'09:30'],[120,'11:29'],[121,'13:00'],[237,'14:56'],[238,'15:00']]){
      await page.locator('#tick').fill(String(n))
      assert.ok((await page.locator('output').innerText()).startsWith(label))
    }
    const sample=await page.evaluate(()=>{
      const t=pair[1].legs.findIndex((x,i)=>x.length&&i>0&&i<238)
      if(t<0) return null
      seek(t)
      return pair[1].legs[t][0]
    })
    if(sample){
      const [side,buyer,,seller,,q,price]=sample
      const text=await page.locator('article').last().locator('.legs').innerText()
      for(const part of [buyer,seller,q.toLocaleString('zh-CN'),(price/100).toFixed(2),side==='B'?'主买':'主卖'])assert.ok(text.includes(String(part)),part+' 缺失')
    }
  }
  assert.deepEqual(errors,[])
  await page.close()
  console.log(name,count,'组通过')
}
async function main(){
  const browser=await chromium.launch({args:['--disable-dev-shm-usage','--disable-gpu']})
  try{await Promise.all([inspect(browser,process.argv[2],1400,920,'desktop'),inspect(browser,process.argv[2],390,844,'mobile')])}
  finally{await browser.close()}
}
main().catch(e=>{console.error(e);process.exitCode=1})
