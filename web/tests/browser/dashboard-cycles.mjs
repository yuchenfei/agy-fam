// Run separately with `node --test tests/browser/dashboard-cycles.mjs` and local Chrome.
import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'
import { createServer } from 'vite'

const server = await createServer({
  root: fileURLToPath(new URL('../..', import.meta.url)),
  envFile: false,
  server: { host: '127.0.0.1', port: 0, watch: null, hmr: false },
})
after(() => server.close())
await server.listen()
const baseURL = server.resolvedUrls.local[0]
const browser = await chromium.launch({ channel: 'chrome' })
after(() => browser.close())

const past = 1704085200
const active = 1704121200
const totals = { input_tokens: 42, cached_tokens: 0, output_tokens: 0, thinking_tokens: 0, request_count: 1, est_cost_usd: 1 }
async function dashboard(t, { summary, trend, refills = [], incomplete = false } = {}) {
  const page = await browser.newPage({ baseURL })
  t.after(() => page.close())
  page.setDefaultTimeout(5000)
  let current = active
  const requests = []
  await page.route('**/*', route => {
    const url = new URL(route.request().url())
    if (url.origin !== new URL(baseURL).origin) return route.abort()
    if (url.pathname === '/healthz') return route.fulfill({ json: { status: 'ok' } })
    if (url.pathname === '/api/v1/auth/me') return route.fulfill({ json: { id: 1, role: 'member', name: '测试' } })
    if (!url.pathname.startsWith('/api/')) return route.continue()
    if (!url.pathname.startsWith('/api/v1/dashboard/')) return route.abort()
    requests.push(url.pathname.split('/').pop() + url.search)
    const { range, cycle: cursor } = Object.fromEntries(url.searchParams)
    const end = cursor ? Number(cursor) : current
    const cycle = range === '30d' ? undefined : {
      start: end - (range === '5h' ? 18000 : 604800), end, current: end === current,
      previous: end === past ? null : past, next: end === current ? null : current,
      incomplete, used_pct: end === active ? 42 : 81, refills,
    }
    const json = url.pathname.endsWith('/summary')
      ? { probe_status: { last_seen_at: null }, quota_pools: [], members: [], visibility_mode: 'transparent', ...summary }
      : { totals, by_source: [], by_model: [], by_device: [], time_series: [], trend }
    return route.fulfill({ json: { ...json, range, cycle } })
  })
  await page.goto('/')
  await page.getByText('累计消耗 42%').waitFor()
  return { page, requests, rollover: () => { current = 1704164400 } }
}

test('overview filters follow the live pools and stay with usage statistics on mobile', async t => {
  const { page } = await dashboard(t, { summary: { quota_pools: [{
    pool_name: 'Gemini', captured_at: active - 600, remaining_5h_pct: 20, remaining_7d_pct: 45,
    reset_5h_at: active, reset_7d_at: active + 86400,
  }] } })
  await page.setViewportSize({ width: 390, height: 844 })
  const balance = page.getByRole('progressbar', { name: '7 天剩余额度' })
  const filter = page.getByRole('combobox', { name: '额度池' })
  const cycle = page.getByRole('heading', { name: 'Gemini · 本轮 5h' })
  assert.ok((await balance.boundingBox()).y < (await filter.boundingBox()).y)
  assert.ok((await filter.boundingBox()).y < (await cycle.boundingBox()).y)
  await filter.selectOption('claude')
  await page.getByRole('heading', { name: 'Claude & GPT · 本轮 5h' }).waitFor()
  assert.equal(await balance.getAttribute('aria-valuenow'), '45')
})

test('live quota disclosures stay open while changing filters, loading history and retrying a failed cycle', async t => {
  const pool = {
    pool_name: 'Claude & GPT', captured_at: active - 600, source_device_id: null,
    remaining_5h_pct: 35, reset_5h_at: active, remaining_7d_pct: 75, reset_7d_at: active + 86400,
  }
  const { page } = await dashboard(t, { summary: { quota_pools: [pool] } })
  await page.getByText('Claude & GPT', { exact: false }).filter({ hasText: '5 小时剩余' }).click()
  await page.getByRole('button', { name: '展开', exact: true }).click()
  const spark = page.getByRole('button', { name: 'Claude & GPT 5 小时额度走势图' })
  await spark.click()
  async function checkOpen() {
    assert.ok(await page.getByText('5 小时标准混合容量').isVisible(), 'capacity details stay visible')
    assert.equal(await spark.getAttribute('aria-expanded'), 'true')
  }
  const fail = Promise.withResolvers()
  await page.route('**/dashboard/summary?*', async route => {
    await fail.promise
    await route.fulfill({ status: 400, json: { error: 'unknown quota cycle' } })
  }, { times: 1 })
  await page.getByRole('button', { name: '上一轮' }).click()
  await page.getByText('正在加载…').waitFor()
  try {
    await checkOpen()
    assert.equal(await page.getByRole('heading', { name: /本轮 5h|成员用量对比/ }).count(), 0)
  } finally {
    fail.resolve()
  }
  await page.getByRole('alert').waitFor()
  await checkOpen()
  assert.equal(await page.getByRole('heading', { name: /本轮 5h|成员用量对比/ }).count(), 0)
  pool.remaining_5h_pct = 30
  await page.getByRole('button', { name: '重试' }).click()
  await page.getByText('累计消耗 81%').waitFor()
  await checkOpen()
  assert.equal(await page.getByRole('progressbar', { name: '5 小时剩余额度' }).getAttribute('aria-valuenow'), '30')
  await page.getByLabel('额度池').selectOption('claude')
  await page.getByRole('heading', { name: 'Claude & GPT · 本轮 5h' }).waitFor()
  await checkOpen()
  await page.getByRole('radio', { name: '本轮 7d' }).check()
  await page.getByRole('heading', { name: 'Claude & GPT · 本轮 7d' }).waitFor()
  await checkOpen()
})

test('overview expires the session when a refreshed summary belongs to another viewer', async t => {
  const summary = { members: [{ member_id: 1, member_name: '测试', is_self: true, totals }] }
  const { page } = await dashboard(t, { summary })
  summary.members = [{ member_id: 2, member_name: '另一账号', is_self: true, totals }]
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  await page.getByText(/另一账号|会话已失效/).waitFor()
  assert.ok(await page.getByText('会话已失效，请重新登录').isVisible())
  assert.equal(await page.getByText(/实时共享池限额|另一账号/).count(), 0)
})

for (const elapsed of [7200, 3600]) {
  test(`refill focus ${elapsed === 3600 ? 'at the live edge' : 'inside the window'} follows refreshes until manual zoom`, async t => {
    const start = active - 18000
    const trend = {
      viewer_id: 1, visibility_mode: 'transparent', start, end: start + elapsed,
      base_seconds: 300, sample_seconds: 300, stale_seconds: 900, usage: [], history: [],
      unassigned: { tokens: 0, requests: 0, usd: null, partial: false },
    }
    const { page } = await dashboard(t, { trend, refills: [{ at: start + 3600, added_pct: 30 }] })
    await page.getByRole('link', { name: '我的明细' }).click()
    const refill = page.getByRole('button', { name: /查看补满后/ })
    const zoom = page.getByRole('button', { name: '缩放设置' })
    assert.equal(await zoom.getAttribute('aria-expanded'), 'false')
    assert.equal(await page.getByRole('slider').count(), 0)
    await refill.click()
    assert.equal(await refill.getAttribute('aria-pressed'), 'true')
    await zoom.click()
    const left = page.getByRole('slider', { name: '视窗开始' })
    const right = page.getByRole('slider', { name: '视窗结束' })
    async function refresh(seconds) {
      trend.end = start + seconds
      await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
      await right.and(page.locator(`[max="${seconds}"]`)).waitFor()
    }
    await refresh(10800)
    assert.equal(await left.inputValue(), '3600')
    assert.equal(await right.inputValue(), '10800')
    await page.getByRole('button', { name: '放大' }).click()
    await refresh(14400)
    assert.equal(await left.inputValue(), '5400')
    assert.equal(await right.inputValue(), '9000')
  })
}

test('moving forward into the active cycle follows it on subsequent refreshes', async t => {
  const { page, requests, rollover } = await dashboard(t)
  await page.getByRole('button', { name: '上一轮' }).click()
  await page.getByText('累计消耗 81%').waitFor()
  await page.getByRole('button', { name: '下一轮' }).click()
  await page.getByText('累计消耗 42%').waitFor()
  rollover()
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')))
  await page.getByText('累计消耗 81%').waitFor()
  assert.equal(requests.at(-1), 'summary?range=5h&pool=gemini')
})

test('member comparisons fit narrow screens without scrolling and keep desktop columns', async t => {
  const usage = { ...totals, request_count: 1842, input_tokens: 120000, cached_tokens: 80000, est_cost_usd: 123.45 }
  const { page } = await dashboard(t, { summary: { members: [
    { member_id: 1, member_name: '测试成员甲', is_self: true, totals: usage },
    { member_id: null, member_name: null, is_self: false, totals: { ...usage, partial: true } },
  ] } })
  const comparison = page.getByRole('region', { name: '成员用量对比' })
  const cells = comparison.locator('tbody tr').first().locator('td')
  const bounds = () => cells.evaluateAll(list => list.map(el => el.getBoundingClientRect().toJSON()))
  assert.equal(new Set((await bounds()).map(cell => cell.top)).size, 1)
  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 700 })
    const boxes = await bounds()
    assert.equal(boxes.length, 4)
    assert.ok(boxes.every(box => box.left >= 0 && box.right <= width && box.height > 0))
    assert.equal(new Set(boxes.map(cell => cell.top)).size, 2)
    assert.ok(await comparison.locator('td').evaluateAll(list => list.every(el => el.scrollWidth <= el.clientWidth)))
    assert.equal(await cells.nth(2).textContent(), '$123.45 (50%)')
    assert.equal(await cells.last().textContent(), '40%')
  }
})

test('mobile details show the live refill and chart in the first viewport', async t => {
  const start = active - 18000
  const { page } = await dashboard(t, {
    refills: [{ at: start + 3600, added_pct: 30 }], incomplete: true,
    trend: {
      viewer_id: 1, visibility_mode: 'transparent', start, end: active - 120,
      base_seconds: 300, sample_seconds: 300, stale_seconds: 900, usage: [], history: [],
      unassigned: { tokens: 0, requests: 0, usd: null, partial: false },
    },
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('link', { name: '我的明细' }).click()
  const chart = page.locator('.plot-surface i')
  await chart.waitFor({ state: 'attached' })
  const box = await chart.boundingBox()
  assert.ok(box.y + box.height <= 844, 'chart ends at ' + (box.y + box.height))
  await page.getByRole('radio', { name: '本轮 7d' }).check()
  await page.getByRole('combobox', { name: '额度池' }).selectOption('claude')
  await page.getByRole('heading', { name: 'Claude & GPT · 本轮 7d' }).waitFor()
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390)
})

test('mobile cycle navigation fits on one row without horizontal scrolling', async t => {
  const { page } = await dashboard(t)
  await page.setViewportSize({ width: 320, height: 700 })
  await page.getByRole('button', { name: '上一轮' }).click()
  await page.getByRole('button', { name: '回到当前' }).waitFor()
  const controls = await page.getByRole('button', { name: /^(上一轮|下一轮|回到当前)$/ }).all()
  const boxes = await Promise.all(controls.map(button => button.boundingBox()))
  assert.equal(boxes.length, 3)
  assert.ok(boxes.every(box => box.y === boxes[0].y && box.height >= 44))
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
})

test('overview and details share cycle selection; changing pool or range drops the cursor', async t => {
  const { page, requests } = await dashboard(t)
  await page.getByRole('button', { name: '上一轮' }).click()
  await page.getByText('累计消耗 81%').waitFor()
  await page.getByRole('link', { name: '我的明细' }).click()
  await page.getByRole('heading', { name: /我的用量/ }).waitFor()
  assert.equal(requests.at(-1), 'me?range=5h&pool=gemini&cycle=1704085200')
  await page.getByRole('combobox', { name: '额度池' }).selectOption('claude')
  await page.getByText('累计消耗 42%').waitFor()
  assert.equal(requests.at(-1), 'me?range=5h&pool=claude')
  await page.getByRole('button', { name: '上一轮' }).click()
  await page.getByText('累计消耗 81%').waitFor()
  await page.getByRole('radio', { name: '本轮 7d' }).check()
  await page.getByText('累计消耗 42%').waitFor()
  assert.equal(requests.at(-1), 'me?range=7d&pool=claude')
})
