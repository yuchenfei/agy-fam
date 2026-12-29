import type { Amount, QuotaCycle, Range, Trend } from './api'

const hour = 3600,
  day = 24 * hour
export const widths = {
  '5h': [300, 600, 900],
  '7d': [hour, 2 * hour, 3 * hour, 6 * hour],
  '30d': [6 * hour, 12 * hour, day],
}
const thresholds = {
  '5h': [hour, 3 * hour],
  '7d': [day, 2 * day, 4 * day],
  '30d': [7 * day, 15 * day],
}

export function axisTime(span: number) {
  const format = new Intl.DateTimeFormat(
    'zh-CN',
    span >= day
      ? { month: 'numeric', day: 'numeric', hour: '2-digit', hour12: false }
      : { hour: '2-digit', minute: '2-digit', second: span < 360 ? '2-digit' : undefined, hour12: false },
  )
  return (seconds: number) => format.format(seconds * 1000)
}

export function automatic(range: Range, duration: number) {
  return widths[range][thresholds[range].filter((t) => duration > t).length]
}

export function fit(length: number, center: number, span: number, minimumWidth: number): [number, number] {
  const size = Math.min(length, Math.max(Math.round(span), minimumWidth * 6))
  const start = Math.max(0, Math.min(length - size, Math.round(center - size / 2)))
  return [start, start + size]
}

// Persist absolute seconds across moving server snapshots. Null follows the live range or its last instant.
export function restore(
  start: number,
  end: number,
  pinned: [number, number] | null,
  cursor: number | null,
): [number, number, number] {
  const span = pinned ? Math.min(end - start, pinned[1] - pinned[0]) : end - start
  const left = pinned ? Math.max(start, Math.min(pinned[0], end - span)) : start
  const right = left + span
  return [left - start, right - start, Math.max(left, Math.min(cursor ?? right, right)) - start]
}

export function sum(values: Amount[]): Amount {
  const result: Amount = { tokens: 0, requests: 0, usd: values.length ? null : 0, partial: false }
  let missing = false
  for (const a of values) {
    result.tokens += a.tokens
    result.requests += a.requests
    if (a.usd !== null) result.usd = (result.usd ?? 0) + a.usd
    missing ||= a.partial || a.usd === null
  }
  result.partial = missing && result.usd !== null
  return result
}

type Row = Trend['usage'][number]
export const memberKey = (r: Row) => 'member-' + (r.member_id ?? 'others')
export const modelKey = (r: Row) => (r.is_self ? 'model-' + r.model : 'others')

function add(map: Map<string, Amount>, key: string, value: Amount) {
  const old = map.get(key)
  map.set(key, old ? sum([old, value]) : value)
}

function index(at: number, start: number, width: number, count: number) {
  return Math.min(count - 1, Math.max(0, Math.floor((at - start) / width)))
}

export function aggregate(rows: Row[], start: number, end: number, width: number, refillAt = start) {
  const bins = Array.from({ length: Math.ceil((end - start) / width) }, (_, i) => {
    const at = start + i * width
    const until = Math.min(at + width, end)
    // A refill can clip the first visible bar, but the source bucket cannot be split.
    const visibleStart = at < refillAt && refillAt < until ? refillAt : at
    return {
      at,
      center: (visibleStart + until) / 2,
      members: new Map<string, Amount>(),
      models: new Map<string, Amount>(),
    }
  })
  for (const row of rows) {
    if (row.at < start || row.at > end) continue
    const bin = bins[index(row.at, start, width, bins.length)]
    add(bin.members, memberKey(row), row.amount)
    add(bin.models, modelKey(row), row.amount)
  }
  return bins.map((bin) => ({ ...bin, total: sum([...bin.members.values()]) }))
}

type Sample = { at: number; value: number | null; reset: number | null }
export function quota(
  samples: Sample[],
  start: number,
  end: number,
  width: number,
  period: number,
  gapLimit = period * 2.5,
  refills: QuotaCycle['refills'] = [],
) {
  const refillTimes = new Set(refills.map(({ at }) => at))
  const bins = Array.from({ length: Math.ceil((end - start) / width) }, () => ({
    first: Infinity,
    last: -Infinity,
    used: null as number | null,
    covered: 0,
    reset: false,
    refill: false,
    refillJump: false,
    gap: false,
    sample: undefined as Sample | undefined,
  }))
  const locate = (t: number) => index(t, start, width, bins.length)
  for (const at of refillTimes) {
    if (bins.length && at >= start && at <= end) bins[locate(at)].refill = true
  }
  samples = [...new Map(samples.map((s) => [s.at, s])).values()].sort((a, b) => a.at - b.at)
  const resets = new Set<number>()
  const line: [number, number | null][] = []
  for (let n = 0; n < samples.length; n++) {
    const current = samples[n]
    line.push([current.at, current.value])
    if (!n) continue
    const a = samples[n - 1],
      b = samples[n]
    const dt = b.at - a.at
    const resetAt = a.reset !== null && a.reset > a.at && a.reset <= b.at ? a.reset : null
    const sameWindow = a.reset !== null && b.reset !== null && a.reset === b.reset
    const reset =
      resetAt !== null || (!sameWindow && a.value !== null && b.value !== null && b.value - a.value > 5)
    const refill = refillTimes.has(b.at)
    const gap = dt > gapLimit || a.value === null || b.value === null
    if (reset && (resetAt ?? b.at) >= start && (resetAt ?? b.at) <= end) {
      resets.add(b.at)
      bins[locate(resetAt ?? b.at)].reset = true
    }
    if (gap && a.value !== null && b.value !== null) line.splice(-1, 0, [(a.at + b.at) / 2, null])
    for (let i = locate(a.at); i <= locate(b.at); i++) {
      const left = start + i * width
      const overlap = Math.min(end, b.at, left + width) - Math.max(a.at, left)
      if (overlap <= 0) continue
      if (refill) bins[i].refillJump = true
      if (gap) bins[i].gap = true
      if (gap || reset || refill || a.value === null || b.value === null) continue
      bins[i].first = Math.min(bins[i].first, Math.max(left, a.at))
      bins[i].last = Math.min(end, left + width, b.at)
      bins[i].covered += overlap
      bins[i].used = (bins[i].used ?? 0) + (Math.max(0, a.value - b.value) * overlap) / dt
    }
  }
  const usageLine: [number, number | null][] = []
  let cursor = 0
  for (const [i, bin] of bins.entries()) {
    const left = start + i * width
    const right = Math.min(end, left + width)
    // Break between adjacent valid buckets only when an actual gap straddles their boundary.
    const prev = bins[i - 1]
    if (prev && prev.used !== null && bin.used !== null && bin.first - prev.last > gapLimit) {
      usageLine.push([left, null])
    }
    usageLine.push([(left + right) / 2, bin.used])
    while (cursor < samples.length && (samples[cursor].at < right || (right === end && samples[cursor].at === end)))
      cursor++
    bin.sample = samples[cursor - 1]
    if (bin.sample?.value == null || right - bin.sample.at > gapLimit) bin.gap = true
  }
  return { bins, line, usageLine, resets, latest: samples.at(-1) }
}

export function reduceLine(line: [number, number | null][], groups: number, resets = new Set<number>()) {
  const step = Math.ceil(line.length / groups)
  if (step <= 4) return line
  const keep = new Set<number>()
  for (let first = 0; first < line.length; first += step) {
    const end = Math.min(line.length, first + step)
    let low = first,
      high = first
    for (let i = first; i < end; i++) {
      const [at, v] = line[i],
        prev = line[i - 1]?.[1]
      if (v !== null && v < (line[low][1] ?? Infinity)) low = i
      if (v !== null && v > (line[high][1] ?? -Infinity)) high = i
      if (v === null || prev == null || v > prev || resets.has(at)) keep.add(i - 1).add(i)
    }
    keep
      .add(first)
      .add(end - 1)
      .add(low)
      .add(high)
  }
  return line.filter((_, i) => keep.has(i))
}
