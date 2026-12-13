import { useCallback } from 'react'
import { api, ApiError, type Range, type Summary, type Usage } from './api'
import { age, Cost, count, dateTime, Empty, LoadState, osLabel, percent, ratio, Table, Tokens, total, useClock, useResource } from './ui'
import { Trends } from './TrendsPanel'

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

function UsageCost({ totals }: { totals: Usage }) {
  if (totals.est_cost_usd === null && (total(totals) || totals.request_count)) return <>未知</>
  return <><Cost value={totals.est_cost_usd ?? 0} />{totals.partial && '（仅含已计价部分）'}</>
}

function UsageCells({ totals }: { totals: Usage }) {
  return <>
    <td><Tokens value={total(totals)} /></td>
    <td>{count(totals.request_count)}</td>
    <td><UsageCost totals={totals} /></td>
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

function Breakdown({
  title,
  rows,
  footer,
}: {
  title: string
  rows: { key: string; label: string; totals: Usage }[]
  footer?: { label: string; totals: Usage }
}) {
  return <section className="panel"><h2>{title}</h2>{rows.length === 0 ? <Empty>该时段暂无用量</Empty> :
    <Table columns={['名称', '总 Token', '调用次数', '等效费用']}>
      {rows.map(({ key, label, totals }) => <tr key={key}><th scope="row">{label}</th><UsageCells totals={totals} /></tr>)}
      {footer && <tr className="summary-row"><th scope="row">{footer.label}</th><UsageCells totals={footer.totals} /></tr>}
    </Table>}
  </section>
}

export function MyDetails({ range, expired, viewerId }: Props & { viewerId: number }) {
  const load = useCallback(async (signal: AbortSignal) => {
    const data = await api.details(range, signal)
    if (data.trend && data.trend.viewer_id !== viewerId) throw new ApiError(401, '会话已切换')
    return data
  }, [range, viewerId])
  const { data, error, retry } = useResource(load, expired, 30_000)
  if (!data) return <LoadState error={error} retry={retry} />
  const pilot = data.by_source.find(({ source }) => source === 'hermes-pilot')
  const familySources = data.by_source.filter(({ source }) => source !== 'hermes-pilot')
  const trend = data.trend
  const full = trend ? dateTime(trend.start) + ' – ' + dateTime(trend.end) : range
  return <div className="stack">
    {trend && <section className="panel">
      <Trends key={viewerId + range + trend.visibility_mode} range={range} data={trend} />
    </section>}
    <div className="section-heading">
      <h2>我的用量 · 完整范围 <small className="muted">{full}</small></h2>
      <span><Tokens value={total(data.totals)} /> Token · {count(data.totals.request_count)} 次调用 · 等效费用 <UsageCost totals={data.totals} /></span>
    </div>
    <div className="breakdown-grid">
      <Breakdown
        title="按采集源"
        rows={familySources.map(({ source, totals }) => ({ key: source, label: source, totals }))}
        footer={{ label: 'ALL', totals: data.totals }}
      />
      <Breakdown title="按模型" rows={data.by_model.map(({ model, totals }) => ({ key: model, label: model, totals }))} />
      <Breakdown title="按设备" rows={data.by_device.map(({ device_id, device_name, os, totals }) => ({ key: device_id, label: `${device_name} · ${osLabel[os]}`, totals }))} />
    </div>
    {pilot && <section className="panel" aria-labelledby="hermes-pilot-title">
      <h2 id="hermes-pilot-title">Hermes 独立试点额度（不计入家庭池）</h2>
      {data.pilot_by_model && data.pilot_by_model.length > 0 ? (
        <Table columns={['模型', '总 Token', '调用次数', '等效费用']}>
          {data.pilot_by_model.map(({ model, totals }) => <tr key={model}>
            <th scope="row">{model}</th><UsageCells totals={totals} />
          </tr>)}
          <tr className="summary-row"><th scope="row">ALL</th><UsageCells totals={pilot.totals} /></tr>
        </Table>
      ) : (
        <Table columns={['总 Token', '调用次数', '等效费用']}>
          <tr><UsageCells totals={pilot.totals} /></tr>
        </Table>
      )}
    </section>}
  </div>
}
