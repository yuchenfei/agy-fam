import { lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react'
import type { Amount, Range, Trend } from './api'
import { useTheme } from './theme'
import { aggregate, automatic, fit, memberKey, modelKey, quota, restore, widths } from './trends'
import { count, dateTime, Cost } from './ui'

const Chart = lazy(() => import('./UsageChart'))
const metrics = { usd: '等效费用 USD', tokens: 'Token', requests: '调用次数' }
const views = { remaining: '剩余额度', used: '期间消耗（估算）', hidden: '隐藏额度' }
const dimensions = { members: '按成员', models: '按模型' }
const pools = ['Gemini', 'Claude & GPT']
export const windows = ['5h', '7d'] as const
export const themeSeriesColors = {
  light: { '5h': '#a43c16', '7d': '#5832ac' },
  dark: { '5h': '#f08050', '7d': '#a78bfa' },
} as const
export const colors = themeSeriesColors.light
export type Metric = keyof typeof metrics
export type View = keyof typeof views
export type Dimension = keyof typeof dimensions

function color(key: string) {
  if (key === 'others' || key === 'member-others') return '#98a6b5'
  let hash = 0
  for (const c of key) hash = (hash * 31 + c.charCodeAt(0)) | 0
  return 'hsl(' + ((((hash * 137.508) % 360) + 360) % 360) + ', 49%, 52%)'
}
const grain = (s: number) => (s === 86400 ? '1 天' : s >= 3600 ? s / 3600 + ' 小时' : s / 60 + ' 分钟')
const pct = (n?: number | null) => (n == null ? '—' : count(n) + '%')
function value(a: Amount | undefined, metric: Metric) {
  if (!a || (!a.tokens && !a.requests && a.usd == null)) return metric === 'usd' ? <Cost value={0} /> : '0'
  if (metric === 'usd' && a.usd === null) return '未知'
  return metric === 'usd' ? (
    <>
      <Cost value={a.usd} />
      {a.partial && '（仅含已计价部分）'}
    </>
  ) : (
    count(a[metric])
  )
}

function series(data: Trend, dimension: Dimension) {
  const entries = new Map<string, string>()
  if (dimension === 'members') entries.set('member-' + data.viewer_id, '我')
  for (const row of data.usage) {
    if (dimension === 'members') entries.set(memberKey(row), row.is_self ? '我' : (row.member_name ?? '其他成员'))
    else if (row.is_self) entries.set(modelKey(row), row.model!)
  }
  if (dimension === 'models' && data.usage.some((r) => !r.is_self)) entries.set('others', '其他成员')
  return [...entries].map(([key, label]) => ({ key, label, color: color(key) }))
}
function prepare(data: Trend, width: number) {
  const gapLimit = Math.max(data.sample_seconds * 2.5, data.stale_seconds)
  return pools.map((name) => {
    const observations = data.history.filter((r) => r.pool_name === name)
    const lines = windows.map((w) =>
      quota(
        observations.map((r) => ({
          at: r.at,
          value: r[`remaining_${w}_pct`],
          reset: r[`reset_${w}_at`],
        })),
        data.start,
        data.end,
        width,
        data.sample_seconds,
        gapLimit,
      ),
    )
    const rows = data.usage.filter((r) => r.pool === name)
    const models = new Set(rows.map(modelKey))
    const bins = aggregate(rows, data.start, data.end, width)
    return { name, bins, lines, models }
  })
}
export type Charts = ReturnType<typeof prepare>
export type Legend = ReturnType<typeof series>

function Choice<T extends string>({
  label,
  choices,
  current,
  change,
}: {
  label: string
  choices: Record<T, string>
  current: T
  change: (v: T) => void
}) {
  return (
    <select aria-label={label} value={current} onChange={(e) => change(e.target.value as T)}>
      {Object.keys(choices).map((k) => (
        <option key={k} value={k}>
          {choices[k as T]}
        </option>
      ))}
    </select>
  )
}

export function Trends({ range, data }: { range: Range; data: Trend }) {
  const { resolved: theme } = useTheme()
  const seriesColors = themeSeriesColors[theme]
  const length = data.end - data.start
  const [metric, setMetric] = useState<Metric>('usd')
  const [dimension, setDimension] = useState<Dimension>('members')
  const [view, setView] = useState<View>('remaining')
  const [lock, setLock] = useState(0)
  const [pinned, pin] = useState<[number, number] | null>(null)
  const [instant, select] = useState<number | null>(null)
  const [left, right, cursor] = restore(data.start, data.end, pinned, instant)
  const details = useRef<HTMLDivElement>(null)
  const [tap, setTap] = useState<'top' | 'bottom' | null>(null)
  const [hover, setHover] = useState<{ x: number; y: number } | null>(null)
  const [announce, setAnnounce] = useState(false)
  useEffect(() => {
    if (!tap) return
    function dismiss(event: Event) {
      if (event instanceof KeyboardEvent && event.key === 'Tab') return
      if (
        event.target instanceof Element &&
        event.target.closest('.tap-readout') &&
        !(event instanceof KeyboardEvent && event.key === 'Escape')
      )
        return
      setTap(null)
    }
    window.addEventListener('scroll', dismiss, { passive: true })
    window.addEventListener('pointerdown', dismiss, true)
    window.addEventListener('keydown', dismiss)
    return () => {
      window.removeEventListener('scroll', dismiss)
      window.removeEventListener('pointerdown', dismiss, true)
      window.removeEventListener('keydown', dismiss)
    }
  }, [tap])
  const [hidden, setHidden] = useState(new Set<string>())
  const span = right - left,
    center = (left + right) / 2
  const width = lock || automatic(range, span)
  const charts = useMemo(() => prepare(data, width), [data, width])
  const members = useMemo(() => series(data, 'members'), [data])
  const models = useMemo(() => series(data, 'models'), [data])
  const bars = dimension === 'members' ? members : models
  const legend =
    view === 'hidden'
      ? bars
      : [...bars, ...windows.map((w) => ({ key: w, label: w + (w === '5h' ? ' 实线' : ' 虚线'), color: seriesColors[w] }))]
  const minimum = lock || data.base_seconds
  function setBounds([a, b]: [number, number]) {
    pin(a === 0 && b === length ? null : [data.start + a, data.start + b])
    if (instant !== null) select(data.start + Math.max(a, Math.min(cursor, b)))
  }
  const move = (mid: number, size: number, min = minimum) => setBounds(fit(length, mid, size, min))
  const first = Math.floor(left / width),
    last = Math.ceil(right / width) - 1
  const index = Math.min(last, Math.max(first, Math.floor(cursor / width)))
  const at = data.start + index * width
  const missingPrice =
    metric === 'usd' &&
    charts.some(({ bins }) => bins.slice(first, last + 1).some(({ total }) => total.partial || total.usd === null))
  function setCursor(offset: number, tapY?: number) {
    setAnnounce(false)
    select(data.start + Math.round(offset))
    if (tapY !== undefined) setTap(tapY > window.innerHeight / 2 ? 'top' : 'bottom')
  }
  function step(delta: number) {
    setAnnounce(true)
    select(data.start + Math.max(left, Math.min(right - 1, (index + delta + 0.5) * width)))
  }
  const stale = (t: number, now: number) => (now - t > data.stale_seconds ? ' · 过期' : '')
  const readings = (
    <div className="pool-grid" aria-live={announce ? 'polite' : 'off'}>
      {charts.map(({ name, bins, lines, models: poolModels }) => {
        const bin = bins[index]
        return (
          <div key={name}>
            <strong>
              {name} 合计 {value(bin.total, metric)}
            </strong>
            <p className="member-values">
              {members.map((m) => (
                <span key={m.key}>
                  {m.label} {value(bin.members.get(m.key), metric)}
                </span>
              ))}
            </p>
            {dimension === 'models' &&
              models
                .filter((m) => m.key !== 'others' && poolModels.has(m.key))
                .map((m) => (
                  <p key={m.key}>
                    我的 {m.label}　{value(bin.models.get(m.key), metric)}
                  </p>
                ))}
            {view !== 'hidden' &&
              lines.map(({ bins }, j) => {
                const { sample, used, reset, gap, covered } = bins[index]
                return (
                  <p key={j} style={{ color: seriesColors[windows[j]] }}>
                    {windows[j]}{' '}
                    {view === 'used'
                      ? used === null
                        ? '—'
                        : count(used) + ' 点' + (covered < width ? '（部分覆盖）' : '')
                      : pct(sample?.value) + (sample ? ' · ' + dateTime(sample.at) : '')}
                    {reset && ' · 重置'}
                    {gap && ' · 缺测'}
                    {sample && stale(sample.at, at + width)}
                  </p>
                )
              })}
          </div>
        )
      })}
    </div>
  )
  return (
    <div className="trends">
      <div className="section-heading">
        <h2>家庭用量与额度趋势</h2>
        <span className="window-label" title="拖动平移，双指或 Ctrl + 滚轮缩放">
          {data.visibility_mode === 'transparent' ? '实名透明' : '其他成员合计'} · 视窗 {dateTime(data.start + left)} –{' '}
          {dateTime(data.start + right)} · 每柱 {grain(width)}
        </span>
      </div>
      <div className="trend-tools">
        <Choice label="用量指标" choices={metrics} current={metric} change={setMetric} />
        <Choice label="分组" choices={dimensions} current={dimension} change={setDimension} />
        <Choice label="额度视角" choices={views} current={view} change={setView} />
        <select
          aria-label="每柱粒度"
          value={lock}
          onChange={(e) => {
            const w = +e.target.value
            setLock(w)
            move(center, span, w || data.base_seconds)
          }}
        >
          <option value={0}>自动粒度</option>
          {widths[range].map((w) => (
            <option value={w} key={w}>
              锁定 {grain(w)}
            </option>
          ))}
        </select>
        <button disabled={span <= minimum * 6} onClick={() => move(center, span / 2)}>
          放大
        </button>
        <button disabled={span === length} onClick={() => move(center, span * 2)}>
          缩小
        </button>
        <button
          disabled={span === length && lock === 0}
          onClick={() => {
            setLock(0)
            setBounds([0, length])
            select(null)
          }}
        >
          重置缩放
        </button>
      </div>
      <div
        className="zoom-track"
        style={{
          background: `linear-gradient(to right,var(--track) ${(100 * left) / length}%,var(--accent) 0 ${(100 * right) / length}%,var(--track) 0)`,
        }}
      >
        <input
          aria-label="视窗开始"
          aria-valuetext={dateTime(data.start + left)}
          type="range"
          min={0}
          max={length}
          value={left}
          onChange={(e) => setBounds([Math.min(+e.target.value, right - minimum * 6), right])}
        />
        <input
          aria-label="视窗结束"
          aria-valuetext={dateTime(data.start + right)}
          type="range"
          min={0}
          max={length}
          value={right}
          onChange={(e) => setBounds([left, Math.max(+e.target.value, left + minimum * 6)])}
        />
      </div>
      <div className="trend-legend">
        {legend.map(({ key, label, color }) => (
          <button
            key={key}
            aria-pressed={!hidden.has(key)}
            onClick={() => {
              const next = new Set(hidden)
              if (!next.delete(key)) next.add(key)
              setHidden(next)
            }}
          >
            <i style={{ background: color }} />
            {label}
          </button>
        ))}
      </div>
      {missingPrice && <p className="price-note">缺价用量未计入柱图，费用未知 ≠ $0.00</p>}
      {!data.usage.length && <p className="muted">该范围暂无分池用量</p>}
      <div className="plots">
        {charts.map(({ name, lines }, i) => (
          <div className="plot-title" key={name} style={{ top: i * 250 }}>
            <h3>{name}</h3>
            <span>
              最新剩余 · {lines.map(({ latest }, j) => windows[j] + ' ' + pct(latest?.value)).join(' / ')}
              {lines[0].latest && stale(lines[0].latest.at, data.end)}
            </span>
          </div>
        ))}
        <Suspense fallback={<p role="status">加载趋势图…</p>}>
          <Chart
            {...{ charts, bars, metric, dimension, view, hidden, width, left, right, index, move, setCursor, theme }}
            onHover={setHover}
            start={data.start}
          />
        </Suspense>
        {hover && !tap && (() => {
          const snapPct = Math.min(100, Math.max(0, (((index + 0.5) * width - left) / (right - left)) * 100))
          return (
            <div className="hover-layer" style={{ right: view === 'hidden' ? 12 : 46 }}>
              <div
                className="hover-readout"
                role="tooltip"
                style={{
                  top: Math.max(12, Math.min(240, hover.y - 20)),
                  ...(snapPct > 55 ? { right: `calc(${100 - snapPct}% + 12px)` } : { left: `calc(${snapPct}% + 12px)` }),
                }}
              >
                <div className="hover-head">
                  {dateTime(at)} – {dateTime(at + width)} · {grain(width)} · {metrics[metric]}
                </div>
                {readings}
              </div>
            </div>
          )
        })()}
      </div>
      <div className="readout" ref={details} tabIndex={-1} role="region" aria-label="完整分时明细">
        <div className="trend-tools">
          <button disabled={index <= first} onClick={() => step(-1)}>
            上一柱
          </button>
          <button disabled={index >= last} onClick={() => step(1)}>
            下一柱
          </button>
          <strong>
            光标{' '}
            <time dateTime={new Date((data.start + cursor) * 1000).toISOString()}>{dateTime(data.start + cursor)}</time>
            {' · '}
            {dateTime(at)} – {dateTime(at + width)} · {grain(width)} · {metrics[metric]}
          </strong>
        </div>
        {readings}
      </div>
      {tap && (
        <div className={'tap-readout ' + tap}>
          <b>
            {dateTime(at)} – {dateTime(at + width)} · {grain(width)} · {metrics[metric]}
          </b>
          {charts.map(({ name, bins }) => (
            <strong key={name}>
              {name} 合计 {value(bins[index].total, metric)}
            </strong>
          ))}
          <button
            onClick={() => {
              setTap(null)
              details.current?.focus({ preventScroll: true })
              details.current?.scrollIntoView({ block: 'start' })
            }}
          >
            查看完整明细
          </button>
        </div>
      )}
      {view === 'used' && <p className="muted">期间消耗假设相邻有效采样间均匀下降，按重叠时长分摊，跳过重置与缺测区间。</p>}
      <p className="muted">
        拖动平移，双指或 Ctrl + 滚轮缩放 · 分池按模型族对照，额度来自探针。
        {(data.unassigned.tokens > 0 || data.unassigned.requests > 0) && (
          <>
            {' '}
            未归池用量共 {count(data.unassigned.tokens)} Token · {count(data.unassigned.requests)} 次调用 ·{' '}
            {value(data.unassigned, 'usd')}。
          </>
        )}
      </p>
    </div>
  )
}
