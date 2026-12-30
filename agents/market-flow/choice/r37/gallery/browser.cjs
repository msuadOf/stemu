// Chromium 断网验收，桌面与移动端并行。案例遍历放在页面内，避免每一步都等待跨进程通信。
const { chromium } = require('@playwright/test')
const { pathToFileURL } = require('node:url')
const { readFileSync } = require('node:fs')
const assert = require('node:assert/strict')

async function verify(browser, file, output, name, width, height) {
  const page = await browser.newPage({ viewport: { width, height }, offline: true })
  page.setDefaultTimeout(10000)
  const errors = []
  page.on('pageerror', e => errors.push(String(e)))
  page.on('request', r => { if (!r.url().startsWith('file:')) errors.push(r.url()) })
  await page.goto(pathToFileURL(file).href)
  await page.waitForFunction(() => document.querySelector('article, [role=alert]'))
  assert.equal(await page.locator('[role=alert]').count(), 0)
  const cards = page.locator('article')
  assert.equal(await cards.count(), 2)
  assert.match(await cards.first().locator('.thought').innerText(), /287.*2,700.*想卖 12,800.*800 股.*成交 0 股/)
  assert.match(await cards.last().locator('.thought').innerText(), /287.*记忆生效.*2,700.*持有/)
  assert.match(await page.locator('output').innerText(), /09:46.*32/)
  await page.screenshot({ path: output + '/intent-' + name + '.png', fullPage: true })
  await cards.first().locator('.thought button').first().click()
  assert.match(await page.locator('output').innerText(), /09:42.*28/)
  assert.match(await cards.first().locator('.legs').innerText(), /主买.*36.93 元 × 400 股.*287 买.*503 卖/)
  await page.click('[data-find=reviews]')
  assert.match(await page.locator('output').innerText(), /09:46.*32/)
  await page.click('#next')
  assert.match(await page.locator('output').innerText(), /09:47.*33/)
  await page.click('#prev')
  assert.match(await page.locator('output').innerText(), /09:46.*32/)
  await page.selectOption('#case', '1')
  assert.match(await cards.first().locator('.thought').innerText(), /28 户，1 种分数.*均线/s)
  assert.match(await cards.last().locator('.thought').innerText(), /28 户，28 种分数.*-1,413.*247/s)
  await page.screenshot({ path: output + '/tech-' + name + '.png', fullPage: true })
  await page.click('[data-find=tech]')
  assert.match(await page.locator('output').innerText(), /11:14.*120/)
  for (const [n,label] of [[0,'09:25'],[1,'09:30'],[120,'11:29'],[121,'13:00'],[237,'14:56'],[238,'15:00']]) {
    await page.locator('#tick').fill(String(n))
    assert.ok((await page.locator('output').innerText()).startsWith(label))
  }
  const counts = await page.evaluate(() => {
    const $ = s => document.querySelector(s)
    const all = s => [...document.querySelectorAll(s)]
    const check = (value, detail) => { if (!value) throw Error(detail) }
    const selector = $('#case')
    const buttons = all('[data-choice]')
    const seeds = new Set()
    for (let i=0; i<selector.options.length; i++) {
      selector.selectedIndex=i
      selector.onchange()
      for (const b of buttons) {
        b.click()
        check(b.getAttribute('aria-pressed')==='true', b.textContent)
        check(all('#market tbody tr.mark').length===2, '对照行')
        check(all('#seeds tbody tr').length===7, '七种子')
        const current=$('#seeds tbody tr.selected td').textContent
        check($('#context').textContent.includes(current), '种子不符')
        seeds.add(current + ($('#context').textContent.includes('高价')?'高':'低'))
        const labels=all('.axis').map(el=>el.textContent)
        check(labels.length===10 && labels.every(x=>/^-?\+?\d+\.\d+%$/.test(x)), labels)
        check(labels.slice(0,5).join()===labels.slice(5).join(), labels)
        check(new Set(labels).size===5 && parseFloat(labels[2])===0, labels)
        check(all('article').every(el=>/昨收.*bp.*无量.*散户/s.test(el.innerText) && !/undefined|NaN/.test(el.innerText)), '缺少图中读数')
        check(document.documentElement.scrollWidth<=innerWidth,'视口溢出 '+i)
      }
      for(const value of [true,false]){
        $('#depth').checked=value
        $('#depth').onchange()
        check(all('svg path[stroke="#2a69c2"]').length===(value?2:0),'盘口开关')
      }
    }
    const drops=all('#market button')
    for(const b of drops){
      b.click()
      const card=all('article').find(c=>c.querySelector('code').textContent===b.dataset.v)
      check(card.querySelector('.jump').textContent.includes(b.textContent), b.dataset.v+' '+b.textContent)
      check($('output').textContent.endsWith('第 '+b.dataset.t+' 拍'), '错位')
      check($('#depth').checked, '未显示盘口')
    }
    return [selector.options.length, buttons.length, seeds.size, drops.length]
  })
  assert.ok(counts[0]>=14)
  assert.deepEqual(counts.slice(1), [7,14,14])
  await page.locator('#market [data-v="wait_budget"][data-a="316"] button').click()
  assert.match(await cards.last().locator('.jump').innerText(), /87\.81.*77\.34.*-11\.92%.*送达前/s)
  await page.screenshot({ path: output + '/jump-' + name + '.png', fullPage: true })
  assert.deepEqual(errors, [])
  console.log(name, counts, '案例、对照、种子价档、最大单跌均通过')
  await page.close()
}

async function main(){
  const file = process.argv[2] + '/index.html'
  assert.ok(readFileSync(file).length < 1000000)
  console.log('并行验收两种视口')
  const browser = await chromium.launch({args:['--disable-dev-shm-usage','--disable-gpu']})
  try {
    await Promise.all([['desktop',1400,920],['mobile',390,844]].map(args=>verify(browser,file,process.argv[3],...args)))
  } finally { await browser.close() }
}
main().catch(e=>{ console.error(e); process.exitCode=1 })
