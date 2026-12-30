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
  assert.match(await cards.first().locator('.thought').innerText(), /525.*主动卖.*10\.13 元 × 5,300 股.*当日成交 300 股.*买一 10\.13.*卖一 11\.60/s)
  assert.match(await page.locator('output').innerText(), /10:31.*77/)
  assert.match(await page.locator('#compare').innerText(), /11\.67 → 10\.13.*-13\.20%/)
  assert.match(await cards.first().locator('.legs').innerText(), /主卖.*10\.13 元 × 300 股.*78 买.*525 卖/)
  await page.screenshot({ path: output + '/maker-' + name + '.png' })
  await page.click('#next')
  assert.match(await page.locator('output').innerText(), /10:32.*78/)
  await page.click('#prev')
  assert.match(await page.locator('output').innerText(), /10:31.*77/)
  await page.click('#open')
  assert.match(await page.locator('output').innerText(), /09:25.*10/)
  await page.click('[data-find=actions]')
  assert.ok((await cards.first().locator('.thought').innerText()) || (await cards.last().locator('.thought').innerText()))
  await page.selectOption('#case', '1')
  assert.match(await cards.first().locator('.thought').innerText(), /94\.91 元.*-19\.20%/)
  const filled=page.locator('#openings table').first().locator('.filled')
  assert.equal(await filled.count(), 2)
  assert.match(await filled.first().innerText(), /111.*低吸.*买.*115\.53.*2,000.*2,000.*PositionRisk/)
  assert.match(await filled.last().innerText(), /381.*恐慌.*卖.*94\.91.*2,500.*2,000.*PositionRisk/)
  const after=page.locator('#openings table').last().locator('.filled')
  assert.equal(await after.count(), 3)
  assert.match(await cards.last().locator('.thought').innerText(), /103\.07 元.*-7\.92%/)
  assert.match(await after.nth(1).innerText(), /381.*恐慌.*卖.*98\.84.*1,700.*1,700.*PositionRisk/)
  assert.match(await after.last().innerText(), /213.*噪声.*卖.*103\.07.*800.*300.*PositionRisk/)
  await page.locator('#openings').screenshot({ path: output + '/opening-' + name + '.png' })
  assert.equal(await page.locator('#scale > .scroller tbody tr').count(),16)
  assert.equal(await page.locator('#market tbody tr').count(),38)
  assert.equal(await page.locator('#trace polyline').count(),5)
  assert.match(await page.locator('#scaleLeg').innerText(), /散户 86 户主卖100 股，成交 29\.60 元，上笔 31\.69 元/)
  assert.match(await page.locator('#trace tbody tr').last().innerText(), /-6\.60%/)
  await page.locator('#scaleTick').fill('121')
  assert.match(await page.locator('#scaleTime').innerText(), /13:00/)
  await page.click('#scaleReset')
  assert.match(await page.locator('#scaleTime').innerText(), /第 92 拍/)
  await page.locator('#scale').screenshot({ path: output + '/scale-' + name + '.png' })
  await page.selectOption('#case','2')
  assert.match(await page.locator('output').innerText(), /10:11.*57/)
  assert.match(await cards.last().locator('.thought').innerText(), /502 户 · 拟卖价 283\.02 → 283\.01.*净买入 2,200 股，已等 30 拍，拍末净买入 0 股.*主动卖.*当日成交 2,200 股.*此前双边无量 18 分钟/s)
  assert.match(await cards.last().locator('.legs').innerText(), /283\.01 元 × 200 股.*502 卖.*283\.01 元 × 2,000 股.*502 卖/s)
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
    let total = 0
    for (let i=0; i<selector.options.length; i++) {
      selector.selectedIndex=i
      selector.onchange()
      check(buttons.some(b=>!b.hidden),'缺少可用方案')
      for (const b of buttons.filter(b=>!b.hidden)) {
        total++
        b.click()
        check(b.getAttribute('aria-pressed')==='true', b.textContent)
        check(all('#market tbody tr.mark').length===2, '对照行')
        check(all('#series polyline').length===2,'缺少 25 日路径')
        check(all('#series polyline').every(p=>p.points.length===25),'日线不全')
        check(!/undefined|NaN/.test($('#openings').textContent + $('#series').textContent),'缺少开盘或路径信息')
        const labels=all('.axis').map(el=>el.textContent)
        check(labels.length===10 && labels.every(x=>/^-?\+?\d+\.\d+%$/.test(x)), labels)
        check(labels.slice(0,5).join()===labels.slice(5).join(), labels)
        check(new Set(labels).size===5 && parseFloat(labels[2])===0, labels)
        check(all('article').every(el=>/昨收.*bp.*无量.*做 T/s.test(el.innerText) && !/undefined|NaN/.test(el.innerText)), '缺少图中读数')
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
    return [selector.options.length, buttons.length, total, drops.length]
  })
  assert.ok(counts[0]>=3 && counts[2]>=counts[0]+12)
  assert.equal(counts[1],9)
  assert.equal(counts[3],38)
  assert.deepEqual(errors, [])
  console.log(name, counts, '案例、方案、配对、最大单跌均通过')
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
