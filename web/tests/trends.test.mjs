import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { createServer } from 'vite'

const vite = await createServer({
  configFile: false,
  optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())
const { restore, fit, automatic, aggregate, sum, quota, reduceLine } = await vite.ssrLoadModule('/src/trends.ts')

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
