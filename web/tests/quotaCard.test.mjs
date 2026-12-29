import assert from 'node:assert/strict'
import { test } from 'node:test'
import { buildSparklineSeries, hoverSample, computePace, computeQuotaEta, isCycleBreak, windows } from '../src/quotaCard.ts'

const short = windows['5h']
const week = windows['7d']
const point = (at, left, reset = short) => ({ at, left, reset })

test('pace handles both sides of the inclusive one-point tolerance and unavailable cycles', () => {
  const pace = left => computePace(left, short, short, short / 2)
  assert.deepEqual(pace(0), { expected: 50, diff: 50, label: '超前' })
  assert.equal(pace(52).label, '富余')
  for (const left of [49, 50, 51]) assert.equal(pace(left).label, '接近匀速')
  assert.equal(pace(null), null)
  assert.equal(computePace(10, null, short, 0), null)
  for (const now of [-1, short + 1]) assert.equal(computePace(10, short, short, now), null)
})

test('pace restarts at the most recent refill without moving the official deadline', () => {
  const refills = [{ at: 3000, added_pct: 60 }, { at: 12000, added_pct: 25 }]
  assert.deepEqual(computePace(30, short, short, 15000, refills), { expected: 50, diff: 20, label: '超前' })
  assert.equal(computePace(100, short, short, 12000, refills).expected, 100)
})

test('cycle breaks distinguish reset crossings, gaps and large rebounds from jitter', () => {
  const breaks = p => isCycleBreak(point(0, 70), p, 600)
  assert.equal(breaks(point(600, 70.3, short + 300)), false)
  assert.equal(breaks(point(601, 70)), true)
  assert.equal(breaks(point(60, 70, short - 301)), true)
  assert.equal(breaks(point(60, 76)), true)
  assert.equal(isCycleBreak(point(0, 10, null), point(1, 99, null), 60), true)
  assert.equal(isCycleBreak(point(short - 1, 10), point(short, 10), 60), true)
})

test('series isolate pools and windows, bridge the left edge and preserve isolated points', () => {
  const row = (at, left, reset = short) => ({ at, pool_name: 'A', remaining_5h_pct: left,
    reset_5h_at: reset, remaining_7d_pct: 85, reset_7d_at: week })
  const rows = [row(-20, 91), row(-10, 90), row(10, 90.3), row(20, 90, short + 301),
    row(100, 80), row(105, null), row(110, 79), row(130, 75)]
  const series = (pool, key, reset) => buildSparklineSeries(rows, pool, key, reset, 120, 60)
  const chart = series('A', '5h', short)
  assert.deepEqual(chart.segments.map(s => s.map(p => p.at)), [[-10, 10], [20], [100], [110]])
  assert.equal(chart.x0, 0)
  assert.equal(chart.nowX, 120 / short * 100)
  assert.equal(series('A', '7d', week).x1, week)
  assert.equal(series('A', '7d', null).x0, 120 - week)
  assert.deepEqual(series('B', '5h', short).segments, [])
})

test('ETA fits only the latest non-increasing run and projects from its last value', () => {
  const eta = points => computeQuotaEta(points, 0, short, short, 3000, 900)
  const run = [point(1500, 90), point(2250, 75), point(3000, 60)]
  assert.deepEqual(eta(run), { kind: 'early', seconds: 3000 })
  assert.deepEqual(eta([point(700, 10, 900), ...run]), eta(run))
  assert.deepEqual(eta([point(700, 89.7), ...run]), eta(run))
  assert.equal(eta([point(1500, 99), point(2250, 98), point(3000, 97)]).kind, 'enough')
  assert.equal(eta([point(3000, 0)]).kind, 'empty')
  assert.equal(eta([]), null)
  assert.equal(eta([point(3000, 99.5)]), null)
  assert.equal(eta([point(3000, 50)]).seconds, 3000)
  assert.equal(computeQuotaEta(run, null, null, short, 3000, 900), null)
})

test('ETA waits for fresh evidence after a refill and anchors its fallback there', () => {
  const eta = (points, now) => computeQuotaEta(points, 0, short, short, now, 1800, [{ at: 9000, added_pct: 50 }])
  const before = [point(7200, 65), point(8100, 50)]
  assert.equal(eta(before, 9050), null)
  assert.equal(eta([...before, point(9600, 40)], 9600), null)
  assert.deepEqual(eta([point(10500, 50)], 10500), { kind: 'early', seconds: 1500 })
})

test('ETA minimum span applies to regression and the cycle-start fallback', () => {
  for (const [seconds, min] of [[short, 1500], [week, 21600]]) {
    const eta = (at, start) => computeQuotaEta([point(at, 60, seconds)], start, seconds, seconds, at, 900)
    assert.equal(eta(min - 1, 0), null)
    assert.equal(eta(min, null), null)
    assert.equal(eta(min, 0).kind, 'early')
    const points = [point(0, 100, seconds), point(min / 2, 80, seconds), point(min, 60, seconds)]
    assert.equal(computeQuotaEta(points, null, seconds, seconds, min, min).kind, 'early')
  }
})

test('a reported refill breaks the sparkline even when sampling hides the rebound', () => {
  const rows = [6000, 8400, 9600, 13500].map(at => ({
    pool_name: 'Gemini', at, remaining_5h_pct: 60, reset_5h_at: short,
  }))
  const chart = buildSparklineSeries(rows, 'Gemini', '5h', short, 15000, 5000, [{ at: 9000, added_pct: 40 }])
  assert.deepEqual(chart.segments.map(s => s.map(p => p.at)), [[6000, 8400], [9600, 13500]])
  assert.equal(hoverSample(chart, 50, 0).left, null)
})

test('hover uses the pace since each refill, including snapped points', () => {
  const rows = [4500, 9000, 14400, 16200].map(at => ({
    pool_name: 'Gemini', at, remaining_5h_pct: 60, reset_5h_at: short,
  }))
  const chart = buildSparklineSeries(rows, 'Gemini', '5h', short, short, 6000,
    [{ at: 9000, added_pct: 40 }, { at: 14400, added_pct: 40 }])
  assert.equal(hoverSample(chart, 25, 1).delta, -15)
  assert.equal(hoverSample(chart, 50.5, 1).delta, -40)
  assert.equal(hoverSample(chart, 90, 1).delta, 10)
})

test('hover follows steps, snaps to a lone point and leaves outages empty', () => {
  const series = { x0: 0, x1: 100, x: at => at, segments: [[point(0, 95), point(20, 60)], [point(70, 45)]] }
  assert.deepEqual(hoverSample(series, 10, 1), { at: 10, left: 95, x: 10, delta: 5 })
  assert.equal(hoverSample(series, 20, 1).left, 60)
  assert.equal(hoverSample(series, 40, 1).left, null)
  assert.equal(hoverSample(series, 70.5, 1).left, 45)
})
