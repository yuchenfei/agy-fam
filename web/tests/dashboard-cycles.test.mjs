import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  plugins: [{
    name: 'dashboard-cycle-fixture',
    enforce: 'pre',
    resolveId: (id) => id === './ui' ? 'virtual:loaded-ui' : undefined,
    load: (id) => id === 'virtual:loaded-ui' ? `
      export * from '/src/ui.tsx'
      export const resource = {}
      export const useResource = () => resource
    ` : undefined,
  }],
  optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())
const { Overview, MyDetails } = await vite.ssrLoadModule('/src/dashboard.tsx')
const { resource } = await vite.ssrLoadModule('virtual:loaded-ui')
const summary = { probe_status: { last_seen_at: null }, quota_pools: [], members: [], visibility_mode: 'transparent' }
const totals = { input_tokens: 0, cached_tokens: 0, output_tokens: 0, request_count: 0, est_cost_usd: 0 }
const details = { totals, by_source: [], by_model: [], by_device: [], time_series: [] }
const past = {
  start: 1704067200, end: 1704085200, previous: null, next: 1704121200,
  current: false, incomplete: false, used_pct: 74, refills: [],
}
function render(page, cycle, props = {}) {
  resource.data = { ...(page === Overview ? summary : details), cycle }
  return renderToStaticMarkup(createElement(page, { range: '5h', ...props }))
}

test('both pages identify the historical pool and official cycle dates', () => {
  for (const page of [Overview, MyDetails]) {
    const markup = render(page, past, { pool: 'claude' })
    assert.match(markup, /Claude &amp; GPT.*历史.*5h/)
    assert.match(markup, /datetime="2024-01-01T00:00:00.000Z"/i)
    assert.match(markup, /datetime="2024-01-01T05:00:00.000Z"/i)
  }
})

test('cumulative usage includes each dated refill while latest usage excludes them all', () => {
  const markup = render(MyDetails, {
    ...past, used_pct: 154.5,
    refills: [{ at: 1704070800, added_pct: 63 }, { at: 1704078000, added_pct: 70.5 }],
  })
  const text = markup.replace(/<[^>]*>/g, '')
  assert.match(text, /累计消耗 154\.5%（含补满 \+133\.5%）/)
  assert.match(text, /最近补满后消耗 21%/)
  assert.match(markup, /2024-01-01T01:00:00.*补满 \+63%.*2024-01-01T03:00:00.*补满 \+70\.5%/)
})

test('my trend is restricted to the selected pool', () => {
  resource.data = {
    ...details, cycle: past,
    trend: {
      viewer_id: 1, visibility_mode: 'transparent', start: past.start, end: past.end,
      base_seconds: 300, sample_seconds: 300, stale_seconds: 900, usage: [], history: [],
      unassigned: { tokens: 0, requests: 0, usd: null, partial: false },
    },
  }
  const markup = renderToStaticMarkup(createElement(MyDetails, { viewerId: 1, range: '5h', pool: 'claude' }))
  assert.match(markup, /<h3>Claude &amp; GPT<\/h3>/)
  assert.doesNotMatch(markup, /Gemini/)
})

test('incomplete current cycles flag missing data and distinguish official deadline from usage so far', () => {
  const markup = render(MyDetails, { ...past, current: true, next: null, incomplete: true, used_pct: null })
  assert.match(markup, /数据不完整.*采样不足.*可能漏记补满/)
  assert.match(markup, /官方截止.*2024-01-01T05:00:00/)
  assert.match(markup, /统计至当前/)
  assert.match(markup, /累计消耗 —/)
})

test('idle current cycle has no fabricated time range and still offers the previous cycle', () => {
  const markup = render(MyDetails, {
    ...past, current: true, previous: past.end, next: null, start: null, end: null, used_pct: null,
  })
  assert.match(markup, /空闲/)
  assert.doesNotMatch(markup, /<time|1970|完整范围/)
  assert.match(markup, /<button(?![^>]*disabled)[^>]*>上一轮<\/button>/)
})

test('historical navigation offers only known neighbors and always has a route back to current', () => {
  const first = render(Overview, past)
  assert.match(first, /<button[^>]*disabled[^>]*>上一轮<\/button>/)
  assert.match(first, /<button(?![^>]*disabled)[^>]*>下一轮<\/button>/)
  for (const markup of [first, render(Overview, { ...past, next: null })]) {
    assert.match(markup, /<button(?![^>]*disabled)[^>]*>回到当前<\/button>/)
  }
  assert.doesNotMatch(render(Overview, { ...past, next: null }), /<button(?![^>]*disabled)[^>]*>下一轮<\/button>/)
})

test('dashboard filters offer the two independent pools and only the two cycle windows and 30 days', async () => {
  const { DashboardFilters } = await vite.ssrLoadModule('/src/dashboard.tsx')
  const markup = renderToStaticMarkup(createElement(DashboardFilters, { range: '5h', pool: 'gemini' }))
  assert.match(markup, /<select aria-label="额度池".*selected="">Gemini.*Claude &amp; GPT/)
  assert.equal(markup.match(/type="radio"/g)?.length, 3)
  assert.match(markup, /checked="".*本轮 5h.*本轮 7d.*近 30 天/)
})

test('idle cycles suppress member comparisons, charts and zero totals on both pages', () => {
  const idle = { ...past, current: true, previous: past.end, next: null, start: null, end: null, used_pct: null }
  assert.doesNotMatch(render(Overview, idle), /成员用量对比|累计消耗/)
  resource.data = { ...details, cycle: idle, trend: { viewer_id: 1, start: 0, end: 0 } }
  const markup = renderToStaticMarkup(createElement(MyDetails, { range: '5h', viewerId: 1 }))
  assert.match(markup, /空闲/)
  assert.doesNotMatch(markup, /趋势|调用|按模型|按设备|按采集源|累计消耗|\$0/)
})

test('30 days identifies the filtered comparison separately from live quota cards and has no cycle buttons', () => {
  const markup = render(Overview, undefined, { range: '30d', pool: 'claude' })
  assert.match(markup, /实时.*成员用量对比.*Claude &amp; GPT.*近 30 天/)
  assert.doesNotMatch(markup, /上一轮|下一轮|回到当前|官方截止/)
})
