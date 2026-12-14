import { useCallback } from 'react'
import { api, ApiError, type Range, type Usage } from './api'
import { Cost, count, dateTime, Empty, LoadState, osLabel, ratio, Table, Tokens, total, useResource } from './ui'
import { QuotaCards } from './QuotaCards'
import { Trends } from './TrendsPanel'

type Props = { range: Range; expired: () => void }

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

export function Overview({ range, expired }: Props) {
  const load = useCallback((signal: AbortSignal) => api.summary(range, signal), [range])
  const { data, error, retry } = useResource(load, expired, 30_000)
  if (!data) return <LoadState error={error} retry={retry} />
  const allTokens = data.members.reduce((sum, member) => sum + total(member.totals), 0)
  const allCost = data.members.reduce((sum, member) => sum + (member.totals.est_cost_usd ?? 0), 0)
  return <div className="stack">
    <QuotaCards data={data} />
    <section className="panel" aria-labelledby="member-usage-title">
      <div className="section-heading"><h2 id="member-usage-title">成员用量对比</h2><span className="muted">{data.visibility_mode === 'transparent' ? '实名透明' : '其他成员合计'}</span></div>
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
