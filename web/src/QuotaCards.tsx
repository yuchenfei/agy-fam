import { useState } from 'react'
import type { Summary, Trend } from './api'
import { age, dateTime, Empty, useClock } from './ui'
import { buildSparklineSeries, hoverSample, computePace, computeQuotaEta, windows, type WindowKey } from './quotaCard'

function Probe({ probe, now }: { probe: Summary['probe_status']; now: number }) {
  const updated = probe.last_seen_at === null ? '尚未收到探针心跳' : `更新于 ${age(probe.last_seen_at, now)} 分钟前`
  const stale = probe.stale || probe.last_seen_at === null || now - probe.last_seen_at > probe.stale_after_minutes * 60
  return <span className={`status ${stale ? 'warning' : 'healthy'}`} title={`探针超时阈值 ${probe.stale_after_minutes} 分钟`}>
    {stale && probe.last_seen_at !== null ? `探针超时 · ${updated}` : updated}
  </span>
}

const preference = 'agy-fam.overview.showQuotaTrend'
const labels = { '5h': '5 小时', '7d': '7 天' }
const clock = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
const day = new Intl.DateTimeFormat('zh-CN', { month: '2-digit', day: '2-digit' })

function stamp(at: number, key: WindowKey) {
  return (key === '7d' ? day.format(at * 1000) + ' ' : '') + clock.format(at * 1000)
}

function paceText(diff: number) {
  if (diff > 1) return `超前 ${diff.toFixed(1)}%`
  if (diff < -1) return `富余 ${Math.abs(diff).toFixed(1)}%`
  return '接近匀速'
}

function duration(seconds: number) {
  const minutes = Math.max(1, Math.ceil(seconds / 60))
  const parts = [
    [Math.floor(minutes / 1440), ' 天'],
    [Math.floor(minutes / 60) % 24, ' 小时'],
    [minutes % 60, ' 分钟'],
  ] as const
  return parts.filter(([value]) => value > 0).map(([value, unit]) => value + unit).join(' ')
}

export function QuotaCards({ data }: { data: Summary }) {
  const now = useClock()
  const [visible, setVisible] = useState(() => {
    try { return localStorage.getItem(preference) !== 'false' } catch { return true }
  })
  function toggle() {
    setVisible(!visible)
    try { localStorage.setItem(preference, String(!visible)) } catch { /* Session only */ }
  }
  return <section aria-labelledby="quota-title">
    <div className="section-heading quota-heading">
      <h2 id="quota-title">共享池限额</h2><Probe probe={data.probe_status} now={now} />
      <button aria-pressed={visible} onClick={toggle}>{visible ? '隐藏' : '显示'}走势图</button>
    </div>
    {data.quota_pools.length === 0 ? <div className="panel"><Empty>等待探针上报共享池限额</Empty></div> :
      <div className="pool-grid">{data.quota_pools.map(pool => <article className="panel quota-card" key={pool.pool_name}>
        <div className="quota-row"><h3>{pool.pool_name}</h3>
          <small title={dateTime(pool.captured_at)}>采集于 {stamp(pool.captured_at, '7d')}</small></div>
        {(['5h', '7d'] as const).map(k => <QuotaWindow key={k} windowKey={k} pool={pool.pool_name}
          left={pool[`remaining_${k}_pct`]} reset={pool[`reset_${k}_at`]} now={now}
          gap={data.probe_status.stale_after_minutes * 60} history={visible ? data.quota_history ?? [] : undefined} />)}
      </article>)}</div>}
  </section>
}

type WindowProps = {
  windowKey: WindowKey; pool: string; left: number | null; reset: number | null
  now: number; gap: number; history?: Trend['history']
}

function QuotaWindow(props: WindowProps) {
  const { windowKey: key, left, reset, now, history } = props
  const pace = computePace(left, reset, windows[key], now)
  const label = labels[key] + '剩余'
  return <div className={`quota-window quota-${key}`}>
    <div className="quota-row"><b>{label}</b><strong>{left === null ? '未知' : left.toFixed(1) + '%'}</strong></div>
    <div role="progressbar" aria-label={label + '额度'} aria-valuemin={0} aria-valuemax={100} aria-valuenow={left ?? undefined}
      className={left === null ? 'quota-track quota-unknown' : 'quota-track'}>
      {left !== null && <span style={{ width: left + '%', background: left <= 15 ? '#b45309' : 'var(--accent)' }} />}
      {pace && reset !== null && <i style={{ left: pace.expected + '%' }}
        title={`周期进度 ${(100 - pace.expected).toFixed(1)}% · 匀速应剩余 ${pace.expected.toFixed(1)}% · 重置于 ${dateTime(reset)}`} />}
    </div>
    <div className="quota-row muted">
      <span title={reset === null ? undefined : dateTime(reset)}>
        {reset === null ? '重置时间未知' : reset <= now ? '已到重置时间' : duration(reset - now) + '后重置'}
      </span>
      {pace && <span className={pace.diff > 1 ? 'quota-alert' : pace.diff < -1 ? 'quota-spare' : ''}>
        {paceText(pace.diff)}
      </span>}
    </div>
    {history && <Sparkline {...props} history={history} />}
  </div>
}

function Sparkline({ history, pool, windowKey: key, reset, now, gap, left }: WindowProps & { history: Trend['history'] }) {
  const [expanded, setExpanded] = useState(false)
  const [pointer, setPointer] = useState<{ x: number; tolerance: number } | null>(null)
  const series = buildSparklineSeries(history, pool, key, reset, now, gap)
  const { x0, x1, x, segments, nowX } = series
  const eta = left === 0 && (reset === null || now < reset) ? { kind: 'empty' } as const
    : left === null ? null : computeQuotaEta(segments.at(-1) ?? [], x0, reset, windows[key], now, gap)
  const from = stamp(x0, key)
  const to = stamp(x1, key)
  const sample = pointer && hoverSample(series, pointer.x, pointer.tolerance)

  return <>
    <div className="quota-row spark-heading">
      <span>{from} – {to} · {reset === null ? '最近 ' + key : '当前 ' + key + ' 周期'}</span>
      {eta && <span className={eta.kind === 'enough' ? '' : 'quota-alert'}>
        {eta.kind === 'empty' ? '已耗尽' : eta.kind === 'enough' ? '按当前节奏重置前够用' :
          `按当前节奏约 ${duration(eta.seconds)} 后耗尽`}
      </span>}
    </div>
    <button className="quota-spark" aria-label={pool + ' ' + labels[key] + '额度走势图'} aria-expanded={expanded}
      onClick={() => setExpanded(!expanded)} onPointerLeave={() => setPointer(null)}>
      <svg width="100%" height="100%" aria-hidden="true"
        onPointerMove={event => {
          if (event.pointerType === 'touch') return
          const box = event.currentTarget.getBoundingClientRect()
          setPointer({ x: Math.max(0, Math.min(100, (event.clientX - box.left) / box.width * 100)), tolerance: 400 / box.width })
        }}>
        {[0, 50, 100].map(y => <line key={y} y1={y + '%'} y2={y + '%'} x2="100%" stroke="var(--line)" />)}
        <line x2="100%" y2="100%" stroke="currentColor" strokeDasharray="4 4" opacity=".6" />
        <line x1={nowX + '%'} x2={nowX + '%'} y2="100%" stroke="var(--muted)" strokeDasharray="2 2" />
        {segments.map(points => {
          const first = points[0]
          const last = points[points.length - 1]
          const path = `M${Math.max(0, x(first.at))} ${100 - first.left}` +
            points.slice(1).map(p => `H${x(p.at)}V${100 - p.left}`).join('')
          return <g key={first.at}>
            <svg viewBox="0 0 100 100" preserveAspectRatio="none" overflow="visible">
              <path d={path + `V100H${Math.max(0, x(first.at))}Z`} fill="currentColor" opacity=".09" />
              <path d={path} fill="none" stroke="currentColor" strokeWidth="1.7" vectorEffect="non-scaling-stroke" />
            </svg>
            <circle cx={x(last.at) + '%'} cy={100 - last.left + '%'} r="2.5" fill="currentColor" />
          </g>
        })}
        {sample && <line x1={sample.x + '%'} x2={sample.x + '%'} y2="100%" stroke="var(--ink)" />}
      </svg>
      {!segments.length && <span className="spark-empty">暂无数据</span>}
      {sample && <span className="spark-tip" style={{ left: sample.x + '%', transform: `translateX(-${sample.x}%)` }}>
        {stamp(sample.at, key)} · {sample.left !== null ? `剩余 ${sample.left.toFixed(1)}% · ${paceText(-sample.delta)}` : '暂无数据'}
      </span>}
    </button>
    <div className="quota-row spark-axis"><span>{from}</span><span>{to}</span></div>
  </>
}
