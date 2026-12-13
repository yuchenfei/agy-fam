import { useCallback } from 'react'
import { api, type Details, type Range, type Summary, type Usage } from './api'
import { age, Cost, count, dateTime, Empty, LoadState, osLabel, percent, ratio, Table, Tokens, total, useClock, useResource } from './ui'

type Props = { range: Range; expired: () => void }

function countdown(reset: number | null, now: number) {
  if (reset === null) return '重置时间未知'
  if (reset <= now) return '已到重置时间'
  const minutes = Math.ceil((reset - now) / 60)
  const parts = [
    [Math.floor(minutes / 1440), ' 天'],
    [Math.floor(minutes / 60) % 24, ' 小时'],
    [minutes % 60, ' 分钟'],
  ] as const
  return `${parts.filter(([value]) => value > 0).map(([value, unit]) => `${value}${unit}`).join(' ')}后重置`
}

function QuotaWindow({ label, remaining, reset, now }: { label: string; remaining: number | null; reset: number | null; now: number }) {
  return <div className="quota-window">
    <div className="flex items-baseline justify-between gap-2"><span>{label}剩余</span><strong>{remaining === null ? '未知' : percent(remaining / 100)}</strong></div>
    {remaining === null ? <div className="quota-unknown" /> : <progress aria-label={`${label}剩余额度`} max={100} value={remaining} className={remaining <= 15 ? 'low' : ''} />}
    <p className="muted" title={reset === null ? undefined : dateTime(reset)}>{countdown(reset, now)}</p>
  </div>
}

function Probe({ probe, now }: { probe: Summary['probe_status']; now: number }) {
  const updated = probe.last_seen_at === null ? '尚未收到探针心跳' : `更新于 ${age(probe.last_seen_at, now)} 分钟前`
  const stale = probe.stale || probe.last_seen_at === null || now - probe.last_seen_at > probe.stale_after_minutes * 60
  return <span className={`status ${stale ? 'warning' : 'healthy'}`} title={`探针超时阈值 ${probe.stale_after_minutes} 分钟`}>
    {stale && probe.last_seen_at !== null ? `探针超时 · ${updated}` : updated}
  </span>
}

function UsageCells({ totals }: { totals: Usage }) {
  return <>
    <td><Tokens value={total(totals)} /></td>
    <td>{count(totals.request_count)}</td>
    <td><Cost value={totals.est_cost_usd} /></td>
  </>
}

export function Overview({ range, expired }: Props) {
  const load = useCallback((signal: AbortSignal) => api.summary(range, signal), [range])
  const { data, error, retry } = useResource(load, expired, 30_000)
  const now = useClock()
  if (!data) return <LoadState error={error} retry={retry} />
  const all = data.members.reduce((sum, member) => sum + total(member.totals), 0)
  return <div className="stack">
    <section aria-labelledby="quota-title">
      <div className="section-heading"><h2 id="quota-title">共享池限额</h2><Probe probe={data.probe_status} now={now} /></div>
      {data.quota_pools.length === 0 ? <div className="panel"><Empty>等待探针上报共享池限额</Empty></div> :
        <div className="pool-grid">{data.quota_pools.map((pool) => <article className="panel quota-card" key={pool.pool_name}>
          <h3>{pool.pool_name}</h3>
          <QuotaWindow label="5 小时" remaining={pool.remaining_5h_pct} reset={pool.reset_5h_at} now={now} />
          <QuotaWindow label="7 天" remaining={pool.remaining_7d_pct} reset={pool.reset_7d_at} now={now} />
          <p className="muted" title={dateTime(pool.captured_at)}>额度采集于 {age(pool.captured_at, now)} 分钟前</p>
        </article>)}</div>}
    </section>
    <section className="panel" aria-labelledby="member-usage-title">
      <div className="section-heading"><h2 id="member-usage-title">成员用量对比</h2><span className="muted">{data.visibility_mode === 'transparent' ? '实名透明' : '其他成员合计'}</span></div>
      {data.members.length === 0 ? <Empty>该时段暂无成员用量</Empty> :
        <Table columns={['成员', '总 Token', '调用次数', '等效费用', '缓存命中率', 'Token 占比']}>
          {data.members.map(({ member_id, member_name, is_self, totals }) => <tr key={member_id ?? 'others'} className={is_self ? 'self' : ''}>
            <th scope="row">{member_name ?? (is_self ? '自己' : '其他成员')}{is_self && member_name && <span className="self-label">我</span>}</th>
            <UsageCells totals={totals} />
            <td>{ratio(totals.cached_tokens, totals.input_tokens + totals.cached_tokens)}</td><td>{ratio(total(totals), all)}</td>
          </tr>)}
        </Table>}
    </section>
  </div>
}

const chartScale = {
  '5h': { width: 900, bars: 20 },
  '7d': { width: 21600, bars: 28 },
  '30d': { width: 86400, bars: 30 },
}

function Trend({ data, now }: { data: Details; now: number }) {
  if (data.time_series.length === 0) return <Empty>该时段暂无上报</Empty>
  const { width, bars } = chartScale[data.range]
  // Anchor the bins to the start of the requested range so the rightmost bin includes current data.
  const start = Math.floor(now) - width * bars
  const values = Array<number>(bars).fill(0)
  for (const point of data.time_series) {
    const offset = Math.floor((point.bucket_start - start) / width)
    const index = Math.min(bars - 1, Math.max(0, offset))
    values[index] += total(point.totals)
  }
  const peak = Math.max(1, ...values)
  return <figure aria-label="按时间统计的 Token 用量">
    <div className="chart" aria-hidden="true">
      {values.map((value, index) => <div className="chart-column" key={index} title={`${dateTime(start + index * width)} · ${count(value)} Token`}>
        <div className="chart-bar" style={{ height: `${(value / peak) * 100}%` }} />
      </div>)}
    </div>
    <figcaption className="flex flex-wrap justify-between gap-x-4 muted"><span>{dateTime(start)}</span><span>峰值 <Tokens value={Math.max(...values)} /> Token</span><span>{dateTime(now)}</span></figcaption>
    <details className="mt-4"><summary>查看时间段数据</summary><Table columns={['时间段起点', '总 Token']}>
      {values.map((value, index) => <tr key={index}><th scope="row">{dateTime(start + index * width)}</th><td><Tokens value={value} /></td></tr>)}
    </Table></details>
  </figure>
}

function Breakdown({ title, rows }: { title: string; rows: { key: string; label: string; totals: Usage }[] }) {
  return <section className="panel"><h2>{title}</h2>{rows.length === 0 ? <Empty>该时段暂无用量</Empty> :
    <Table columns={['名称', '总 Token', '调用次数', '等效费用']}>
      {rows.map(({ key, label, totals }) => <tr key={key}><th scope="row">{label}</th><UsageCells totals={totals} /></tr>)}
    </Table>}
  </section>
}

export function MyDetails({ range, expired }: Props) {
  const load = useCallback((signal: AbortSignal) => api.details(range, signal), [range])
  const { data, error, retry } = useResource(load, expired)
  if (!data) return <LoadState error={error} retry={retry} />
  const pilot = data.by_source.find(({ source }) => source === 'hermes-pilot')
  const familySources = data.by_source.filter(({ source }) => source !== 'hermes-pilot')
  return <div className="stack">
    <section className="panel">
      <div className="section-heading">
        <h2>家庭池 Token 用量趋势</h2>
        <span><Tokens value={total(data.totals)} /> Token · {count(data.totals.request_count)} 次调用 · 等效费用 <Cost value={data.totals.est_cost_usd} /></span>
      </div>
      <Trend data={data} now={Date.now() / 1000} />
    </section>
    <div className="breakdown-grid">
      <Breakdown title="按采集源" rows={familySources.map(({ source, totals }) => ({ key: source, label: source, totals }))} />
      <Breakdown title="按模型" rows={data.by_model.map(({ model, totals }) => ({ key: model, label: model, totals }))} />
      <Breakdown title="按设备" rows={data.by_device.map(({ device_id, device_name, os, totals }) => ({ key: device_id, label: `${device_name} · ${osLabel[os]}`, totals }))} />
    </div>
    {pilot && <section className="panel" aria-labelledby="hermes-pilot-title">
      <h2 id="hermes-pilot-title">Hermes 独立试点额度（不计入家庭池）</h2>
      <Table columns={['总 Token', '调用次数', '等效费用']}>
        <tr><UsageCells totals={pilot.totals} /></tr>
      </Table>
      {data.pilot_by_model && data.pilot_by_model.length > 0 &&
        <Table columns={['模型', '总 Token', '调用次数', '等效费用']}>
          {data.pilot_by_model.map(({ model, totals }) => <tr key={model}>
            <th scope="row">{model}</th><UsageCells totals={totals} />
          </tr>)}
        </Table>}
    </section>}
  </div>
}
