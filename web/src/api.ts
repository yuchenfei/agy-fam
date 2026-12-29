// Wire shapes from crates/protocol/src/{dashboard,ingest,members}.rs.
export type Range = '5h' | '7d' | '30d'
export type Pool = 'gemini' | 'claude'
export type Role = 'admin' | 'member'
export type Visibility = 'transparent' | 'anonymous_others'
export type Os = 'macos' | 'linux' | 'windows'
type MemberView = { id: number; name: string; role: Role; username: string | null; google_email: string | null }
export type Member = MemberView & { needs_credential_setup: boolean }
export type LoginRequest = { username: string; password: string } | { token: string }
export type Usage = {
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  thinking_tokens: number
  request_count: number
  partial?: boolean
  est_cost_usd: number | null
}
export type ModelCapacityEstimate = {
  model: string
  sample_usd: number
  share_pct: number
  weekly_usd: number | null
  monthly_usd: number | null
  pct_per_usd?: number
}
export type CapacityResidual = {
  net_pct: number
  share_pct: number
  idle_drop_pct: number
  suspect_untracked: boolean
}
export type PoolCapacityEstimate = {
  settled_drop_7d_pct: number
  reported_usd: number
  episode_count: number
  sufficient: boolean
  mixed_weekly_usd: number | null
  mixed_monthly_usd: number | null
  has_unpriced?: boolean
  settled_until: number
  models: ModelCapacityEstimate[]
  residual?: CapacityResidual
}
export type QuotaCycle = {
  start: number | null
  end: number | null
  previous: number | null
  next: number | null
  current: boolean
  incomplete: boolean
  used_pct: number | null
  refills: { at: number; added_pct: number }[]
}
export type Summary = {
  cycle?: QuotaCycle
  range: Range
  visibility_mode: Visibility
  probe_status: { stale: boolean; device_id: string | null; last_seen_at: number | null; stale_after_minutes: number }
  quota_history?: Trend['history']
  quota_pools: {
    capacity_estimate?: PoolCapacityEstimate
    mixed_5h_usd?: number
    used_5h_pct?: number
    used_7d_pct?: number
    refills_5h?: QuotaCycle['refills']
    refills_7d?: QuotaCycle['refills']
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
export type Amount = { tokens: number; requests: number; usd: number | null; partial: boolean }
export type Trend = {
  viewer_id: number
  visibility_mode: Visibility
  start: number
  end: number
  base_seconds: number
  sample_seconds: number
  stale_seconds: number
  usage: {
    pool: string
    at: number
    is_self: boolean
    member_id: number | null
    member_name: string | null
    model: string | null
    amount: Amount
  }[]
  history: (Omit<Summary['quota_pools'][number], 'captured_at' | 'source_device_id' | 'capacity_estimate'> & { at: number })[]
  unassigned: Amount
}
export type Details = {
  cycle?: QuotaCycle
  trend?: Trend
  range: Range
  totals: Usage
  by_source: { source: string; totals: Usage }[]
  by_model: { model: string; totals: Usage }[]
  pilot_by_model?: { model: string; totals: Usage }[]
  by_device: { device_id: string; device_name: string; os: Os; totals: Usage }[]
  time_series: { bucket_start: number; totals: Usage }[]
}
export type Guide = { macos_command: string; linux_command: string; windows_command: string }
export type AdminMember = MemberView & { enabled: boolean; created_at: number; has_password: boolean }
type ResetLoginResponse = { member: AdminMember; web_token: string }
type RotateIngestTokenResponse = { ingest_token: string }
type CreateMemberResponse = ResetLoginResponse & RotateIngestTokenResponse
type UpdateProfileRequest = { username?: string; name?: string; google_email?: string | null }
type SetupCredentialsRequest = { username: string; name?: string; password: string; google_email: string }
type ChangePasswordRequest = { current_password: string; new_password: string }
type UpdateMemberRequest = { name?: string; role?: Role; enabled?: boolean }
export type Device = {
  id: string
  member_id: number
  device_name: string
  os: Os
  agent_version: string
  is_quota_probe: boolean
  last_seen_at: number
}
export type GlobalSettings = {
  visibility_mode: Visibility
  usage_interval_minutes: number
  quota_interval_minutes: number
  auto_update_agents: boolean
  probe_stale_cycles: number
  probe_stale_minutes: number
}
export type UpdateSettingsRequest = Partial<Omit<GlobalSettings, 'probe_stale_minutes'>>

export class ApiError extends Error {
  constructor(public status: number, message: string, public detail?: string) {
    super(message)
  }
}

const errorLabels = new Map([
  ['authentication required', '凭证无效或登录已过期'],
  ['invalid username or password', '用户名或密码错误'],
  ['invalid current password', '当前密码错误'],
  ['account already configured; sign in with username and password', '账号已配置，请使用用户名和密码登录'],
  ['account credentials are already configured', '账号已完成设密，请重新登录'],
  ['username is already in use', '该登录用户名已被占用'],
  ['username must be 3–32 characters from [a-z0-9._-]', '登录用户名须为 3–32 位小写字母、数字、点、下划线或连字符'],
  ['password must be at least 8 characters', '密码至少需要 8 个字符'],
  ['member name must not be blank', '显示名不能为空'],
  ['google_email must be a valid email address', '请输入有效的 Google 账号邮箱'],
  ['usage_interval_minutes must be between 3 and 60', '用量同步周期须为 3–60 分钟'],
  ['quota_interval_minutes must be between 3 and 60', '额度探针周期须为 3–60 分钟'],
  ['probe_stale_cycles must be between 2 and 10', '探针离线判定轮数须为 2–10 轮'],
  ['administrator role required', '需要管理员权限'],
  ['internal server error', '服务端发生错误，请重试'],
])

type Build = { id: string; version: string | null }
let initialBuild: Build | undefined
let update: Build | undefined
const dismissed = new Set<string>()
const listeners = new Set<() => void>()

function observeBuild(id: string | null, version: string | null) {
  if (!id) return
  initialBuild ??= { id, version }
  if (id === initialBuild.id || id === update?.id || dismissed.has(id)) return
  update = { id, version: version === initialBuild.version ? null : version }
  listeners.forEach(notify => notify())
}

export const updates = {
  subscribe(notify: () => void) {
    listeners.add(notify)
    return () => listeners.delete(notify)
  },
  current: () => update,
  dismiss() {
    if (!update) return
    dismissed.add(update.id)
    update = undefined
    listeners.forEach(notify => notify())
  },
}

async function request<T>(path: string, method = 'GET', body?: object, signal?: AbortSignal): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {
    method, signal, credentials: 'same-origin',
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  observeBuild(response.headers.get('X-App-Build'), response.headers.get('X-App-Version'))
  if (!response.ok) {
    const detail = await response.json().catch(() => null)
    const serverError = typeof detail?.error === 'string' ? detail.error : undefined
    if (response.status === 429) {
      const seconds = Number(response.headers.get('Retry-After'))
      throw new ApiError(429, `登录失败次数过多，请${seconds > 0 ? `等待 ${seconds} 秒后` : '稍后'}重试`)
    }
    const message = serverError
      ? errorLabels.get(serverError) ?? serverError
      : `请求失败（${response.status}）`
    throw new ApiError(response.status, message, serverError)
  }
  return (response.status === 204 ? undefined : await response.json()) as T
}

type Health = { status: 'ok'; build_id: string; version: string; repository: string }

async function health(signal: AbortSignal): Promise<Health> {
  const response = await fetch('/healthz', { signal, cache: 'no-store', credentials: 'omit' })
  if (!response.ok) throw new ApiError(response.status, `请求失败（${response.status}）`)
  const result: Health = await response.json()
  observeBuild(result.build_id, result.version)
  return result
}

function dashboardQuery(range: Range, pool: Pool, cycle?: number) {
  const query = new URLSearchParams({ range, pool })
  if (range !== '30d' && cycle !== undefined) query.set('cycle', String(cycle))
  return query
}

export const api = {
  health,
  login: (credentials: LoginRequest) => request<{ member: Member }>('/auth/login', 'POST', credentials),
  setup: (credentials: SetupCredentialsRequest) => request<Member>('/account/setup', 'POST', credentials),
  updateProfile: (profile: UpdateProfileRequest) => request<Member>('/account/profile', 'PATCH', profile),
  changePassword: (password: ChangePasswordRequest) => request<void>('/account/password', 'POST', password),
  myDevices: (signal: AbortSignal) => request<Device[]>('/account/devices', 'GET', undefined, signal),
  rotateMyIngestToken: () => request<RotateIngestTokenResponse>('/account/rotate-ingest-token', 'POST'),
  viewer: () => request<Member>('/auth/me'),
  logout: () => request<void>('/auth/logout', 'POST'),
  summary: (range: Range, signal: AbortSignal, pool: Pool = 'gemini', cycle?: number) =>
    request<Summary>(`/dashboard/summary?${dashboardQuery(range, pool, cycle)}`, 'GET', undefined, signal),
  details: (range: Range, signal: AbortSignal, pool: Pool = 'gemini', cycle?: number) =>
    request<Details>(`/dashboard/me?${dashboardQuery(range, pool, cycle)}`, 'GET', undefined, signal),
  guide: (signal: AbortSignal) => request<Guide>('/dashboard/install-guide', 'GET', undefined, signal),
  members: (signal: AbortSignal) => request<AdminMember[]>('/admin/members', 'GET', undefined, signal),
  adminDevices: (signal: AbortSignal) => request<Device[]>('/admin/devices', 'GET', undefined, signal),
  settings: (signal: AbortSignal) => request<GlobalSettings>('/admin/settings', 'GET', undefined, signal),
  createMember: (name: string, role: Role) => request<CreateMemberResponse>('/admin/members', 'POST', { name, role }),
  updateMember: (id: number, update: UpdateMemberRequest) => request<{ member: AdminMember }>(`/admin/members/${id}`, 'PATCH', update),
  resetLogin: (id: number) => request<ResetLoginResponse>(`/admin/members/${id}/reset-login`, 'POST'),
  rotateMemberIngestToken: (id: number) => request<RotateIngestTokenResponse>(`/admin/members/${id}/rotate-ingest-token`, 'POST'),
  updateSettings: (settings: UpdateSettingsRequest) => request<GlobalSettings>('/admin/settings', 'PATCH', settings),
}
