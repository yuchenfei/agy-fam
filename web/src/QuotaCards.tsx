import { useState } from 'react'
import type { CapacityResidual, PoolCapacityEstimate, QuotaCycle, Summary, Trend } from './api'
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
const windowKeys = ['5h', '7d'] as const
const balance = (left: number | null) => left === null ? '未知' : left.toFixed(1) + '%'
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

export function QuotaCards({ data }: { data: Pick<Summary, 'quota_pools' | 'quota_history' | 'probe_status'> }) {
  const now = useClock()
  const [visible, setVisible] = useState(() => {
    try { return localStorage.getItem(preference) !== 'false' } catch { return true }
  })
  function toggle() {
    setVisible(!visible)
    try { localStorage.setItem(preference, String(!visible)) } catch { /* Session only */ }
  }
  const pools = [...data.quota_pools].sort((a, b) => Number(b.pool_name === 'Gemini') - Number(a.pool_name === 'Gemini'))
  return <section aria-labelledby="quota-title">
    <div className="section-heading quota-heading">
      <div className="quota-heading-info">
        <h2 id="quota-title">实时共享池限额</h2>
        <Probe probe={data.probe_status} now={now} />
      </div>
      <button aria-pressed={visible} onClick={toggle}>{visible ? '隐藏' : '显示'}走势图</button>
    </div>
    {pools.length === 0 ? <div className="panel"><Empty>等待探针上报共享池限额</Empty></div> :
      <div className="quota-cards">{pools.map(pool => {
        const captured = <small title={dateTime(pool.captured_at)}>采集于 {stamp(pool.captured_at, '7d')}</small>
        const content = <>
          <div className="quota-windows">{windowKeys.map(k => <QuotaWindow key={k} windowKey={k} pool={pool.pool_name}
            left={pool[`remaining_${k}_pct`]} reset={pool[`reset_${k}_at`]} used={pool[`used_${k}_pct`]}
            refills={pool[`refills_${k}`] ?? []} now={now}
            gap={data.probe_status.stale_after_minutes * 60} history={visible ? data.quota_history ?? [] : undefined} />)}</div>
          <CapacityFooter pool={pool} />
        </>
        return <article className="panel quota-card" key={pool.pool_name}>
          {pool.pool_name === 'Claude & GPT' ? <details>
            <summary>{pool.pool_name}
              {windowKeys.map(k => <span key={k}>{labels[k]}剩余 {balance(pool[`remaining_${k}_pct`])}</span>)}
              {captured}
            </summary>
            {content}
          </details> : <>
            <div className="quota-row"><h3>{pool.pool_name}</h3>{captured}</div>
            {content}
          </>}
        </article>
      })}</div>}
  </section>
}

const dollars = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 })
const lowerBound = '仅按本池样本估算。漏采或缺价会使估算偏低，可视为下限。30 天容量按 7 天容量 × 30/7 折算。'

function mixed(estimate?: PoolCapacityEstimate) {
  if (!estimate?.sufficient || estimate.mixed_weekly_usd == null || estimate.mixed_monthly_usd == null) return null
  return { week: estimate.mixed_weekly_usd, month: estimate.mixed_monthly_usd }
}

function summaryText({ week, month }: { week: number; month: number }) {
  return `7d ~${dollars.format(week)} · 30d ~${dollars.format(month)}`
}

function addedPercent(refills: QuotaCycle['refills'] = []) {
  return refills.reduce((sum, refill) => sum + refill.added_pct, 0)
}

function CapacityFooter({ pool }: { pool: Summary['quota_pools'][number] }) {
  const { capacity_estimate: estimate, mixed_5h_usd: short } = pool
  const [expanded, setExpanded] = useState(false)
  const values = mixed(estimate)
  return <footer className="qcap">
    <div className="qcap-bar">
      <b>标准等效容量推算</b>
      <span title={lowerBound}>
        {short != null && `5h ~${dollars.format(short)} · `}
        {values ? summaryText(values) : '7d / 30d 样本积累中'}
      </span>
      <button aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? '收起' : '展开'}</button>
    </div>
    <div hidden={!expanded}>
      <div className="qcap-mixed">
        {windowKeys.map(k => {
          const standard = k === '5h' ? short : values?.week
          const added = addedPercent(pool[`refills_${k}`])
          return <div key={k}>
            {labels[k]}标准混合容量<strong>{standard == null ? '—' : dollars.format(standard)}</strong>
            {standard != null && added > 0 && <span>本轮 {labels[k]}含补满可用总容量 ≈{dollars.format(standard * (1 + added / 100))}</span>}
          </div>
        })}
        <div>30 天混合容量<strong>{values ? dollars.format(values.month) : '—'}</strong></div>
      </div>
    </div>
    {expanded && <>
      <small>
        {estimate && <>近 30 天 · {estimate.episode_count} 个已结算区间 · 7 天额度净降 {estimate.settled_drop_7d_pct.toFixed(2)}%
          {' · 已计价 $'}{estimate.reported_usd.toFixed(2)}
          {estimate.settled_until > 0 && ' · 截至 ' + stamp(estimate.settled_until, '7d')}
          {estimate.has_unpriced && ' · 部分用量缺价，估算为下限'}</>}
        {!values && ' 7 天容量需累计净降至少 3% 且已计价用量达 $1。'}
      </small>
      {estimate && estimate.models.length > 0 && <div className="qcap-table-wrap table-scroll">
        <table>
          <caption>按模型推算 · 非负最小二乘法（NNLS）</caption>
          <thead><tr><th>模型</th><th>样本</th><th>占比</th><th>7 天</th><th>30 天</th></tr></thead>
          <tbody>{estimate.models.map(m => <tr key={m.model}>
            <th scope="row">{m.model}</th><td>${m.sample_usd.toFixed(2)}</td><td>{m.share_pct.toFixed(1)}%</td>
            {m.weekly_usd == null || m.monthly_usd == null ? <td colSpan={2} className="muted">样本不足</td> :
              <><td title={m.pct_per_usd == null ? undefined : `每美元消耗 ${m.pct_per_usd.toFixed(4)}%`}>{dollars.format(m.weekly_usd)}</td>
                <td>{dollars.format(m.monthly_usd)}</td></>}
          </tr>)}</tbody>
        </table>
      </div>}
      {estimate?.residual && <ResidualPanel residual={estimate.residual} />}
    </>}
  </footer>
}

function ResidualPanel({ residual }: { residual: CapacityResidual }) {
  return <div className="qcap-residual">
    <div className="quota-row">
      <b>未解释残差 · 漏采核对</b><small>仅管理员</small>
      <span className={residual.suspect_untracked ? 'warning' : 'healthy'}>{residual.suspect_untracked ? '疑似漏采' : '基本吻合'}</span>
    </div>
    <div className="quota-row">
      <span>净残差 {residual.net_pct.toFixed(2)}% · 占降幅 {residual.share_pct.toFixed(1)}%</span>
      <span>空闲区间未解释降幅 {residual.idle_drop_pct.toFixed(2)}%</span>
    </div>
  </div>
}

type WindowProps = {
  windowKey: WindowKey; pool: string; left: number | null; reset: number | null; used?: number
  now: number; gap: number; history?: Trend['history']; refills: QuotaCycle['refills']
}

function QuotaWindow(props: WindowProps) {
  const { windowKey: key, left, reset, now, history, refills } = props
  // A new balance may be visible one reading before the refill is confirmed.
  const added = addedPercent(refills)
  const used = props.used ?? (left === null ? null : 100 - left + added)
  const pace = computePace(left, reset, windows[key], now, refills)
  const label = labels[key] + '剩余'
  return <div className={`quota-window quota-${key}`}>
    <div className="quota-row"><b>{label}</b><strong>{balance(left)}</strong></div>
    <div role="progressbar" aria-label={label + '额度'} aria-valuemin={0} aria-valuemax={100} aria-valuenow={left ?? undefined}
      className={left === null ? 'quota-track quota-unknown' : 'quota-track'}>
      {left !== null && <span style={{ width: left + '%', background: left <= 15 ? 'var(--alert)' : 'var(--accent)' }} />}
      {pace && reset !== null && <i style={{ left: pace.expected + '%' }}
        title={`${refills.length ? '补满后进度' : '周期进度'} ${(100 - pace.expected).toFixed(1)}% · 匀速应剩余 ${pace.expected.toFixed(1)}% · 重置于 ${dateTime(reset)}`} />}
    </div>
    <div className="quota-row muted">
      <span title={reset === null ? undefined : dateTime(reset)}>
        {reset === null ? '重置时间未知' : reset <= now ? '已到重置时间' : duration(reset - now) + '后重置'}
      </span>
      {pace && <span className={pace.diff > 1 ? 'quota-alert' : pace.diff < -1 ? 'quota-spare' : ''}>
        {paceText(pace.diff)}
      </span>}
    </div>
    <div className="quota-row quota-usage muted">
      <span>累计消耗 {balance(used)}</span>
      {refills.length > 0 && <>
        <span className="quota-spare">补满 {refills.length} 次 · 赠额 +{balance(added)}</span>
        <span>最近补满后消耗 {balance(used === null ? null : Math.max(0, used - added))}</span>
      </>}
    </div>
    {history && <Sparkline {...props} history={history} />}
  </div>
}

function Sparkline({ history, pool, windowKey: key, reset, now, gap, left, refills }: WindowProps & { history: Trend['history'] }) {
  const [expanded, setExpanded] = useState(false)
  const [pointer, setPointer] = useState<{ x: number; tolerance: number } | null>(null)
  const series = buildSparklineSeries(history, pool, key, reset, now, gap, refills)
  const { x0, x1, x, segments, nowX } = series
  const eta = left === 0 && (reset === null || now < reset) ? { kind: 'empty' } as const
    : left === null ? null : computeQuotaEta(segments.at(-1) ?? [], x0, reset, windows[key], now, gap, refills)
  const label = pool + ' ' + labels[key] + '额度走势'
  const sample = pointer && hoverSample(series, pointer.x, pointer.tolerance)
  const markers = refills.filter(({ at }) => at >= x0 && at <= now && at < x1)
    .sort((a, b) => a.at - b.at)
    .map(({ at, added_pct }) => ({ at, label: `${stamp(at, key)} 补满 +${balance(added_pct)}` }))

  return <>
    <div className="quota-row spark-heading">
      <span>{reset === null ? '最近 ' + key : '当前 ' + key + ' 周期'}</span>
      {eta && <span className={eta.kind === 'enough' ? '' : 'quota-alert'}>
        {eta.kind === 'empty' ? '已耗尽' : eta.kind === 'enough' ? '按当前节奏重置前够用' :
          `按当前节奏约 ${duration(eta.seconds)} 后耗尽`}
      </span>}
    </div>
    <button className="quota-spark" aria-label={label + '图'} aria-expanded={expanded}
      aria-description={markers.length ? markers.map(marker => marker.label).join('；') : undefined}
      onClick={() => setExpanded(!expanded)} onPointerLeave={() => setPointer(null)}>
      <svg width="100%" height="100%" aria-hidden="true"
        onPointerMove={event => {
          if (event.pointerType === 'touch') return
          const box = event.currentTarget.getBoundingClientRect()
          setPointer({ x: Math.max(0, Math.min(100, (event.clientX - box.left) / box.width * 100)), tolerance: 400 / box.width })
        }}>
        {[0, 50, 100].map(y => <line key={y} y1={y + '%'} y2={y + '%'} x2="100%" stroke="var(--line)" />)}
        {[...markers, { at: x1 }].map(({ at }, i) => {
          const start = markers[i - 1]?.at ?? x0
          const elapsed = (at - start) / (x1 - start) * 100
          return <line key={at} x1={x(start) + '%'} x2={x(at) + '%'} y2={elapsed + '%'}
            stroke="currentColor" strokeDasharray="4 4" opacity=".6" />
        })}
        <line x1={nowX + '%'} x2={nowX + '%'} y2="100%" stroke="var(--muted)" strokeDasharray="2 2" />
        {segments.map(points => {
          const first = points[0]
          const last = points[points.length - 1]
          const path = `M${Math.max(0, x(first.at))} ${100 - first.left}` +
            points.slice(1).map(p => `H${x(p.at)}V${100 - p.left}`).join('')
          return <g key={first.at}>
            <svg viewBox="0 0 100 100" preserveAspectRatio="none" overflow="visible">
              <path d={path + `V100H${Math.max(0, x(first.at))}Z`} fill="currentColor" style={{ opacity: 'var(--spark-fill, .09)' }} />
              <path d={path} fill="none" stroke="currentColor" strokeWidth="1.7" vectorEffect="non-scaling-stroke" />
            </svg>
            <circle cx={x(last.at) + '%'} cy={100 - last.left + '%'} r="2.5" fill="currentColor" />
          </g>
        })}
        {markers.map(({ at, label }) => <g key={at} stroke="var(--accent)">
          <line x1={x(at) + '%'} x2={x(at) + '%'} y2="100%" strokeDasharray="3 2" />
          <circle cx={x(at) + '%'} cy="0" r="3.5" fill="var(--accent)"><title>{label}</title></circle>
        </g>)}
        {sample && <line x1={sample.x + '%'} x2={sample.x + '%'} y2="100%" stroke="var(--ink)" />}
      </svg>
      {!segments.length && <span className="spark-empty">暂无数据</span>}
    </button>
    <output className="quota-row spark-axis" aria-label={label + '读数'} aria-live="off">
      <span>{stamp(x0, key)}</span>
      {sample && <span className="spark-tip">
        {stamp(sample.at, key)} · {sample.left !== null ? `剩余 ${sample.left.toFixed(1)}% · ${paceText(-sample.delta)}` : '暂无数据'}
      </span>}
      <span>{stamp(x1, key)}</span>
    </output>
  </>
}
