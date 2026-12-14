import type { Trend } from './api'

export const windows = { '5h': 5 * 3600, '7d': 7 * 86400 }
export type WindowKey = keyof typeof windows
export type Point = { at: number; left: number; reset: number | null }

export function computePace(remaining: number | null, reset: number | null, seconds: number, now: number) {
  if (remaining === null || reset === null || now < reset - seconds || now > reset) return null
  const expected = (reset - now) / seconds * 100
  const diff = expected - remaining
  return { expected, diff, label: diff > 1 ? '超前' : diff < -1 ? '富余' : '接近匀速' }
}

export function isCycleBreak(prev: Point, curr: Point, gap: number) {
  return curr.at - prev.at > gap ||
    (prev.reset !== null && prev.at < prev.reset && curr.at >= prev.reset) ||
    (prev.reset !== null && curr.reset !== null && Math.abs(curr.reset - prev.reset) > 300) ||
    curr.left - prev.left > 5
}

export function buildSparklineSeries(history: Trend['history'], pool: string, key: WindowKey,
  reset: number | null, now: number, gap: number) {
  const x1 = reset ?? now
  const x0 = x1 - windows[key]
  const segments: Point[][] = []
  let prev: Point | undefined
  for (const row of history) {
    if (row.pool_name !== pool || row.at > now || row.at > x1) continue
    const left = row[`remaining_${key}_pct`]
    if (left === null) {
      prev = undefined
      continue
    }
    const point = { at: row.at, left, reset: row[`reset_${key}_at`] }
    if (point.at >= x0) {
      if (!prev || isCycleBreak(prev, point, gap)) segments.push([point])
      else if (prev.at < x0) segments.push([prev, point])
      else segments[segments.length - 1].push(point)
    }
    prev = point
  }
  const x = (at: number) => (at - x0) / windows[key] * 100
  return { x0, x1, x, segments, nowX: Math.min(100, Math.max(0, x(now))) }
}

export function computeQuotaEta(points: Point[], start: number | null, reset: number | null,
  seconds: number, now: number, gap: number) {
  if (reset === null || now >= reset) return null
  const cycle = points.filter(p => p.at >= (start ?? reset - seconds) && p.at <= now &&
    (p.reset === null || Math.abs(p.reset - reset) <= 300))
  const last = cycle.at(-1)
  if (!last) return null
  if (last.left <= 0) return { kind: 'empty' } as const
  if (now - last.at > gap) return null

  let i = cycle.length - 1
  while (i > 0 && cycle[i - 1].left >= cycle[i].left && !isCycleBreak(cycle[i - 1], cycle[i], gap)) i--
  const run = cycle.slice(i)
  const minimum = seconds === windows['5h'] ? 25 * 60 : 6 * 3600
  let slope: number
  if (run.length >= 3 && last.at - run[0].at >= minimum) {
    const meanTime = run.reduce((sum, p) => sum + p.at, 0) / run.length
    const meanLeft = run.reduce((sum, p) => sum + p.left, 0) / run.length
    const covariance = run.reduce((sum, p) => sum + (p.at - meanTime) * (p.left - meanLeft), 0)
    const variance = run.reduce((sum, p) => sum + (p.at - meanTime) ** 2, 0)
    slope = covariance / variance
  } else if (start !== null && last.at - start >= minimum && last.left < 99.5) {
    slope = (last.left - 100) / (last.at - start)
  } else return null

  if (slope >= 0 || last.at - last.left / slope >= reset) return { kind: 'enough' } as const
  return { kind: 'early', seconds: Math.max(0, last.at - last.left / slope - now) } as const
}

// Read the step at the pointer, snapping to isolated points and nearby gap edges.
export function hoverSample(series: ReturnType<typeof buildSparklineSeries>, cursor: number, tolerance: number) {
  const { x0, x1, x, segments } = series
  const at = x0 + (x1 - x0) * cursor / 100
  let edge: Point | undefined
  for (const segment of segments) {
    const first = segment[0]
    const last = segment[segment.length - 1]
    if (first.at <= at && at <= last.at) {
      let i = segment.length - 1
      while (segment[i].at > at) i--
      const left = segment[i].left
      return { at, left, x: cursor, delta: left + cursor - 100 }
    }
    const nearest = at < first.at ? first : last
    const distance = Math.abs(x(nearest.at) - cursor)
    if (distance <= tolerance) {
      tolerance = distance
      edge = nearest
    }
  }
  if (!edge) return { at, left: null, x: cursor, delta: null }
  const position = x(edge.at)
  return { at: edge.at, left: edge.left, x: position, delta: edge.left + position - 100 }
}
