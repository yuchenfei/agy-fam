import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  configFile: false,
  optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())
const { restore, fit, automatic, aggregate, sum, quota, reduceLine, axisTime } = await vite.ssrLoadModule('/src/trends.ts')

const { Trends } = await vite.ssrLoadModule('/src/TrendsPanel.tsx')
const render = (props) => renderToStaticMarkup(createElement(Trends, props))
const trend = {
  viewer_id: 1, visibility_mode: 'transparent', start: 0, end: 18000,
  base_seconds: 300, sample_seconds: 360, stale_seconds: 1800,
  usage: [], history: [], unassigned: { tokens: 0, requests: 0, usd: 0, partial: false },
}

test('a selected pool limits the plot, member legend and readings even on the 30-day view', () => {
  const data = {
    ...trend, end: 2592000, base_seconds: 21600,
    usage: [
      { at: 2591900, pool: 'Gemini', member_id: 2, is_self: false, member_name: '成员乙', model: null,
        amount: { tokens: 100, requests: 1, usd: null, partial: false } },
      { at: 2591900, pool: 'Claude & GPT', member_id: 1, is_self: true, member_name: '成员甲', model: 'gpt-test',
        amount: { tokens: 120, requests: 1, usd: 1.25, partial: false } },
    ],
  }
  const markup = render({ data, range: '30d', pool: 'Claude & GPT' })
  assert.match(markup, /Claude &amp; GPT 合计 <span[^>]+>\$1\.25/)
  assert.doesNotMatch(markup, /Gemini|成员乙|缺价用量/)
  assert.match(markup, /每柱 1 天/)
})

const cycle = {
  start: null, end: null, current: true, previous: 9000, next: null,
  incomplete: false, used_pct: null, refills: [],
}

test('an idle cycle has no fabricated time window or chart navigation', () => {
  const html = render({ pool: 'Gemini', range: '5h', cycle, data: { ...trend, start: 18000 } })
  assert.match(html, /暂无.*趋势/)
  assert.doesNotMatch(html, /视窗开始|上一柱|NaN/)
})

test('a short live cycle reads through the last real second, not the next whole bucket or official deadline', () => {
  const data = {
    ...trend, end: 72, stale_seconds: 180,
    history: [{ pool_name: 'Gemini', at: 60, remaining_5h_pct: 80, remaining_7d_pct: 40,
      reset_5h_at: 18000, reset_7d_at: 604800 }],
  }
  const html = render({ data, pool: 'Gemini', range: '5h', cycle: { ...cycle, start: 0, end: 18000, used_pct: 20 } })
  const end = new Date(72000).toLocaleString('zh-CN', { hour12: false })
  assert.ok(html.includes(` – ${end} · 1 分 12 秒 · 等效费用 USD`))
  assert.match(html, /5h 80%/)
  assert.doesNotMatch(html, /过期/)
})

test('the initial readout is collapsed with a keyboard alternative to tapping a bar', () => {
  const html = render({ pool: 'Gemini', range: '5h', data: trend })
  const toggle = html.match(/<button([^>]*)>分时明细<\/button>/)
  assert.ok(toggle, 'missing keyboard access to bar details')
  assert.match(toggle[1], /aria-expanded="false"/)
  const readoutId = toggle[1].match(/aria-controls="([^"]+)"/)[1]
  const region = html.match(/<div[^>]*aria-label="完整分时明细"[^>]*>/)[0]
  assert.ok(region.includes(`id="${readoutId}"`))
  assert.match(region, /hidden=""/)
  assert.match(html, /上一柱.*下一柱.*Gemini 合计/)
  assert.match(html, /点击柱.*双指/)
  assert.doesNotMatch(html, /title="[^"]*Ctrl/)
})

test('the partial last bar is centred inside the cycle, aligned with the quota point', () => {
  const bars = aggregate([], 100, 420, 300)
  assert.deepEqual(bars.map((bin) => bin.center), [250, 410])
  assert.deepEqual(quota([], 100, 420, 300, 360).usageLine, [[250, null], [410, null]])
})

test('only the three main selectors are exposed until the zoom settings are expanded', () => {
  const html = render({ pool: 'Gemini', range: '5h', data: trend })
  const toggle = html.match(/<button([^>]*)>缩放设置<\/button>/)
  assert.ok(toggle, 'missing zoom disclosure')
  assert.match(toggle[1], /aria-expanded="false"/)
  const panelId = toggle[1].match(/aria-controls="([^"]+)"/)[1]
  const panel = html.match(/<section([^>]*)>([\s\S]*?)<\/section>/)
  assert.ok(panel[1].includes(`id="${panelId}"`))
  assert.match(panel[1], /hidden=""/)
  assert.match(panel[2], /每柱粒度.*放大.*缩小.*视窗开始.*视窗结束/)
  const main = html.replace(panel[0], '')
  assert.match(main, /用量指标.*分组.*额度视角/)
  assert.doesNotMatch(main, /重置缩放|每柱粒度|视窗开始|视窗结束/)
})

test('short cycles keep both zoom handles at the real bounds until at least six columns fit', () => {
  const html = render({ pool: 'Gemini', range: '7d', data: { ...trend, base_seconds: 3600 } })
  const handles = html.match(/<input[^>]+type="range"[^>]*>/g)
  assert.equal(handles.length, 2)
  for (const handle of handles) {
    assert.match(handle, /disabled=""/)
    assert.match(handle, /max="18000"/)
  }
  assert.match(html, /<button disabled="">放大/)
})

test('current and historical plots offer a time-stamped jump for each refill in the selected cycle', () => {
  const refills = [{ at: 1080, added_pct: 64.5 }, { at: 17990, added_pct: 20 }]
  for (const current of [false, true]) {
    const html = render({
      pool: 'Gemini', range: '5h', data: current ? { ...trend, end: 17995 } : trend,
      cycle: { ...cycle, start: 0, end: 18000, current, refills, used_pct: 120 },
    })
    assert.equal(html.match(/<button[^>]+aria-label="查看补满后/g)?.length, 2)
    const time = new Date(1080000).toLocaleString('zh-CN', { hour12: false })
    assert.ok(html.includes(`查看补满后 ${time} · +64.5%`))
    assert.match(html, /补满后 [^"]+ · \+20%/)
  }
})

test('adjacent refills have separate visible time and percentage buttons above the plot', () => {
  const start = new Date(2025, 0, 1, 9).getTime() / 1000
  const end = start + 18000
  const refills = [{ at: start + 1080, added_pct: 64.5 }, { at: start + 1140, added_pct: 20 }]
  const html = render({
    pool: 'Gemini', range: '5h', data: { ...trend, start, end },
    cycle: { ...cycle, start, end, refills },
  })
  const events = html.match(/aria-label="补满事件"[^>]*>(.*?)<\/div>/)?.[1]
  assert.ok(events, 'missing refill events')
  assert.ok(html.indexOf(events) < html.indexOf('<h3>Gemini'))
  const buttons = [...events.matchAll(/<button[^>]*>(.*?)<\/button>/g)].map((match) => match[1])
  assert.deepEqual(buttons, ['补满 09:18 +64.5%', '补满 09:19 +20%'])
  assert.doesNotMatch(html, /点击图中/)
})

test('only the selected quota duration labels the confirmed refill in the chart readout', () => {
  const history = [
    { pool_name: 'Gemini', at: 120, remaining_5h_pct: 40, reset_5h_at: 18000, remaining_7d_pct: 40, reset_7d_at: 604800 },
    { pool_name: 'Gemini', at: 480, remaining_5h_pct: 100, reset_5h_at: 18000, remaining_7d_pct: 100, reset_7d_at: 604800 },
  ]
  for (const [range, other, end, base_seconds] of [['5h', '7d', 18000, 300], ['7d', '5h', 604800, 3600]]) {
    const html = render({
      pool: 'Gemini', range, data: { ...trend, end: 500, history, base_seconds },
      cycle: { ...cycle, start: 0, end, refills: [{ at: 480, added_pct: 60 }] },
    })
    assert.match(html, new RegExp(`${range} 100%[^<]* · 补满`))
    assert.doesNotMatch(html, new RegExp(`${other} 100%[^<]* · 补满`))
  }
})

test('refill jumps explain why a bar spanning a refill still reports its whole bucket', () => {
  const html = render({
    pool: 'Gemini', range: '5h', data: trend,
    cycle: { ...cycle, start: 0, end: 18000, refills: [{ at: 880, added_pct: 40 }] },
  })
  assert.match(html, /跨补满的柱按整柱统计/)
})

test('a sub-minute zoom shows seconds on the time axis', () => {
  const label = axisTime(30)
  assert.match(label(10), /:10$/)
  assert.match(label(15), /:15$/)
})

test('a refill in the final seconds keeps the crossing bar visible with its original bucket total', () => {
  const amount = { tokens: 15, requests: 1, usd: 0.5, partial: false }
  const usage = [{ at: 300, member_id: 1, is_self: true, model: 'test', pool: 'Gemini', amount }]
  const [first, last] = aggregate(usage, 0, 600, 300, 590)
  assert.equal(first.center, 150)
  assert.equal(last.center, 595)
  assert.equal(last.at, 300)
  assert.deepEqual(last.total, amount)
})

const hour = 3600,
  day = 24 * hour
for (const [range, length, thresholds, widths] of [
  ['5h', 5 * hour, [hour, 3 * hour], [300, 600, 900]],
  ['7d', 7 * day, [day, 2 * day, 4 * day], [hour, 2 * hour, 3 * hour, 6 * hour]],
  ['30d', 30 * day, [7 * day, 15 * day], [6 * hour, 12 * hour, day]],
]) {
  test(range + ' strict automatic cutoffs and six-column minimum around center', () => {
    thresholds.forEach((t, i) => {
      assert.equal(automatic(range, t - 1), widths[i])
      assert.equal(automatic(range, t), widths[i])
      assert.equal(automatic(range, t + 1), widths[i + 1])
    })
    assert.deepEqual(fit(length, 0, 1, widths[0]), [0, 6 * widths[0]])
    for (const w of widths) {
      assert.deepEqual(fit(length, length / 2, 1, w), [length / 2 - 3 * w, length / 2 + 3 * w])
      assert.deepEqual(fit(length, length, 1, w), [length - 6 * w, length])
    }
  })
}

test('every width conserves both dimensions, with anchored boundaries and inclusive end', () => {
  const amount = { tokens: 10, requests: 1, usd: 0.125, partial: false }
  for (const [length, widths] of [
    [18000, [300, 600, 900]],
    [7 * day, [hour, 2 * hour, 3 * hour, 6 * hour]],
    [30 * day, [6 * hour, 12 * hour, day]],
  ]) {
    for (const w of widths) {
      const usage = [0, w - 1, w, length].map((offset, i) => ({
        at: 17 + offset,
        is_self: i < 2,
        member_id: i < 2 ? 1 : i,
        model: i < 2 ? 'm' + i : null,
        amount: i === 1 ? { ...amount, usd: null } : amount,
      }))
      const bins = aggregate(usage, 17, 17 + length, w)
      assert.equal(bins[0].total.tokens, 20)
      assert.equal(bins[0].total.partial, true)
      assert.equal(bins[1].total.requests, 1)
      assert.equal(bins.at(-1).total.requests, 1)
      for (const dimension of ['members', 'models']) {
        assert.deepEqual(sum(bins.flatMap((b) => [...b[dimension].values()])), {
          tokens: 40,
          requests: 4,
          usd: 0.375,
          partial: true,
        })
      }
    }
  }
})

const point = (at, value, reset = null) => ({ at, value, reset })
test('a confirmed same-deadline refill leaves consumption unobserved only across its jump', () => {
  const samples = [point(0, 60, 18000), point(300, 40, 18000), point(600, 100, 18000),
    point(900, 93, 18000), point(1200, 93.4, 18000)]
  const refills = [{ at: 600, added_pct: 60 }]
  const fine = quota(samples, 0, 1200, 300, 300, 750, refills)
  assert.deepEqual(fine.usageLine, [[150, 20], [450, null], [750, 7], [1050, 0]])
  assert.deepEqual(fine.bins.map((bin) => bin.covered), [300, 0, 300, 300])
  const coarse = quota(samples, 0, 1200, 1200, 300, 750, refills)
  assert.equal(coarse.bins[0].used, 27)
  assert.equal(coarse.bins[0].covered, 900)
  assert.equal(coarse.bins[0].reset, false)
})

test('at a column boundary the refill label follows the event while the preceding jump stays unobserved', () => {
  const q = quota([point(0, 40, 18000), point(300, 100, 18000), point(600, 90, 18000)],
    0, 600, 300, 300, 750, [{ at: 300, added_pct: 60 }])
  assert.deepEqual(q.bins.map(({ used, refill }) => [used, refill]), [[null, false], [10, true]])
})

test('six-minute probe drops yield twelve consecutive five-point buckets', () => {
  const samples = Array.from({ length: 11 }, (_, i) => point(i * 360, 100 - i * 6))
  const { bins } = quota(samples, 0, 3600, 300, 360)
  assert.deepEqual(
    bins.map((b) => b.used),
    Array(12).fill(5),
  )
  assert.equal(
    bins.reduce((n, b) => n + b.used, 0),
    60,
  )
})

test('duplicates, resets, nulls and offline intervals break coverage independently', () => {
  const q = quota(
    [
      point(-5, 90),
      point(5, 10),
      point(5, 80),
      point(15, 80, 20),
      point(20, 50),
      point(25, 90),
      point(30, null),
      point(35, 80),
      point(61, 10),
      point(86, 0),
    ],
    0,
    100,
    10,
    10,
  )
  assert.deepEqual(
    q.bins.map((b) => b.used),
    [5, 0, null, null, null, null, 3.6, 4, 2.4, null],
  )
  assert.ok(q.bins[2].reset && q.bins[4].gap)
  assert.ok(q.line.some(([t, v]) => t > 35 && t < 61 && v === null))
  assert.equal(q.bins[8].covered, 6)
  assert.equal(quota([point(-5, 20), point(15, 0)], 0, 10, 10, 10).bins[0].used, 10)
  assert.equal(quota([point(0, 100), point(5, 0), point(6, 100), point(10, 0)], 0, 10, 10, 10).bins[0].used, 200)
})

test('sampling retains endpoints, extrema, resets and isolated observations', () => {
  const line = Array.from({ length: 500 }, (_, i) => [i, 70])
  for (const [i, v] of [
    [7, 0],
    [12, 100],
    [18, 50],
    [21, null],
    [23, null],
  ])
    line[i][1] = v
  const reduced = reduceLine(line, 10, new Set([132]))
  assert.ok(reduced.some(([at]) => at === 131) && reduced.some(([at]) => at === 132))
  assert.ok(reduced.length < 100)
  for (const i of [0, 7, 12, 18, 19, 20, 21, 22, 23, 24, 499]) assert.ok(reduced.some((p) => p[0] === i))
})

test('a gap straddling a coarse boundary separates two partially covered estimates', () => {
  const q = quota([point(0, 100), point(40, 90), point(160, 80), point(200, 70)], 0, 200, 100, 20)
  assert.deepEqual(q.usageLine, [
    [50, 10],
    [100, null],
    [150, 10],
  ])
})

test('minor rolling recovery does not reset or break consumption line, and a brief reset on a coarse boundary keeps continuity', () => {
  // Same reset window with a slight upward bounce (+0.4%) counts as 0 consumption without breaking coverage.
  const q1 = quota(
    [point(0, 95, 18000), point(300, 93.5, 18000), point(600, 93.9, 18000), point(900, 92.9, 18000)],
    0,
    900,
    300,
    300,
  )
  assert.deepEqual(
    q1.bins.map((b) => Number(b.used.toFixed(1))),
    [1.5, 0, 1],
  )
  assert.equal(q1.bins.some((b) => b.reset), false)
  assert.equal(q1.usageLine.some(([, v]) => v === null), false)

  // A genuine 5-minute reset straddling a 1-hour boundary does not break the coarse consumption line.
  const q2 = quota(
    [
      point(0, 80, 3600),
      point(1800, 60, 3600),
      point(3500, 40, 3600),
      point(3700, 100, 21600),
      point(5400, 85, 21600),
      point(7200, 70, 21600),
    ],
    0,
    7200,
    3600,
    300,
    1800,
  )
  assert.equal(q2.bins[1].reset, true)
  assert.deepEqual(q2.usageLine, [
    [1800, 40],
    [5400, 30],
  ])
})

test('refresh preserves absolute selection, shifts out-of-range windows without changing width and follows the live range', () => {
  assert.deepEqual(restore(130, 1130, [300, 900], 450), [170, 770, 320])
  assert.deepEqual(restore(130, 1130, [100, 700], 105), [0, 600, 0])
  assert.deepEqual(restore(130, 1130, null, 450), [0, 1000, 320])
  assert.deepEqual(restore(130, 1130, null, null), [0, 1000, 1000])
})

test('empty USD is zero, unpriced usage stays unknown', () => {
  assert.equal(sum([]).usd, 0)
  assert.equal(sum([{ tokens: 1, requests: 1, usd: null, partial: false }]).usd, null)
})
