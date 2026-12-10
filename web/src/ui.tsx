import { useEffect, useState, type ReactNode } from 'react'
import { ApiError, type Usage } from './api'

export const count = new Intl.NumberFormat('zh-CN').format
export const percent = new Intl.NumberFormat('zh-CN', { style: 'percent', maximumFractionDigits: 1 }).format
export const dateTime = (seconds: number) => new Date(seconds * 1000).toLocaleString('zh-CN', { hour12: false })
export const total = (usage: Usage) => usage.input_tokens + usage.cached_tokens + usage.output_tokens
export const ratio = (part: number, all: number) => all > 0 ? percent(part / all) : '—'
export const age = (seen: number, now: number) => Math.max(0, Math.floor((now - seen) / 60))
export const message = (error: unknown) => error instanceof ApiError ? error.message : '连接失败，请重试'
export const osLabel = { macos: 'macOS', linux: 'Linux', windows: 'Windows' }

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
        else setResult({ load, revision, error: message(error) })
      } finally {
        pending = false
      }
    }
    void refresh()
    const timer = refreshMs === undefined ? undefined : window.setInterval(refresh, refreshMs)
    return () => {
      controller.abort()
      window.clearInterval(timer)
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
