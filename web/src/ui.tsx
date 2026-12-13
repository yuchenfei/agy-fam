import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { ApiError, type Usage } from './api'

export const count = new Intl.NumberFormat('zh-CN').format
export const percent = new Intl.NumberFormat('zh-CN', { style: 'percent', maximumFractionDigits: 1 }).format
export const dateTime = (seconds: number) => new Date(seconds * 1000).toLocaleString('zh-CN', { hour12: false })
export const total = (usage: Usage) => usage.input_tokens + usage.cached_tokens + usage.output_tokens
export const ratio = (part: number, all: number) => all > 0 ? percent(part / all) : '—'
export const age = (seen: number, now: number) => Math.max(0, Math.floor((now - seen) / 60))
export const message = (error: unknown) => error instanceof ApiError ? error.message : '连接失败，请重试'
export const osLabel = { macos: 'macOS', linux: 'Linux', windows: 'Windows' }
export const roleLabel = { admin: '管理员', member: '成员' }

const compactNumber = new Intl.NumberFormat('en-US', { maximumFractionDigits: 2, useGrouping: false }).format
const tokenUnits = [
  [1_000_000_000, 'B'],
  [1_000_000, 'M'],
  [1_000, 'K'],
] as const

function formatTokens(value: number) {
  if (!Number.isFinite(value) || value < 0) return '—'
  if (value < 1_000) return count(value)
  for (let i = tokenUnits.length - 1; i >= 0; i--) {
    const [scale, unit] = tokenUnits[i]
    const scaled = Math.round((value / scale) * 100) / 100
    if (scaled < 1_000 || i === 0) return compactNumber(scaled) + unit
  }
  return count(value)
}

export function Tokens({ value }: { value: number }) {
  if (!Number.isFinite(value) || value < 0) return <>—</>
  return <span title={count(value)}>{formatTokens(value)}</span>
}

const dollars = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' }).format
const exactDollars = new Intl.NumberFormat('en-US', {
  style: 'currency',
  currency: 'USD',
  minimumFractionDigits: 2,
  maximumFractionDigits: 6,
}).format

function formatCost(value: number) {
  return value > 0 && value < 0.01 ? '<$0.01' : dollars(value)
}

export function Cost({ value }: { value: number | null | undefined }) {
  if (value == null || !Number.isFinite(value) || value < 0) return <>—</>
  return <span title={`${exactDollars(value)}（按官方 API 标价估算）`}>{formatCost(value)}</span>
}

export function useClock() {
  const [now, setNow] = useState(() => Date.now() / 1000)
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now() / 1000), 1000)
    return () => window.clearInterval(timer)
  }, [])
  return now
}

export function useResource<T>(load: (signal: AbortSignal) => Promise<T>, expired: () => void, refreshMs?: number) {
  const [revision, setRevision] = useState(0)
  const [result, setResult] = useState<{ load: typeof load; revision: number; data?: T; error?: string }>()
  useEffect(() => {
    const controller = new AbortController()
    let pending = false
    async function refresh() {
      if (pending) return
      pending = true
      try {
        const data = await load(controller.signal)
        if (!controller.signal.aborted) setResult({ load, revision, data })
      } catch (error) {
        if (controller.signal.aborted) return
        if (error instanceof ApiError && error.status === 401) expired()
        else
          setResult((prev) =>
            prev && prev.load === load && prev.revision === revision && prev.data !== undefined
              ? { ...prev, error: message(error) }
              : { load, revision, error: message(error) },
          )
      } finally {
        pending = false
      }
    }
    void refresh()
    const timer =
      refreshMs === undefined
        ? undefined
        : window.setInterval(() => {
            if (typeof document === 'undefined' || !document.hidden) void refresh()
          }, refreshMs)
    function onVisible() {
      if (typeof document !== 'undefined' && !document.hidden) void refresh()
    }
    if (refreshMs !== undefined && typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisible)
    }
    return () => {
      controller.abort()
      window.clearInterval(timer)
      if (refreshMs !== undefined && typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisible)
      }
    }
  }, [load, expired, revision, refreshMs])
  const current = result?.load === load && result.revision === revision ? result : undefined
  return { data: current?.data, error: current?.error, retry: () => setRevision((value) => value + 1) }
}

export function LoadState({ error, retry }: { error?: string; retry: () => void }) {
  return error
    ? <div className="panel flex flex-wrap items-center gap-4" role="alert"><span>{error}</span><button onClick={retry}>重试</button></div>
    : <p className="panel muted" role="status">正在加载…</p>
}

export function Table({ columns, children }: { columns: string[]; children: ReactNode }) {
  return <div className="table-scroll"><table><thead><tr>
    {columns.map((column) => <th key={column} scope="col">{column}</th>)}
  </tr></thead><tbody>{children}</tbody></table></div>
}

export function Modal({ title, children, close, busy = false }: {
  title: string; children: ReactNode; close: () => void; busy?: boolean
}) {
  const id = useId()
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => { ref.current?.showModal() }, [])
  return <dialog ref={ref} aria-labelledby={id} onCancel={(event) => {
    event.preventDefault()
    if (!busy) close()
  }}><h2 id={id}>{title}</h2>{children}</dialog>
}

export function TokenResult({ title, webToken, ingestToken, initialDevice = false, close }: {
  title: string; webToken?: string; ingestToken?: string; initialDevice?: boolean; close: () => void
}) {
  const fields: [label: string, value: string][] = []
  if (webToken) {
    const link = new URL('/', window.location.origin)
    link.searchParams.set('token', webToken)
    fields.push(['首次激活链接', link.href], ['激活 Token', webToken])
  }
  if (ingestToken) fields.push([initialDevice ? '初始设备 Token' : '新设备 Token', ingestToken])
  const command = ingestToken && !initialDevice ? `~/.local/bin/agy-agent config set token ${ingestToken}` : undefined

  return <Modal title={title} close={close}>
    <p className="muted">请先复制并妥善保存。关闭后将无法再次查看。</p>
    {fields.map(([label, value]) => <div className="token-field" key={label}>
      <label>{label}<input readOnly value={value} onFocus={(event) => event.currentTarget.select()} /></label>
      <Copy text={value} />
    </div>)}
    {webToken && !initialDevice && <p className="muted mt-3">本次重置不影响设备上报。</p>}
    {command && <div className="token-field"><p>在每台设备上更新 Token</p><pre><code>{command}</code></pre><Copy text={command} /></div>}
    <div className="dialog-actions"><button className="primary" onClick={close}>完成</button></div>
  </Modal>
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="muted empty">{children}</p>
}

function copyWithSelection(text: string) {
  // Direct HTTP on the LAN or a clipboard permission denial can require a selection.
  const field = document.createElement('textarea')
  field.value = text
  field.readOnly = true
  field.style.position = 'fixed'
  field.style.opacity = '0'
  const parent = document.querySelector('dialog[open]') ?? document.body
  const focus = document.activeElement
  parent.append(field)
  try {
    field.select()
    if (!document.execCommand('copy')) throw new Error('copy')
  } finally {
    field.remove()
    if (focus instanceof HTMLElement) focus.focus()
  }
}

export function Copy({ text }: { text: string }) {
  const [status, setStatus] = useState('')
  async function copy() {
    try {
      if (navigator.clipboard) await navigator.clipboard.writeText(text).catch(() => copyWithSelection(text))
      else copyWithSelection(text)
      setStatus('已复制')
    } catch {
      setStatus('复制失败，请手动复制')
    }
  }
  return <span className="flex flex-wrap items-center gap-2"><button type="button" onClick={() => void copy()}>复制</button><span className="muted" role="status">{status}</span></span>
}
