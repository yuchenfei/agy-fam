import { useCallback, useEffect, useState } from 'react'
import { api, ApiError, type Pool, type QuotaCycle, type Range, type Summary, type Usage } from './api'
import { Cost, count, dateTime, Empty, LoadState, osLabel, ratio, Table, Tokens, total, useResource } from './ui'
import { QuotaCards } from './QuotaCards'
import { Trends } from './TrendsPanel'

export type Selection = { range: Range; pool: Pool; cycleEnd?: number }
type FilterProps = Selection & { change: (selection: Selection) => void }
type Props = Selection & { viewerId: number; selectCycle: (end?: number) => void; expired: () => void }

const ranges: { value: Range; label: string }[] = [
  { value: '5h', label: '本轮 5h' }, { value: '7d', label: '本轮 7d' }, { value: '30d', label: '近 30 天' },
]

export function DashboardFilters({ range, pool, change }: FilterProps) {
  return <div className="dashboard-filters">
    <select aria-label="额度池" value={pool} onChange={event => change({ range, pool: event.target.value as Pool })}>
      <option value="gemini">Gemini</option>
      <option value="claude">Claude &amp; GPT</option>
    </select>
    <fieldset className="range"><legend className="sr-only">用量统计范围</legend>
      {ranges.map(({ value, label }) => <label key={value}>
        <input type="radio" name="range" checked={range === value} onChange={() => change({ range: value, pool })} />
        <span>{label}</span>
      </label>)}
    </fieldset>
  </div>
}

function Timestamp({ at }: { at: number }) {
  return <time dateTime={new Date(at * 1000).toISOString()}>{dateTime(at)}</time>
}

function CycleSummary({ range, pool, cycle, cycleEnd, selectCycle }: Selection & {
  cycle?: QuotaCycle; selectCycle: Props['selectCycle']
}) {
  // A forward link may have landed on the live cycle. Follow it through the next reset.
  useEffect(() => {
    if (cycleEnd !== undefined && cycle?.current) selectCycle()
  }, [cycleEnd, cycle?.current, selectCycle])
  if (!cycle) return null
  const refilled = cycle.refills.reduce((sum, event) => sum + event.added_pct, 0)
  return <section className="panel cycle-summary" aria-labelledby="cycle-title" data-current={cycle.current}>
    <h2 id="cycle-title">{pool === 'gemini' ? 'Gemini' : 'Claude & GPT'} · {cycle.current ? '本轮' : '历史周期'} {range}</h2>
    <div className="cycle-actions">
      <button disabled={cycle.previous === null} onClick={() => selectCycle(cycle.previous ?? undefined)}>上一轮</button>
      <button disabled={cycle.next === null} onClick={() => selectCycle(cycle.next ?? undefined)}>下一轮</button>
      {!cycle.current && <button onClick={() => selectCycle()}>回到当前</button>}
    </div>
    {cycle.end === null ? <p>当前空闲，尚未开启新周期</p> : <p>
      {cycle.start !== null && <><Timestamp at={cycle.start} /> 起 · </>}官方截止 <Timestamp at={cycle.end} />
      {cycle.current && '（统计至当前）'}
    </p>}
    {cycle.incomplete && <span className="status warning">数据不完整 · 采样不足，可能漏记补满</span>}
    {cycle.end !== null && <p className="cycle-usage">
      <span><strong>累计消耗 {cycle.used_pct === null ? '—' : `${count(cycle.used_pct)}%`}</strong>
        {refilled > 0 && <span className="refill-total">（含补满 +{count(refilled)}%）</span>}
      </span>
      {cycle.refills.length > 0 && cycle.used_pct !== null && <span>最近补满后消耗 {count(Math.max(0, cycle.used_pct - refilled))}%</span>}
    </p>}
    {cycle.refills.length > 0 && <ul aria-label="补满明细">
      {cycle.refills.map(({ at, added_pct }) => <li key={at}><Timestamp at={at} /> 补满 +{count(added_pct)}%</li>)}
    </ul>}
  </section>
}

function UsageCost({ totals }: { totals: Usage }) {
  if (totals.est_cost_usd === null && (total(totals) || totals.request_count)) return <>未知</>
  return <><Cost value={totals.est_cost_usd ?? 0} />{totals.partial && '（仅含已计价部分）'}</>
}

function Share({ value }: { value?: string | null }) {
  return value ? <span className="usage-share"> ({value})</span> : null
}

function UsageCells({
  totals,
  tokenShare,
  costShare,
}: {
  totals: Usage
  tokenShare?: string | null
  costShare?: string | null
}) {
  return <>
    <td><Tokens value={total(totals)} /><Share value={tokenShare} /></td>
    <td>{count(totals.request_count)}</td>
    <td><UsageCost totals={totals} /><Share value={costShare} /></td>
  </>
}

export function Overview({ range, pool = 'gemini', cycleEnd, selectCycle, expired, viewerId, change }: Props & FilterProps) {
  const load = useCallback(async (signal: AbortSignal) => {
    const data = await api.summary(range, signal, pool, cycleEnd)
    if (data.members.some(member => member.is_self && member.member_id !== viewerId)) throw new ApiError(401, '会话已切换')
    return data
  }, [range, pool, cycleEnd, viewerId])
  const { data, error, retry } = useResource(load, expired, 30_000)
  const [live, setLive] = useState<Pick<Summary, 'quota_pools' | 'quota_history' | 'probe_status'>>()
  useEffect(() => {
    if (!data) return
    const { quota_pools, quota_history, probe_status } = data
    setLive({ quota_pools, quota_history, probe_status })
  }, [data])
  const quota = data ?? live
  return <div className="stack">
    {quota && <QuotaCards data={quota} />}
    <div className="usage-heading" role="group" aria-labelledby="usage-title">
      <h2 id="usage-title">用量统计</h2>
      <DashboardFilters range={range} pool={pool} change={change} />
    </div>
    {!data || error ? <LoadState error={error} retry={retry} /> : <>
      <CycleSummary range={range} pool={pool} cycle={data.cycle} cycleEnd={cycleEnd} selectCycle={selectCycle} />
      {data.cycle?.end !== null && <MemberComparison data={data} range={range} pool={pool} />}
    </>}
  </div>
}

function MemberComparison({ data, range, pool }: Selection & { data: Summary }) {
  const allTokens = data.members.reduce((sum, member) => sum + total(member.totals), 0)
  const allCost = data.members.reduce((sum, member) => sum + (member.totals.est_cost_usd ?? 0), 0)
  return <section className="panel member-comparison" aria-labelledby="member-usage-title">
    <div className="section-heading">
      <h2 id="member-usage-title">成员用量对比{range === '30d' && <small className="muted"> · {pool === 'gemini' ? 'Gemini' : 'Claude & GPT'} · 近 30 天</small>}</h2>
      <span className="muted">{data.visibility_mode === 'transparent' ? '实名透明' : '其他成员合计'}</span>
    </div>
    {data.members.length === 0 ? <Empty>该时段暂无成员用量</Empty> :
      <Table columns={['成员', '总 Token', '调用次数', '等效费用', '缓存命中率']}>
        {data.members.map(({ member_id, member_name, is_self, totals }) => {
          const memberTokens = total(totals)
          const memberCost = totals.est_cost_usd ?? (memberTokens || totals.request_count ? null : 0)
          return <tr key={member_id ?? 'others'} className={is_self ? 'self' : ''}>
            <th scope="row">{member_name ?? (is_self ? '自己' : '其他成员')}{is_self && member_name && <span className="self-label">我</span>}</th>
            <UsageCells
              totals={totals}
              tokenShare={allTokens > 0 ? ratio(memberTokens, allTokens) : null}
              costShare={allCost > 0 && memberCost !== null ? ratio(memberCost, allCost) : null}
            />
            <td>{ratio(totals.cached_tokens, totals.input_tokens + totals.cached_tokens)}</td>
          </tr>
        })}
      </Table>}
  </section>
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

export function MyDetails({ range, pool = 'gemini', cycleEnd, selectCycle, expired, viewerId }: Props) {
  const load = useCallback(async (signal: AbortSignal) => {
    const data = await api.details(range, signal, pool, cycleEnd)
    if (data.trend && data.trend.viewer_id !== viewerId) throw new ApiError(401, '会话已切换')
    return data
  }, [range, pool, cycleEnd, viewerId])
  const { data, error, retry } = useResource(load, expired, 30_000)
  if (!data) return <LoadState error={error} retry={retry} />
  const cycleSummary = <CycleSummary range={range} pool={pool} cycle={data.cycle} cycleEnd={cycleEnd} selectCycle={selectCycle} />
  if (data.cycle?.end === null) return cycleSummary
  const pilot = data.by_source.find(({ source }) => source === 'hermes-pilot')
  const familySources = data.by_source.filter(({ source }) => source !== 'hermes-pilot')
  const trend = data.trend
  const full = trend ? dateTime(trend.start) + ' – ' + dateTime(trend.end) : range
  return <div className="stack">
    {cycleSummary}
    {trend && <section className="panel">
      <Trends key={`${viewerId}:${range}:${pool}:${data.cycle?.end}:${trend.visibility_mode}`} range={range} data={trend}
        pool={pool === 'gemini' ? 'Gemini' : 'Claude & GPT'} cycle={data.cycle} />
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
