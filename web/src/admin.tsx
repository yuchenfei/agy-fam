import { useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { api, ApiError, type AdminMember, type Credentials, type Member, type Role, type Settings, type Visibility } from './api'
import { age, Copy, dateTime, Empty, LoadState, message, osLabel, Table, useClock, useResource } from './ui'

const roleLabel = { admin: '管理员', member: '成员' }

async function loadAdmin(signal: AbortSignal) {
  const [members, devices, settings] = await Promise.all([api.members(signal), api.devices(signal), api.settings(signal)])
  return { members, devices, settings }
}

type Action = { kind: 'create' } | { kind: 'toggle' | 'rotate'; member: AdminMember }

function Modal({ title, children, close, busy }: { title: string; children: ReactNode; close: () => void; busy: boolean }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => { ref.current?.showModal() }, [])
  return <dialog ref={ref} aria-labelledby="dialog-title" onCancel={(event) => {
    event.preventDefault()
    if (!busy) close()
  }}><h2 id="dialog-title">{title}</h2>{children}</dialog>
}

function TokenResult({ credentials, close }: { credentials: Credentials; close: () => void }) {
  return <Modal title={`${credentials.member.name}的凭证`} close={close} busy={false}>
    <p className="muted">请先复制并妥善保存。关闭后无法再次查看这组凭证。</p>
    {([
      ['网页访问 Token', credentials.web_token], ['设备上报 Token', credentials.ingest_token],
    ] as const).map(([label, token]) => <div className="token-field" key={label}>
      <label>{label}<input readOnly value={token} onFocus={(event) => event.currentTarget.select()} /></label>
      <Copy text={token} />
    </div>)}
    <div className="dialog-actions"><button className="primary" onClick={close}>完成</button></div>
  </Modal>
}

function MemberAction({ action, close, updated, failed }: { action: Action; close: () => void; updated: (member: AdminMember, tokens?: Credentials) => void; failed: (error: unknown) => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const title = action.kind === 'create' ? '新建成员' : action.kind === 'rotate' ? '轮换 Token' : action.member.enabled ? '停用成员' : '启用成员'
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (busy) return
    const values = new FormData(event.currentTarget)
    const name = String(values.get('name') ?? '').trim()
    if (action.kind === 'create' && !name) {
      setError('请输入成员名称')
      return
    }
    setBusy(true)
    setError('')
    try {
      if (action.kind === 'toggle') {
        const { member } = await api.setEnabled(action.member.id, !action.member.enabled)
        updated(member)
      } else {
        const tokens = action.kind === 'create'
          ? await api.createMember(name, values.get('role') as Role)
          : await api.rotate(action.member.id)
        updated(tokens.member, tokens)
      }
    } catch (error) {
      failed(error)
      setError(message(error))
    } finally {
      setBusy(false)
    }
  }
  return <Modal title={title} close={close} busy={busy}>
    <form onSubmit={(event) => void submit(event)}>
      {action.kind === 'create' ? <div className="form-fields">
        <label>成员名称<input name="name" autoFocus required /></label>
        <label>角色<select name="role" defaultValue="member"><option value="member">成员</option><option value="admin">管理员</option></select></label>
      </div> : <p>确认{title}「{action.member.name}」？{action.kind === 'rotate' && '旧凭证和现有会话将立即失效。'}</p>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <div className="dialog-actions"><button type="button" disabled={busy} onClick={close}>取消</button><button className="primary" type="submit" disabled={busy}>{busy ? '正在提交…' : title}</button></div>
    </form>
  </Modal>
}

function SettingsForm({ settings, saved, failed }: { settings: Settings; saved: (settings: Settings) => void; failed: (error: unknown) => void }) {
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState('')
  const [error, setError] = useState(false)
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (busy) return
    const values = new FormData(event.currentTarget)
    setBusy(true)
    setStatus('')
    setError(false)
    try {
      saved(await api.saveSettings({
        visibility_mode: values.get('visibility_mode') as Visibility,
        probe_stale_minutes: Number(values.get('probe_stale_minutes')),
      }))
      setStatus('已保存')
    } catch (error) {
      failed(error)
      setError(true)
      setStatus(message(error))
    } finally {
      setBusy(false)
    }
  }
  return <section className="panel"><h2>看板设置</h2>
    <form className="settings-form" onSubmit={(event) => void submit(event)}>
      <label>成员用量可见度<select name="visibility_mode" defaultValue={settings.visibility_mode}>
        <option value="transparent">实名透明</option><option value="anonymous_others">其他成员匿名合计</option>
      </select></label>
      <label>探针超时阈值（分钟）<input type="number" name="probe_stale_minutes" min={0} max={4294967295} defaultValue={settings.probe_stale_minutes} required /></label>
      <button type="submit" className="primary" disabled={busy}>{busy ? '正在保存…' : '保存设置'}</button>
      {status && <span className={error ? 'form-error' : 'muted'} role={error ? 'alert' : 'status'}>{status}</span>}
    </form>
  </section>
}

export function Admin({ viewer, expired }: { viewer: Member; expired: () => void }) {
  const { data, error, retry } = useResource(loadAdmin, expired)
  if (!data) return <LoadState error={error} retry={retry} />
  return <AdminData data={data} viewer={viewer} expired={expired} refresh={retry} />
}

function AdminData({ data, viewer, expired, refresh }: { data: Awaited<ReturnType<typeof loadAdmin>>; viewer: Member; expired: () => void; refresh: () => void }) {
  const [members, setMembers] = useState(data.members)
  const [settings, setSettings] = useState(data.settings)
  const [action, setAction] = useState<Action>()
  const [credentials, setCredentials] = useState<Credentials>()
  const now = useClock()
  const names = new Map(members.map((member) => [member.id, member.name]))
  const enabled = new Set(members.filter((member) => member.enabled).map((member) => member.id))
  function updated(member: AdminMember, tokens?: Credentials) {
    setMembers((previous) => previous.some(({ id }) => id === member.id)
      ? previous.map((entry) => entry.id === member.id ? member : entry) : [...previous, member])
    setAction(undefined)
    if (tokens) setCredentials(tokens)
    else if (!member.enabled && member.id === viewer.id) expired()
  }
  function failed(error: unknown) {
    if (error instanceof ApiError && error.status === 401) expired()
  }
  return <div className="stack">
    <section className="panel"><div className="section-heading"><h2>成员</h2><button className="primary" onClick={() => setAction({ kind: 'create' })}>新建成员</button></div>
      <Table columns={['姓名', '角色', '状态', '创建时间', '操作']}>
        {members.map((member) => <tr key={member.id}>
          <th scope="row">{member.name}{member.id === viewer.id && <span className="self-label">我</span>}</th>
          <td>{roleLabel[member.role]}</td><td>{member.enabled ? '已启用' : '已停用'}</td><td>{dateTime(member.created_at)}</td>
          <td><div className="flex gap-2"><button onClick={() => setAction({ kind: 'toggle', member })}>{member.enabled ? '停用' : '启用'}</button><button onClick={() => setAction({ kind: 'rotate', member })}>轮换 Token</button></div></td>
        </tr>)}
      </Table>
    </section>
    <section className="panel"><div className="section-heading"><h2>设备与探针心跳</h2><button onClick={refresh}>刷新</button></div>
      {data.devices.length === 0 ? <Empty>暂无设备上报心跳</Empty> : <>
        <p className="muted">心跳状态按 {settings.probe_stale_minutes} 分钟阈值显示</p>
        <Table columns={['设备', '成员', '系统', '版本', '类型', '状态', '最后心跳']}>
          {data.devices.map((device) => {
            const active = enabled.has(device.member_id)
            const fresh = now - device.last_seen_at <= settings.probe_stale_minutes * 60
            return <tr key={device.id}>
              <th scope="row" title={device.id}>{device.device_name}</th><td>{names.get(device.member_id) ?? device.member_id}</td>
              <td>{osLabel[device.os]}</td><td>{device.agent_version}</td><td>{device.is_quota_probe ? '额度探针' : '用量采集'}</td>
              <td><span className={`status ${active && fresh ? 'healthy' : 'warning'}`}>{!active ? '已停用' : fresh ? '在线' : '心跳超时'}</span></td>
              <td title={dateTime(device.last_seen_at)}>{age(device.last_seen_at, now)} 分钟前</td>
            </tr>
          })}
        </Table>
      </>}
    </section>
    <SettingsForm settings={settings} saved={setSettings} failed={failed} />
    {action && <MemberAction action={action} close={() => setAction(undefined)} updated={updated} failed={failed} />}
    {credentials && <TokenResult credentials={credentials} close={() => {
      if (credentials.member.id === viewer.id) expired()
      setCredentials(undefined)
    }} />}
  </div>
}
