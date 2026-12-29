import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  // Static rendering skips effects. Supply the loaded API response synchronously.
  plugins: [{
    name: 'dashboard-fixture',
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

const { Tokens, Cost } = await vite.ssrLoadModule('/src/ui.tsx')
const { Overview, MyDetails } = await vite.ssrLoadModule('/src/dashboard.tsx')
const { QuotaCards } = await vite.ssrLoadModule('/src/QuotaCards.tsx')
const { resource } = await vite.ssrLoadModule('virtual:loaded-ui')
const render = (component, props) => renderToStaticMarkup(createElement(component, props))

test('token counts use compact units and retain exact counts on hover', () => {
  for (const value of [NaN, Infinity, -1]) {
    assert.equal(render(Tokens, { value }), '—')
  }
  for (const [value, label, exact] of [
    [999, '999', '999'],
    [1000, '1K', '1,000'],
    [1200, '1.2K', '1,200'],
    [999_994, '999.99K', '999,994'],
    [999_995, '1M', '999,995'],
    [999_999, '1M', '999,999'],
    [1_000_000, '1M', '1,000,000'],
    [12_341_234, '12.34M', '12,341,234'],
    [999_999_999, '1B', '999,999,999'],
    [1_000_000_000, '1B', '1,000,000,000'],
    [1_500_000_000, '1.5B', '1,500,000,000'],
  ]) {
    assert.equal(render(Tokens, { value }), `<span title="${exact}">${label}</span>`)
  }
})

test('costs distinguish unavailable estimates, zero and fractions of a cent', () => {
  for (const value of [null, undefined, NaN, Infinity, -Infinity, -0.5]) {
    assert.equal(render(Cost, { value }), '—')
  }
  for (const [value, label, exact] of [
    [0, '$0.00', '$0.00'],
    [0.000012, '&lt;$0.01', '$0.000012'],
    [0.01, '$0.01', '$0.01'],
    [0.1 + 0.2, '$0.30', '$0.30'],
    [12.3456, '$12.35', '$12.3456'],
  ]) {
    assert.equal(render(Cost, { value }), `<span title="${exact}（按官方 API 标价估算）">${label}</span>`)
  }
})

const totals = {
  input_tokens: 1000, cached_tokens: 150, output_tokens: 50, thinking_tokens: 10,
  request_count: 3, est_cost_usd: 1.23,
}

test('overview shows inline token and cost shares without a separate token share column', () => {
  const peer = {
    input_tokens: 3400, cached_tokens: 150, output_tokens: 50, thinking_tokens: 0,
    request_count: 2, est_cost_usd: 3.69,
  }
  const unpriced = {
    input_tokens: 1200, cached_tokens: 0, output_tokens: 0, thinking_tokens: 0,
    request_count: 1, est_cost_usd: null,
  }
  resource.data = {
    probe_status: { last_seen_at: null }, quota_pools: [], visibility_mode: 'transparent',
    members: [
      { member_id: 1, member_name: '测试成员', is_self: true, totals },
      { member_id: 2, member_name: '成员乙', is_self: false, totals: peer },
      { member_id: 3, member_name: '成员丙', is_self: false, totals: unpriced },
    ],
  }
  const markup = render(Overview, { range: '5h' })
  assert.match(markup, /等效费用/)
  assert.doesNotMatch(markup, /Token 占比/)
  assert.match(markup, /1\.2K<\/span><span class="usage-share"> \(20%\)<\/span><\/td><td>3<\/td><td><span[^>]*>\$1\.23<\/span><span class="usage-share"> \(25%\)<\/span><\/td>/)
  assert.match(markup, /3\.6K<\/span><span class="usage-share"> \(60%\)<\/span><\/td><td>2<\/td><td><span[^>]*>\$3\.69<\/span><span class="usage-share"> \(75%\)<\/span><\/td>/)
  assert.match(markup, /1\.2K<\/span><span class="usage-share"> \(20%\)<\/span><\/td><td>1<\/td><td>未知<\/td>/)
})

const pilot = { ...totals, input_tokens: 2300, request_count: 6, est_cost_usd: 4.56 }
const details = {
  range: '5h', totals,
  by_source: [{ source: 'hermes', totals }, { source: 'hermes-pilot', totals: pilot }],
  by_model: [{ model: 'family-model', totals }],
  by_device: [{ device_id: 'test', device_name: '测试设备', os: 'linux', totals }],
  time_series: [{ bucket_start: 0, totals }],
}

test('family summary, trend and breakdowns show compact counts and keep pilot usage separate', () => {
  resource.data = details
  const [family] = render(MyDetails, { range: '5h' }).split('Hermes 独立试点额度')
  assert.match(family, /我的用量 · 完整范围/)
  assert.match(family, /1\.2K<\/span> Token · 3 次调用.*\$1\.23/)
  assert.match(family, /<tr class="summary-row"><th scope="row">ALL<\/th><td><span[^>]*>1\.2K<\/span><\/td><td>3<\/td><td><span[^>]*>\$1\.23/)
  assert.doesNotMatch(family, /<details|查看时间段数据/)
  assert.equal(family.match(/>\$1\.23</g)?.length, 5)
  assert.equal(family.match(/>1\.2K</g)?.length, 5)
  assert.doesNotMatch(family, />hermes-pilot<|\$4\.56/)
})

test('pilot breakdown combines per-model rows with an ALL summary footer', () => {
  resource.data = { ...details, pilot_by_model: [
    { model: 'pilot-a', totals },
    { model: 'pilot-b', totals: { ...totals, est_cost_usd: 3.33 } },
  ] }
  const [family, card] = render(MyDetails, { range: '5h' }).split('Hermes 独立试点额度（不计入家庭池）')
  assert.doesNotMatch(family, /pilot-a|pilot-b/)
  assert.equal(card.match(/<table>/g)?.length, 1)
  assert.match(card, /pilot-a.*1\.2K.*\$1\.23.*pilot-b.*1\.2K.*\$3\.33/)
  assert.match(card, /<tr class="summary-row"><th scope="row">ALL<\/th><td><span[^>]*>2\.5K<\/span><\/td><td>6<\/td><td><span[^>]*>\$4\.56/)
})

test('old responses and empty pilot breakdowns show just the pilot totals', () => {
  for (const data of [details, { ...details, pilot_by_model: [] }]) {
    resource.data = data
    const card = render(MyDetails, { range: '5h' }).split('Hermes 独立试点额度')[1]
    assert.match(card, /2\.5K.*<td>6<\/td>.*\$4\.56/)
    assert.doesNotMatch(card, /模型/)
  }
})

test('legacy summary without history renders both quota tracks and reports known exhaustion', () => {
  const now = Math.floor(Date.now() / 1000)
  resource.data = {
    probe_status: { last_seen_at: now, stale_after_minutes: 30 }, members: [],
    quota_pools: [{ pool_name: 'Gemini', captured_at: now, remaining_5h_pct: 0, reset_5h_at: null,
      remaining_7d_pct: 75, reset_7d_at: now + 86400 }],
  }
  const markup = render(Overview, { range: '30d' })
  assert.equal(markup.match(/role="progressbar"/g)?.length, 2)
  assert.equal(markup.match(/隐藏走势图/g)?.length, 1)
  assert.equal(markup.match(/暂无数据/g)?.length, 2)
  assert.match(markup, /aria-valuenow="0"/)
  assert.match(markup, /已耗尽/)
  assert.match(markup, /匀速应剩余/)
})

test('live quota heading keeps the probe status and trend toggle without a filter disclaimer', () => {
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: null, stale_after_minutes: 30 }, quota_pools: [],
  } })
  assert.match(markup, /实时共享池限额.*尚未收到探针心跳.*aria-pressed="true">隐藏走势图/)
  assert.doesNotMatch(markup, /不随统计筛选变化/)
})

test('live quota shows Gemini first and keeps Claude & GPT balances visible in a closed disclosure', () => {
  const pool = { captured_at: 300, reset_5h_at: null, reset_7d_at: null }
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: null, stale_after_minutes: 30 },
    quota_pools: [
      { ...pool, pool_name: 'Claude & GPT', remaining_5h_pct: 0, remaining_7d_pct: 72 },
      { ...pool, pool_name: 'Gemini', remaining_5h_pct: 45, remaining_7d_pct: 67 },
    ],
  } })
  const [primary, secondary] = markup.split(/<details(?:\s[^>]*)?>/)
  assert.match(primary, /实时.*Gemini.*aria-valuenow="45".*aria-valuenow="67"/)
  assert.doesNotMatch(markup, /<details[^>]*\bopen\b/)
  assert.match(secondary.split('</summary>')[0], /Claude &amp; GPT.*5 小时剩余.*0\.0%.*7 天剩余.*72\.0%/)
  assert.match(secondary, /<\/summary>.*aria-valuenow="0".*aria-valuenow="72".*等效容量推算.*<\/details>/)
})

test('live windows count consumption across refills independently from the selected history', () => {
  const now = Math.floor(Date.now() / 1000)
  const markup = render(QuotaCards, { data: {
    cycle: { current: false, used_pct: 90, refills: [] },
    probe_status: { last_seen_at: now, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: now,
      remaining_5h_pct: 60, reset_5h_at: now + 3600, remaining_7d_pct: 75, reset_7d_at: now + 86400,
      refills_5h: [{ at: now - 3600, added_pct: 80 }, { at: now - 1800, added_pct: 10 }],
    }],
  } })
  const [short, week] = markup.split('7 天剩余</b>')
  assert.match(short, /累计消耗 130\.0%.*补满 2 次 · 赠额 \+90\.0%.*最近补满后消耗 40\.0%/)
  assert.match(week, /累计消耗 25\.0%/)
  assert.doesNotMatch(week, /赠额|最近补满后消耗/)
})

test('live balances can rebound before a refill is confirmed without losing consumption', () => {
  const now = Math.floor(Date.now() / 1000)
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: now, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: now,
      remaining_5h_pct: 100, reset_5h_at: now + 3600, used_5h_pct: 80,
      remaining_7d_pct: 100, reset_7d_at: now + 86400, used_7d_pct: 115,
      refills_7d: [{ at: now - 86400, added_pct: 70 }],
    }],
  } })
  const [short, week] = markup.split('7 天剩余</b>')
  assert.match(short, /aria-valuenow="100".*累计消耗 80.0%/)
  assert.doesNotMatch(short, /补满 1 次/)
  assert.match(week, /aria-valuenow="100".*累计消耗 115.0%.*补满 1 次.*最近补满后消耗 45.0%/)
})

test('live sparklines show the period and forecast above the plot and times only below it', () => {
  const now = Math.floor(Date.now() / 1000)
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: now, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: now,
      remaining_5h_pct: 0, reset_5h_at: null, remaining_7d_pct: 0, reset_7d_at: now + 86400 }],
  } })
  const text = markup.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ')
  assert.match(text, /累计消耗 100\.0% 最近 5h 已耗尽 暂无数据 \d\d:\d\d \d\d:\d\d/)
  assert.match(text, /累计消耗 100\.0% 当前 7d 周期 已耗尽 暂无数据 \d\d\/\d\d \d\d:\d\d \d\d\/\d\d \d\d:\d\d/)
})

test('live sparkline time readouts follow their expandable plots', () => {
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: null, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: 300,
      remaining_5h_pct: 60, reset_5h_at: 18000, remaining_7d_pct: 75, reset_7d_at: 604800 }],
  } })
  for (const label of ['5 小时', '7 天']) {
    const plot = markup.split(`aria-label="Gemini ${label}额度走势图"`)[1].split('<button')[0]
    const [inside, below] = plot.split('</button>')
    assert.doesNotMatch(inside, /走势读数/)
    assert.ok(below.includes(`aria-label="Gemini ${label}额度走势读数"`))
  }
})

test('live sparkline marks each refill at its position on the original cycle', () => {
  const now = Math.floor(Date.now() / 1000)
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: now, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: now,
      remaining_5h_pct: 60, reset_5h_at: now + 4500, remaining_7d_pct: 75, reset_7d_at: now + 86400,
      refills_5h: [{ at: now - 9000, added_pct: 55 }, { at: now - 4500, added_pct: 25 }],
    }],
  } })
  const [short, week] = markup.split('7 天剩余</b>')
  assert.match(short, /<svg.*x1="25%".*<title>[^<]*补满 \+55\.0%<\/title>.*x1="50%".*<title>[^<]*补满 \+25\.0%<\/title>.*<\/svg>/)
  assert.doesNotMatch(week, /补满 \+/)
})

test('the sparkline pace guide restarts at full on refill, keeping the original reset', () => {
  const now = Math.floor(Date.now() / 1000)
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: now, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: now,
      remaining_5h_pct: 60, reset_5h_at: now + 4500, remaining_7d_pct: 75, reset_7d_at: now + 86400,
      refills_5h: [{ at: now - 4500, added_pct: 25 }],
    }],
  } })
  const [short] = markup.split('7 天剩余</b>')
  assert.match(short, /补满后进度 50\.0% · 匀速应剩余 50\.0%/)
  assert.match(short, /<line x1="0%" x2="50%" y2="50%".*<line x1="50%" x2="100%" y2="100%"/)
})

test('5h capacity is available independently of settled weekly samples', () => {
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: null, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: 300,
      remaining_5h_pct: 40, reset_5h_at: null, remaining_7d_pct: 75, reset_7d_at: null,
      mixed_5h_usd: 12 }],
  } })
  assert.match(markup, /等效容量推算.*5h ~\$12.*7d.*样本积累中/)
  assert.doesNotMatch(markup, /30d ~\$/)
})

test('capacity disclosure distinguishes standard and refill-adjusted amounts for the two live windows', () => {
  const markup = render(QuotaCards, { data: {
    probe_status: { last_seen_at: null, stale_after_minutes: 30 },
    quota_pools: [{ pool_name: 'Gemini', captured_at: 300,
      remaining_5h_pct: 40, reset_5h_at: 18000, remaining_7d_pct: 75, reset_7d_at: 604800,
      mixed_5h_usd: 20, refills_5h: [{ at: 100, added_pct: 45 }, { at: 250, added_pct: 30 }],
      capacity_estimate: { sufficient: true, mixed_weekly_usd: 70, mixed_monthly_usd: 300 },
      refills_7d: [{ at: 250, added_pct: 10 }],
    }],
  } })
  assert.match(markup, /标准.*5h ~\$20 · 7d ~\$70 · 30d ~\$300/)
  assert.match(markup, /本轮 5 小时含补满.*≈\$35/)
  assert.match(markup, /本轮 7 天含补满.*≈\$77/)
  assert.doesNotMatch(markup, /本轮 30 天/)
})

test('capacity starts collapsed, with estimates or sample notices per pool and no combined total', () => {
  const pool = {
    captured_at: 300, remaining_5h_pct: null, reset_5h_at: null, remaining_7d_pct: 75, reset_7d_at: null,
  }
  const estimate = {
    sufficient: true, mixed_weekly_usd: 70, mixed_monthly_usd: 300,
    models: [{ model: 'hidden-model' }], residual: { suspect_untracked: true },
  }
  const cold = { ...estimate, sufficient: false, mixed_weekly_usd: null, mixed_monthly_usd: null }
  function overview(...estimates) {
    resource.data = {
      probe_status: { last_seen_at: null, stale_after_minutes: 30 }, members: [],
      quota_pools: estimates.map((capacity_estimate, i) => ({
        ...pool, pool_name: ['Gemini', 'Claude & GPT'][i], capacity_estimate,
      })),
    }
    return render(Overview, { range: '5h' })
  }
  const markup = overview(estimate, cold)
  assert.match(markup, /Gemini.*等效容量推算.*7d ~\$70 · 30d ~\$300.*aria-expanded="false">展开/)
  assert.match(markup, /Claude &amp; GPT.*样本积累中/)
  assert.doesNotMatch(markup, /全池混合估算/)
  assert.doesNotMatch(markup, /未解释残差|hidden-model|NNLS/)
  const both = overview(estimate, { ...estimate, mixed_weekly_usd: 42, mixed_monthly_usd: 180 })
  assert.match(both, /Gemini.*7d ~\$70 · 30d ~\$300.*Claude &amp; GPT.*7d ~\$42 · 30d ~\$180/)
  assert.doesNotMatch(both, /全池混合估算|\$112|\$480/)
  assert.doesNotMatch(overview(cold), /全池混合估算/)
})
