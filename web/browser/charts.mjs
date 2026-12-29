import { chromium } from 'playwright-core'
import assert from 'node:assert/strict'
import { mkdir } from 'node:fs/promises'

const baseURL = process.argv[2]
assert.match(baseURL, /^http:\/\/127\.0\.0\.1:\d+$/)
const out = '../target/dashboard-charts'
await mkdir(out, { recursive: true })
const browser = await chromium.launch({ channel: 'chrome', headless: true })
const password = 'synthetic-password'
const errors = []
async function post(context, path, data, token, method = 'POST') {
  const response = await context.request.fetch('/api/v1/' + path, {
    method,
    data,
    headers: token ? { Authorization: 'Bearer ' + token } : {},
  })
  assert.ok(response.ok(), path + ' ' + response.status())
  return response.json()
}
async function setup(ctx, token, username) {
  await post(ctx, 'auth/login', { token })
  await post(ctx, 'account/setup', { username, password, google_email: username + '@example.test' })
}
const admin = await browser.newContext({ baseURL })
const visibility = (visibility_mode) => post(admin, 'admin/settings', { visibility_mode }, null, 'PATCH')
async function seed() {
  const beta = await post(admin, 'admin/members', { name: '测试乙', role: 'member' })
  const ctx = await browser.newContext({ baseURL })
  await setup(ctx, beta.web_token, 'beta')
  await ctx.close()
  const now = Math.floor(Date.now() / 1000) - 10
  const hour = 3600
  const day = 24 * hour
  for (const [device_id, token, models] of [
    ['a', 'synthetic-ingest', ['gemini-4-neon', 'claude-sonnet-5-5']],
    ['b', beta.ingest_token, ['gemini-3-flash', 'gpt-demo']],
  ]) {
    const device = {
      device_id,
      device_name: 'fixture-' + device_id,
      os: 'linux',
      agent_version: '1.0',
      is_quota_probe: true,
    }
    const buckets = Array.from({ length: 118 }, (_, i) =>
      models.map((model, j) => ({
        model: j && i < 3 && device_id === 'a' ? 'claude-unpriced' : model,
        source: 'agy-cli',
        bucket_start: now - i * 300,
        input_tokens: ((i % 8) + 1) * 1000,
        cached_tokens: 50,
        output_tokens: 40,
        thinking_tokens: 10,
        request_count: 1,
        est_cost_usd: !j && i < 3 ? 0 : j && (i < 3 || (device_id === 'b' && i < 6)) ? null : ((i % 8) + 1 + j) * 0.025,
      })),
    ).flat()
    for (const bucket of buckets.slice(-2)) buckets.push({ ...bucket, bucket_start: now - 8 * day })
    await post(admin, 'ingest/usage', { protocol_version: 1, device, buckets }, token)
    if (device_id !== 'a') continue
    const snapshot = (captured_at, values) =>
      post(
        admin,
        'ingest/quota',
        {
          protocol_version: 1,
          device,
          captured_at,
          pools: ['Gemini', 'Claude & GPT'].map((pool_name, j) => ({ pool_name, ...values(j) })),
        },
        token,
      )
    for (const [daysAgo, remaining_7d_pct] of [[10, 55], [9, 100], [8, 95]]) {
      await snapshot(now - daysAgo * day, (j) => ({ remaining_7d_pct, reset_7d_at: now - 6 * day + j * hour }))
    }
    for (const previous of [1, 0]) {
      const latest = now - previous * 5 * hour
      for (let i = 48; i >= 0; i--) {
        if (i >= 15 && i < 23) continue
        // The 40 → 100 refill keeps the official cutoff. Gemini used 140% this round, 130% last round.
        const remaining = (end) => i >= 30 ? 40 + 3 * (i - 30) : end + Math.round((100 - end) * i / 29)
        await snapshot(latest - i * 360, (j) => ({
          remaining_5h_pct: remaining(20 + 10 * (j + previous)),
          reset_5h_at: latest + 540 + j * 120,
          remaining_7d_pct: 45 + Math.floor((previous * 50 + i) / 2),
          reset_7d_at: now + day + j * hour,
        }))
      }
    }
  }
  return { claudePreviousWeek: now - 6 * day + hour }
}

async function checkHistory(page, { claudePreviousWeek }) {
  const button = (name) => page.getByRole('button', { name, exact: true })
  const pool = page.getByLabel('额度池')
  const weekly = page.getByText('本轮 7d', { exact: true })
  const current = page.getByRole('heading', { name: 'Claude & GPT · 本轮 7d' })
  const previous = page.getByRole('heading', { name: 'Claude & GPT · 历史周期 7d' })
  const query = `range=7d&pool=claude&cycle=${claudePreviousWeek}`
  const calls = page.getByRole('region', { name: '成员用量对比' }).locator('tbody tr td:nth-child(3)')
  await pool.selectOption('claude')
  await weekly.click()
  await current.waitFor()
  assert.deepEqual(await calls.allInnerTexts(), ['118', '118'])
  const summary = page.waitForResponse('**/dashboard/summary?' + query)
  await button('上一轮').click()
  await summary
  await previous.waitFor()
  assert.deepEqual(await calls.allInnerTexts(), ['1', '1'])
  assert.ok(await button('上一轮').isDisabled())
  assert.equal(await page.getByText('实时共享池限额').isVisible(), true)
  assert.deepEqual(await page.locator('.quota-5h [role=progressbar]').evaluateAll((bars) =>
    bars.map((bar) => bar.getAttribute('aria-valuenow'))), ['20', '30'])
  const details = page.waitForResponse('**/dashboard/me?' + query)
  await page.getByRole('link', { name: '我的明细' }).click()
  await details
  await page.locator('.chart-host svg').waitFor()
  assert.ok(await previous.isVisible())
  assert.equal(await pool.inputValue(), 'claude')
  assert.ok(await page.getByRole('radio', { name: '本轮 7d' }).isChecked())
  assert.deepEqual(await page.locator('.plot-title h3').allInnerTexts(), ['Claude & GPT'])
  assert.equal(await page.locator('.summary-row td').nth(1).innerText(), '1')
  assert.equal(await page.locator('.cycle-summary p time').last().getAttribute('datetime'),
    new Date(claudePreviousWeek * 1000).toISOString())
  const history = page.getByRole('region', { name: 'Claude & GPT · 历史周期 7d' })
  assert.match(await history.innerText(), /累计消耗 50%[\s\S]*最近补满后消耗 5%/)
  const refill = history.getByRole('list', { name: '补满明细' })
  assert.match(await refill.innerText(), /补满 \+45%/)
  const refillTime = await refill.locator('time').innerText()
  const start = page.getByLabel('视窗开始')
  assert.equal(await start.inputValue(), '0')
  await page.getByRole('button', { name: `查看补满后 ${refillTime} · +45%`, exact: true }).click()
  assert.equal(await start.getAttribute('aria-valuetext'), refillTime)
  assert.equal(await page.locator('.readout time').getAttribute('datetime'), await refill.locator('time').getAttribute('datetime'))
  await button('重置缩放').click()
  assert.equal(await start.inputValue(), '0')
  await button('下一轮').click()
  await current.waitFor()
  assert.equal(await page.locator('.summary-row td').nth(1).innerText(), '118')
  await button('上一轮').click()
  await previous.waitFor()
  await page.getByRole('link', { name: '总览' }).click()
  await calls.first().waitFor()
  assert.deepEqual(await calls.allInnerTexts(), ['1', '1'])
  const live = page.waitForResponse('**/dashboard/summary?range=7d&pool=claude')
  await button('回到当前').click()
  await live
  await current.waitFor()
  assert.deepEqual(await calls.allInnerTexts(), ['118', '118'])
  console.log(page.viewportSize().width, 'weekly history and dashboard navigation passed')
}

async function checkCapacity(width, username, fixture) {
  const ctx = await browser.newContext({ baseURL, viewport: { width, height: 900 } })
  await post(ctx, 'auth/login', { username, password })
  const page = await ctx.newPage()
  page.setDefaultTimeout(5000)
  await page.goto('/')
  const cards = page.locator('.quota-card')
  const first = cards.first()
  const toggle = first.locator('.qcap-bar button')
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')
  assert.match(await first.locator('.qcap-bar').innerText(), /7d ~\$.*30d ~\$/)
  assert.equal(await page.locator('.qcap-table-wrap').count(), 0)
  const sibling = cards.nth(1)
  const summary = sibling.locator('summary')
  await summary.waitFor()
  assert.match(await summary.innerText(), /Claude & GPT[\s\S]*5 小时剩余 30\.0%[\s\S]*7 天剩余 45\.0%/)
  const otherToggle = sibling.locator('.qcap-bar button')
  assert.equal(await otherToggle.isVisible(), false)
  // Cards stack vertically; expanding Gemini must preserve the collapsed card's size and spacing.
  const collapsedLayout = async () => {
    const above = await first.boundingBox()
    const { x, y, width, height } = await sibling.boundingBox()
    return { x, width, height, gap: y - above.y - above.height }
  }
  if (username === 'alpha') {
    await page.screenshot({ path: out + '/' + width + '-overview.png', fullPage: true })
    const spark = first.locator('.quota-spark').first()
    await spark.hover()
    const tip = first.locator('.spark-tip')
    await tip.waitFor()
    const plot = await spark.boundingBox()
    assert.ok((await tip.boundingBox()).y >= plot.y + plot.height, 'live reading is below the chart')
    await page.mouse.move(0, 0)
  }
  const before = await collapsedLayout()
  await toggle.click()
  assert.equal(await toggle.innerText(), '收起')
  assert.match(await first.locator('table').innerText(), /NNLS[\s\S]*gemini/)
  assert.equal((await first.innerText()).includes('未解释残差'), username === 'alpha')
  assert.equal(await otherToggle.getAttribute('aria-expanded'), 'false')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  if (width === 1360) {
    assert.deepEqual(await collapsedLayout(), before)
    await first.locator('.quota-spark').first().click()
    assert.deepEqual(await collapsedLayout(), before)
  }
  await page.screenshot({ path: out + '/' + width + '-capacity-' + username + '.png', fullPage: true })
  await toggle.click()
  assert.equal(await first.locator('table').count(), 0)
  assert.match(await first.locator('.quota-5h').innerText(), /累计消耗 140\.0%[\s\S]*补满 1 次/)
  await summary.click()
  await otherToggle.click()
  assert.match(await sibling.locator('table').innerText(), /NNLS[\s\S]*(claude|gpt)/)
  assert.equal((await sibling.innerText()).includes('未解释残差'), username === 'alpha')
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  await summary.click()
  assert.equal(await otherToggle.isVisible(), false)
  if (username === 'alpha') await checkHistory(page, fixture)
  await ctx.close()
}

async function check(width, mode, username, empty = false) {
  await visibility(mode)
  const mobile = width === 390
  const ctx = await browser.newContext({
    baseURL,
    viewport: { width, height: mobile ? 844 : 1000 },
    colorScheme: mode === 'transparent' ? 'light' : 'dark',
    hasTouch: mobile,
    isMobile: mobile,
  })
  await post(ctx, 'auth/login', { username, password })
  const page = await ctx.newPage()
  page.setDefaultTimeout(5000)
  page.on('pageerror', (e) => {
    console.error(e)
    errors.push(e.message)
  })
  await page.clock.install()
  const requests = []
  page.on('request', (r) => {
    if (r.url().includes('/dashboard/me?')) requests.push(r.url())
  })
  const find = (s) => page.locator(s)
  const button = (name) => page.getByRole('button', { name, exact: true })
  const click = (name) => page.getByText(name, { exact: true }).first().click()
  const choose = (label, v) => page.getByLabel(label, { exact: true }).selectOption(v)
  const label = () => find('.window-label').innerText()
  const shot = (tag) => page.screenshot({ path: out + '/' + width + '-' + mode + '-' + tag + '.png', fullPage: true })
  await page.goto('/me')
  if (empty) await click('近 30 天')
  await find('.chart-host svg').waitFor()
  assert.deepEqual(await find('.plot-title h3').allInnerTexts(), ['Gemini'], 'default trend shows only Gemini')
  assert.equal(await page.getByRole('combobox', { name: '额度池' }).inputValue(), 'gemini')
  if (empty) {
    await page.getByText('该范围暂无分池用量').waitFor()
    assert.match(await find('.readout').textContent(), /Gemini 合计 \$0\.00/)
    assert.match(await find('.readout').textContent(), /我 \$0\.00/)
    assert.equal(await find('.price-note').count(), 0)
    await shot('empty')
    await ctx.close()
    return
  }
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  const peer = username === 'alpha' ? '测试乙' : '测试甲'
  assert.equal((await find('.trends').innerText()).includes(peer), mode === 'transparent')
  assert.match(await label(), /每柱 15 分钟/)
  assert.equal(await button('缩放设置').getAttribute('aria-expanded'), 'false')
  assert.equal(await button('重置缩放').count(), 0)
  assert.equal(await find('.readout').isVisible(), false)
  assert.equal(await find('.trends').innerText().then(text => text.includes('Ctrl')), !mobile)
  assert.equal(await find('svg text').filter({ hasText: '剩余 %' }).count(), 1)
  assert.equal(await find('.price-note').count(), 0)
  assert.match(await find('.plot-title').innerText(), /5h .*7d /)
  assert.match(await find('.readout').textContent(), /Gemini 合计 \$0\.00/)
  await shot('full')
  const surface = find('.plot-surface')
  if (mobile) {
    const grid = find('.plot-surface i')
    const refill = page.getByRole('button', { name: /查看补满后/ }).first()
    const entry = await refill.boundingBox()
    assert.ok(entry.height >= 44 && entry.y + entry.height <= (await surface.boundingBox()).y)
    const top = (await grid.boundingBox()).y
    assert.equal(await page.evaluate(() => scrollY), 0)
    assert.ok(top + (await grid.boundingBox()).height <= 844, 'first grid fits on the initial screen')
    const beforeTap = await page.evaluate(() => scrollY)
    const bounds = await surface.boundingBox()
    await page.touchscreen.tap(bounds.x + bounds.width * 0.6, (await grid.boundingBox()).y + 8)
    await find('.tap-readout').waitFor()
    assert.equal(await page.evaluate(() => scrollY), beforeTap)
    const total = find('.tap-readout strong')
    assert.match(await total.innerText(), /Gemini 合计 \$/)
    assert.ok(await find('.readout').isVisible())
    assert.equal(await total.innerText(), await find('.readout .pool-grid strong').innerText())
    assert.ok(
      await total.evaluate((el) => {
        const r = el.getBoundingClientRect()
        return r.width > 0 && r.height > 0 && r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth
      }),
    )
    await page.screenshot({ path: out + '/' + width + '-' + mode + '-tap.png' })
  }
  for (const side of ['开始', '结束'])
    assert.ok((await label()).includes(await page.getByLabel('视窗' + side).getAttribute('aria-valuetext')))
  if (mobile) {
    await button('缩放设置').click()
    await button('放大').click()
    await button('重置缩放').click()
    assert.equal(await find('.tap-readout').count(), 0)
  }
  const selectPool = async (pool) => {
    await choose('额度池', pool)
    await find('.chart-host svg').waitFor()
    assert.deepEqual(await find('.plot-title h3').allInnerTexts(), [pool === 'gemini' ? 'Gemini' : 'Claude & GPT'])
  }
  await selectPool('claude')
  assert.match(await find('.price-note').innerText(), /缺价.*未知.*\$0\.00/)
  assert.ok(await find('.price-note').isVisible())
  assert.match(await find('.readout').textContent(), /Claude & GPT 合计 未知/)
  assert.doesNotMatch(await find('.readout').textContent(), /Gemini 合计/)
  await shot('unknown')
  await button('分时明细').click()
  assert.ok(await find('.readout').isVisible())
  if (mobile) {
    await button('上一柱').click()
    assert.match(await find('.readout').textContent(), /仅含已计价部分/)
  }
  await selectPool('gemini')
  await choose('用量指标', 'tokens')
  assert.equal(await find('.price-note').count(), 0)
  const bases = await find('.chart-host svg path[fill-opacity]').evaluateAll((paths) =>
    paths.map((p) => p.getBoundingClientRect().bottom),
  )
  const axes = await find('.plot-surface i').evaluateAll((lines) => lines.map((l) => l.getBoundingClientRect().bottom))
  assert.equal(axes.length, 1)
  for (const y of axes) assert.equal(bases.filter((v) => Math.abs(v - y) < 1).length, 20, 'stack baseline ' + y)
  await choose('用量指标', 'usd')
  await surface.scrollIntoViewIfNeeded()
  const box = await surface.boundingBox()
  const position = { x: box.width * 0.6, y: 110 }
  if (mobile) await surface.tap({ position })
  else await surface.hover({ position })
  assert.equal(await find('.readout .pool-grid').getAttribute('aria-live'), 'off')
  const readout = await find('.readout').textContent()
  assert.match(readout, /Gemini 合计/)
  assert.doesNotMatch(readout, /Claude & GPT 合计/)
  if (mobile) {
    await button('上一柱').press('Enter')
    assert.notEqual(await find('.readout').textContent(), readout)
  }
  const initial = requests.length
  await surface.scrollIntoViewIfNeeded()
  const rect = await surface.boundingBox()
  const x = rect.x + rect.width / 2,
    y = rect.y + 115
  if (mobile) {
    const cdp = await ctx.newCDPSession(page)
    const touch = (type, touchPoints) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints })
    await touch('touchStart', [
      { x: x - 30, y },
      { x: x + 30, y },
    ])
    await touch('touchMove', [
      { x: x - 65, y },
      { x: x + 65, y },
    ])
    await touch('touchEnd', [])
    await page.waitForFunction(() => +document.querySelector('input[type=range]').value > 0)
    assert.equal(await find('.tap-readout').count(), 0)
    const before = await page.evaluate(() => scrollY)
    await touch('touchStart', [{ x, y }])
    for (let i = 1; i <= 5; i++) await touch('touchMove', [{ x, y: y - 20 * i }])
    await touch('touchEnd', [])
    await page.waitForFunction((old) => scrollY > old, before)
    assert.equal(await find('.tap-readout').count(), 0)
  } else {
    await page.mouse.move(x, y)
    await find('.hover-readout').waitFor()
    assert.match(await find('.hover-readout').innerText(), /Gemini 合计/)
    await page.keyboard.down('Control')
    await page.mouse.wheel(0, -120)
    await page.keyboard.up('Control')
    await page.waitForFunction(() => +document.querySelector('input[type=range]').value > 0)
    const start = await page.getByLabel('视窗开始').inputValue()
    await page.mouse.down()
    await page.mouse.move(x - 40, y, { steps: 4 })
    await page.mouse.up()
    assert.equal(await find('.hover-readout').count(), 0)
    assert.notEqual(await page.getByLabel('视窗开始').inputValue(), start)
    await page.mouse.move(0, 0)
  }
  await button('重置缩放').click()
  await button('我').click()
  await button('缩放设置').click()
  await button('放大').click()
  assert.match(await label(), /每柱 10 分钟/)
  assert.equal(await find('.price-note').count(), 0)
  assert.equal(await button('我').getAttribute('aria-pressed'), 'false')
  const cursorTime = () => find('.readout time').getAttribute('datetime')
  const marker = () =>
    find('.plot-surface i')
      .first()
      .evaluate((el) => el.getBoundingClientRect().x)
  const initialX = await marker()
  const pinned = await label()
  const fullRange = find('h2 small.muted').first()
  const advance = async () => {
    const previous = await fullRange.innerText()
    // Advance the browser refresh timer after a real server clock tick.
    await page.waitForTimeout(1050)
    const refresh = page.waitForResponse('**/dashboard/me?range=5h&pool=gemini')
    await page.clock.fastForward(31000)
    await refresh
    await page.waitForFunction(
      (old) => document.querySelector('h2 small.muted').textContent !== old,
      previous,
    )
  }
  assert.equal(requests.length, initial)
  await advance()
  assert.equal(await marker(), initialX)
  if (mobile) {
    await button('上一柱').click()
  } else {
    const box = await surface.boundingBox()
    await page.mouse.move(box.x + box.width * 0.4, box.y + 110)
    await page.mouse.move(0, 0)
  }
  const pinnedX = await marker()
  const pinnedCursor = await cursorTime()
  await advance()
  assert.equal(await label(), pinned)
  assert.equal(await cursorTime(), pinnedCursor)
  assert.ok(Math.abs((await marker()) - pinnedX) < 1)
  await shot('pinned')
  assert.equal(await button('我').getAttribute('aria-pressed'), 'false')
  await button('我').click()
  const zoomed = await label()
  await choose('分组', 'models')
  await choose('用量指标', 'tokens')
  await choose('额度视角', 'used')
  assert.equal(await label(), zoomed)
  const details = await find('.readout .pool-grid > div').allTextContents()
  assert.match(details[0], /我的 gemini/)
  assert.doesNotMatch(details[0], /我的 (gpt|claude)/)
  assert.equal(details.length, 1)
  if (mobile) {
    assert.ok(
      await find('.member-values')
        .first()
        .evaluate((el) => parseFloat(getComputedStyle(el).columnGap) > 0),
    )
  }
  assert.equal(await find('svg text').filter({ hasText: '百分点' }).count(), 1)
  await shot('used')
  await choose('额度视角', 'hidden')
  assert.equal(await find('svg text').filter({ hasText: '百分点' }).count(), 0)
  await choose('用量指标', 'requests')
  await button('放大').click()
  await button('放大').click()
  await choose('每柱粒度', '900')
  assert.match(await label(), /每柱 15 分钟/)
  assert.equal(await button('放大').isDisabled(), true)
  await button('重置缩放').click()
  assert.equal(await page.getByLabel('每柱粒度').inputValue(), '0')
  await page.getByLabel('视窗开始').press('ArrowRight')
  assert.equal(await page.getByLabel('视窗开始').inputValue(), '1')
  assert.equal(requests.length, initial + 2)
  await button('重置缩放').click()
  const live = await label()
  await advance()
  assert.notEqual(await label(), live)
  assert.ok((await label()).includes(await fullRange.innerText()))
  if (mobile) {
    await button('上一柱').click()
  } else {
    const box = await surface.boundingBox()
    await page.mouse.move(box.x + box.width * 0.4, box.y + 110)
    await page.mouse.move(0, 0)
  }
  const manualTime = await cursorTime()
  await advance()
  assert.equal(await cursorTime(), manualTime)
  assert.ok((await label()).includes(await fullRange.innerText()))
  await click('本轮 7d')
  await find('.chart-host svg').waitFor()
  await selectPool('claude')
  assert.ok(await find('.price-note').isVisible(), 'partially priced coarse bucket')
  const n = requests.length
  await button('缩放设置').click()
  for (const h of [6, 3, 2, 1]) {
    if (h !== 6) await button('放大').click()
    assert.ok((await label()).includes('每柱 ' + h + ' 小时'))
  }
  assert.equal(requests.length, n)
  await click('近 30 天')
  await find('.chart-host svg').waitFor()
  assert.match(await label(), /每柱 1 天/)
  await click('本轮 7d')
  await find('.chart-host svg').waitFor()
  let release
  const gate = new Promise((resolve) => (release = resolve))
  await page.route('**/dashboard/me?range=30d&pool=claude', async (r) => {
    const response = await r.fetch()
    await gate
    await r.fulfill({ response }).catch(() => {})
  })
  const pending = page.waitForRequest('**/dashboard/me?range=30d&pool=claude')
  await click('近 30 天')
  await pending
  await click('本轮 5h')
  await find('.chart-host svg').waitFor()
  release()
  if (mode === 'transparent') await visibility('anonymous_others')
  const beforeRefresh = requests.length
  const refresh = page.waitForResponse('**/dashboard/me?range=5h&pool=claude')
  await page.clock.fastForward(31000)
  await refresh
  await button('其他成员').waitFor()
  assert.ok(!(await find('.trends').innerText()).includes(peer))
  assert.equal(await find('.chart-host svg').count(), 1)
  assert.match(await label(), /每柱 15 分钟/)
  assert.equal(requests.length, beforeRefresh + 1)
  const devtools = await ctx.newCDPSession(page)
  const { result } = await devtools.send('Runtime.evaluate', { expression: 'document.querySelector(".plot-surface")' })
  const { listeners } = await devtools.send('DOMDebugger.getEventListeners', { objectId: result.objectId })
  for (const type of ['wheel', 'pointermove', 'pointerdown'])
    assert.equal(listeners.filter((l) => l.type === type).length, 1)
  await button('退出登录').click()
  await find('input[name=username]').fill(username === 'alpha' ? 'beta' : 'alpha')
  await find('input[name=password]').fill(password)
  await button('登录').click()
  await find('.chart-host svg').waitFor()
  assert.equal(await find('.account-badge span').innerText(), peer)
  if (await page.getByLabel('额度池').inputValue() !== 'claude') await selectPool('claude')
  await choose('分组', 'models')
  const models = await find('.trend-legend').innerText()
  assert.ok(models.includes(username === 'alpha' ? 'gpt-demo' : 'claude-sonnet-5-5'))
  assert.ok(!models.includes(username === 'alpha' ? 'claude-sonnet-5-5' : 'gpt-demo'))
  assert.ok(!(await find('.trends').innerText()).includes(username === 'alpha' ? '测试甲' : '测试乙'))
  await ctx.close()
  console.log(width, mode, username, 'passed')
}
async function denseFixture() {
  await visibility('transparent')
  const now = Math.floor(Date.now() / 1000) - 60
  for (let i = 0; i < 6; i++) {
    const token =
      i === 0
        ? 'synthetic-ingest'
        : (await post(admin, 'admin/members', { name: '合成成员' + i, role: 'member' })).ingest_token
    const buckets = ['gemini', 'gpt'].flatMap((family) =>
      Array.from({ length: 8 }, (_, j) => ({
        model: family + '-fixture-' + j,
        source: 'agy-cli',
        bucket_start: now,
        input_tokens: 1000,
        cached_tokens: 0,
        output_tokens: 100,
        thinking_tokens: 0,
        request_count: 1,
        est_cost_usd: 0.01,
      })),
    )
    await post(
      admin,
      'ingest/usage',
      {
        protocol_version: 1,
        device: {
          device_id: 'dense-' + i,
          device_name: 'fixture',
          os: 'linux',
          agent_version: '1.0',
          is_quota_probe: false,
        },
        buckets,
      },
      token,
    )
  }
}

async function checkDense(width, height, pool) {
  const ctx = await browser.newContext({ baseURL, viewport: { width, height }, hasTouch: true, isMobile: true })
  await post(ctx, 'auth/login', { username: 'alpha', password })
  const page = await ctx.newPage()
  page.setDefaultTimeout(5000)
  page.on('pageerror', (e) => errors.push(e.message))
  await page.goto('/me')
  await page.getByLabel('额度池').selectOption(pool)
  await page.locator('.plot-title h3').filter({ hasText: pool === 'gemini' ? 'Gemini' : 'Claude & GPT' }).waitFor()
  await page.getByLabel('分组', { exact: true }).selectOption('models')
  const surface = page.locator('.plot-surface')
  const details = page.locator('.readout')
  for (const edge of ['top', 'bottom']) {
    const grid = page.locator('.plot-surface i')
    await grid.evaluate((el) => el.scrollIntoView({ block: 'center' }))
    const plot = await grid.boundingBox()
    const box = await surface.boundingBox()
    await page.touchscreen.tap(box.x + box.width * 0.975, plot.y + plot.height * (edge === 'top' ? 0.75 : 0.25))
    const panel = page.locator('.tap-readout.' + edge)
    await panel.waitFor()
    assert.equal(await panel.locator('strong').count(), 1)
    assert.deepEqual(
      await panel.locator('strong').allInnerTexts(),
      await details.locator('.pool-grid strong').allInnerTexts(),
    )
    assert.ok(
      await panel.evaluate((el, edge) => {
        const rect = el.getBoundingClientRect()
        return (
          (edge === 'top' ? rect.bottom < innerHeight / 2 : rect.top > innerHeight / 2) &&
          [el, ...el.querySelectorAll('*')].every((node) => {
            const r = node.getBoundingClientRect()
            return (
              r.top >= 0 &&
              r.bottom <= innerHeight &&
              r.left >= 0 &&
              r.right <= innerWidth &&
              node.scrollHeight <= node.clientHeight + 1 &&
              node.scrollWidth <= node.clientWidth + 1
            )
          })
        )
      }, edge),
      'total and details control fit without clipping',
    )
    const file = out + '/' + width + '-dense-' + pool + '-' + edge
    await page.screenshot({ path: file + '.png' })
    await panel.getByRole('button', { name: '查看完整明细' }).tap()
    await panel.waitFor({ state: 'hidden' })
    assert.ok(
      await details.evaluate(
        (el) =>
          document.activeElement === el &&
          el.getBoundingClientRect().top >= 0 &&
          el.getBoundingClientRect().top < innerHeight &&
          el.scrollHeight <= el.clientHeight + 1,
      ),
    )
    const values = details.locator('.pool-grid > div')
    assert.equal(await values.locator('.member-values > span').count(), 7)
    assert.ok((await values.innerText()).includes('合成成员5'))
    assert.equal((await values.innerText()).match(/fixture-/g)?.length, 8)
    await details.screenshot({ path: file + '-details.png' })
    const lastRow = details.locator('.pool-grid p').last()
    await lastRow.scrollIntoViewIfNeeded()
    assert.ok(
      await lastRow.evaluate((el) => {
        const r = el.getBoundingClientRect()
        return r.height > 0 && r.top >= 0 && r.bottom <= innerHeight
      }),
      'last detail row reachable by scrolling',
    )
    console.log(width, height, pool, edge, '7 members, 8 fixture models passed')
  }
  await ctx.close()
}
try {
  await setup(admin, 'synthetic-web', 'alpha')
  for (const width of [1366, 390])
    for (const mode of ['transparent', 'anonymous_others']) await check(width, mode, 'alpha', true)
  const fixture = await seed()
  for (const width of [1360, 390])
    for (const username of ['alpha', 'beta']) await checkCapacity(width, username, fixture)
  for (const width of [390, 1366])
    for (const mode of ['transparent', 'anonymous_others'])
      await check(width, mode, mode === 'transparent' ? 'alpha' : 'beta')
  await denseFixture()
  for (const pool of ['gemini', 'claude']) {
    await checkDense(375, 667, pool)
    await checkDense(390, 844, pool)
  }
  assert.deepEqual(errors, [])
} finally {
  await browser.close()
}
