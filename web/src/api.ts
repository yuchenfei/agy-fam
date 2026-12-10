// Wire shapes from crates/protocol/src/{dashboard,ingest,members}.rs.
export type Range = '5h' | '7d' | '30d'
export type Role = 'admin' | 'member'
export type Visibility = 'transparent' | 'anonymous_others'
export type Os = 'macos' | 'linux' | 'windows'
export type Member = { id: number; name: string; role: Role }
export type Usage = {
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  thinking_tokens: number
  request_count: number
  est_cost_usd: number | null
}
export type Summary = {
  range: Range
  visibility_mode: Visibility
  probe_status: { stale: boolean; device_id: string | null; last_seen_at: number | null; stale_after_minutes: number }
  quota_pools: {
    pool_name: string
    captured_at: number
    source_device_id: string | null
    remaining_5h_pct: number | null
    reset_5h_at: number | null
    remaining_7d_pct: number | null
    reset_7d_at: number | null
  }[]
  members: { member_id: number | null; member_name: string | null; is_self: boolean; totals: Usage }[]
}
export type Details = {
  range: Range
  totals: Usage
  by_source: { source: string; totals: Usage }[]
  by_model: { model: string; totals: Usage }[]
  by_device: { device_id: string; device_name: string; os: Os; totals: Usage }[]
  time_series: { bucket_start: number; totals: Usage }[]
}
export type Guide = { macos_command: string; linux_command: string; windows_command: string }
export type AdminMember = Member & { enabled: boolean; created_at: number }
export type Credentials = { member: AdminMember; web_token: string; ingest_token: string }
export type Device = {
  id: string
  member_id: number
  device_name: string
  os: Os
  agent_version: string
  is_quota_probe: boolean
  last_seen_at: number
}
export type Settings = { visibility_mode: Visibility; probe_stale_minutes: number }

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message)
  }
}

async function request<T>(path: string, method = 'GET', body?: object, signal?: AbortSignal): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {
    method, signal, credentials: 'same-origin',
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (!response.ok) {
    const detail = await response.json().catch(() => null)
    const message = response.status === 401 ? '凭证无效或登录已过期'
      : response.status === 403 ? '需要管理员权限'
      : detail?.error ?? `请求失败（${response.status}）`
    throw new ApiError(response.status, message)
  }
  return (response.status === 204 ? undefined : await response.json()) as T
}

type Health = { status: 'ok'; version: string; repository: string }

async function health(signal: AbortSignal): Promise<Health> {
  const response = await fetch('/healthz', { signal, cache: 'no-store', credentials: 'omit' })
  if (!response.ok) throw new ApiError(response.status, `请求失败（${response.status}）`)
  return response.json()
}

export const api = {
  health,
  login: (token: string) => request<{ member: Member }>('/auth/login', 'POST', { token }),
  viewer: () => request<Member>('/auth/me'),
  logout: () => request<void>('/auth/logout', 'POST'),
  summary: (range: Range, signal: AbortSignal) => request<Summary>(`/dashboard/summary?range=${range}`, 'GET', undefined, signal),
  details: (range: Range, signal: AbortSignal) => request<Details>(`/dashboard/me?range=${range}`, 'GET', undefined, signal),
  guide: (signal: AbortSignal) => request<Guide>('/dashboard/install-guide', 'GET', undefined, signal),
  members: (signal: AbortSignal) => request<AdminMember[]>('/admin/members', 'GET', undefined, signal),
  devices: (signal: AbortSignal) => request<Device[]>('/admin/devices', 'GET', undefined, signal),
  settings: (signal: AbortSignal) => request<Settings>('/admin/settings', 'GET', undefined, signal),
  createMember: (name: string, role: Role) => request<Credentials>('/admin/members', 'POST', { name, role }),
  setEnabled: (id: number, enabled: boolean) => request<{ member: AdminMember }>(`/admin/members/${id}`, 'PATCH', { enabled }),
  rotate: (id: number) => request<Credentials>(`/admin/members/${id}?rotate_tokens=true`, 'PATCH', {}),
  saveSettings: (settings: Settings) => request<Settings>('/admin/settings', 'PATCH', settings),
}
