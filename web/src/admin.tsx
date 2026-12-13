import { useState } from 'react'
import { api, type AdminMember, type Member, type Role, type GlobalSettings as SettingsView, type Visibility } from './api'
import { DeviceList } from './devices'
import { useFormAction } from './forms'
import { LoadState, Modal, roleLabel, Table, TokenResult, useResource } from './ui'

const actionLabel = {
  create: '新建成员', rename: '改名', disable: '停用', enable: '启用', reset: '重置登录激活码', rotate: '轮转设备 Token',
}
type Action = { kind: 'create' } | { kind: Exclude<keyof typeof actionLabel, 'create'>; member: AdminMember }
type Result = { title: string; webToken?: string; ingestToken?: string; initialDevice?: boolean; expiresSession?: boolean }

function MemberAction({ action, close, updated, showResult, expired, viewerId }: {
  action: Action; close: () => void; updated: (member: AdminMember) => void; showResult: (result: Result) => void
  expired: () => void; viewerId: number
}) {
  const { submit, busy, feedback } = useFormAction(expired)
  const title = actionLabel[action.kind]
  return <Modal title={title} close={close} busy={busy}>
    <form onSubmit={submit(async (fields) => {
      const name = String(fields.get('name') ?? '').trim()
      if (action.kind === 'create') {
        const { member, web_token, ingest_token } = await api.createMember(name, fields.get('role') as Role)
        updated(member)
        showResult({ title: `${member.name}的首次激活凭证`, webToken: web_token, ingestToken: ingest_token, initialDevice: true })
      } else if (action.kind === 'reset') {
        const { member, web_token } = await api.resetLogin(action.member.id)
        updated(member)
        showResult({ title: `${member.name}的新激活凭证`, webToken: web_token, expiresSession: member.id === viewerId })
      } else if (action.kind === 'rotate') {
        const { ingest_token } = await api.rotateMemberIngestToken(action.member.id)
        showResult({ title: `${action.member.name}的新设备 Token`, ingestToken: ingest_token })
      } else {
        const { member } = await api.updateMember(action.member.id, action.kind === 'rename' ? { name } : { enabled: action.kind === 'enable' })
        updated(member)
        if (!member.enabled && member.id === viewerId) expired()
      }
      close()
    })}>
      {action.kind === 'create' || action.kind === 'rename' ? <div className="form-fields">
        <label>显示名<input name="name" defaultValue={action.kind === 'rename' ? action.member.name : ''} required /></label>
        {action.kind === 'create' && <label>角色<select name="role" defaultValue="member">
          <option value="member">成员</option><option value="admin">管理员</option>
        </select></label>}
      </div> : <div className="form-fields">
        <p>确认对「{action.member.name}」执行{title}？</p>
        {action.kind === 'reset' && <p>当前密码和登录会话将失效，设备上报不受影响。</p>}
        {action.kind === 'rotate' && <p>旧设备 Token 将立即失效，需要更新设备配置才能继续上报。</p>}
      </div>}
      {feedback}
      <div className="dialog-actions"><button type="button" disabled={busy} onClick={close}>取消</button>
        <button className="primary" type="submit" disabled={busy}>{busy ? '正在提交…' : title}</button>
      </div>
    </form>
  </Modal>
}

const intervalMin = 3
const intervalMax = 60
const cyclesMin = 2
const cyclesMax = 10

function settingsFromForm(fields: FormData) {
  return {
    visibility_mode: fields.get('visibility_mode') as Visibility,
    usage_interval_minutes: Number(fields.get('usage_interval_minutes')),
    quota_interval_minutes: Number(fields.get('quota_interval_minutes')),
    probe_stale_cycles: Number(fields.get('probe_stale_cycles')),
    auto_update_agents: fields.has('auto_update_agents'),
  }
}

function GlobalSettingsForm({ current, onSaved, expired }: {
  current: SettingsView; onSaved: (settings: SettingsView) => void; expired: () => void
}) {
  const [quota, setQuota] = useState(String(current.quota_interval_minutes))
  const [cycles, setCycles] = useState(String(current.probe_stale_cycles))
  const { submit, busy, feedback } = useFormAction(expired)
  const quotaMinutes = Number(quota)
  const staleCycles = Number(cycles)
  const canPreview = Number.isInteger(quotaMinutes) && quotaMinutes >= intervalMin && quotaMinutes <= intervalMax
    && Number.isInteger(staleCycles) && staleCycles >= cyclesMin && staleCycles <= cyclesMax

  return <form className="settings-form" onSubmit={submit(async (fields) => {
    onSaved(await api.updateSettings(settingsFromForm(fields)))
  }, '已保存看板设置')}>
    <fieldset className="settings-fields" disabled={busy} aria-label="看板设置">
      <label>成员用量可见度<select name="visibility_mode" defaultValue={current.visibility_mode}>
        <option value="transparent">透明</option><option value="anonymous_others">匿名他人</option>
      </select><small>实名透明模式会向所有成员展示每位成员的显示名和分时用量。</small></label>
      <label>用量同步周期（分钟）
        <input type="number" name="usage_interval_minutes" min={intervalMin} max={intervalMax} step={1}
          defaultValue={current.usage_interval_minutes} required />
      </label>
      <div>
        <label>额度探针周期（分钟）
          <input type="number" name="quota_interval_minutes" min={intervalMin} max={intervalMax} step={1}
            value={quota} onChange={(event) => setQuota(event.currentTarget.value)} aria-describedby="quota-interval-hint" required />
        </label>
        <p id="quota-interval-hint" className="muted">两种周期均可独立设为 3–60 分钟。探针设备按两者中的较短周期唤醒。</p>
      </div>
      <div>
        <label>探针离线判定轮数
          <input type="number" name="probe_stale_cycles" min={cyclesMin} max={cyclesMax} step={1}
            value={cycles} onChange={(event) => setCycles(event.currentTarget.value)} aria-describedby="probe-stale-hint" required />
        </label>
        <p id="probe-stale-hint" className="muted" aria-live="polite">
          {canPreview ? `当前约 ${quotaMinutes * staleCycles} 分钟无上报判定为离线` : '请输入有效的额度探针周期和离线判定轮数'}
        </p>
      </div>
      <div className="col-span-full">
        <label className="grid-cols-[auto_1fr] items-center">
          <input type="checkbox" name="auto_update_agents" defaultChecked={current.auto_update_agents}
            className="size-4 min-h-0 p-0 accent-(--accent)" aria-describedby="auto-update-hint" />
          允许客户端自动更新
        </label>
        <p id="auto-update-hint" className="muted">开启后，v0.4.0 及以上版本的客户端检测到服务端有新版本时，会在定时同步后静默升级。关闭后暂停自动更新。</p>
      </div>
    </fieldset>
    <div className="settings-actions">
      <button type="submit" className="primary" disabled={busy}>{busy ? '正在保存…' : '保存设置'}</button>
      {feedback}
    </div>
  </form>
}

function GlobalSettings({ members, expired, thresholdChanged }: {
  members: AdminMember[]; expired: () => void; thresholdChanged: (minutes: number) => void
}) {
  const settings = useResource(api.settings, expired)
  const devices = useResource(api.adminDevices, expired)
  const [saved, setSaved] = useState<SettingsView>()
  const current = saved ?? settings.data

  return <section className="panel settings-panel" aria-labelledby="global-settings-title">
    <h2 id="global-settings-title">看板设置与全局设备</h2>
    {current ? <GlobalSettingsForm current={current} expired={expired} onSaved={(updated) => {
      setSaved(updated)
      thresholdChanged(updated.probe_stale_minutes)
    }} /> : <LoadState error={settings.error} retry={settings.retry} />}
    <div className="section-heading settings-divider"><h3>全员设备与探针心跳</h3><button onClick={devices.retry}>刷新</button></div>
    {devices.data && current
      ? <DeviceList devices={devices.data} staleMinutes={current.probe_stale_minutes} members={members} />
      : <LoadState error={devices.error ?? settings.error} retry={devices.error ? devices.retry : settings.retry} />}
  </section>
}

export function AdminPanels({ viewer, version, expired, updated, thresholdChanged }: {
  viewer: Member; version?: string; expired: () => void; updated: (member: Member) => void
  thresholdChanged: (minutes: number) => void
}) {
  const loaded = useResource(api.members, expired)
  const [changed, setChanged] = useState<AdminMember[]>()
  const [action, setAction] = useState<Action>()
  const [result, setResult] = useState<Result>()
  const members = (changed ?? loaded.data)?.map((member) => member.id === viewer.id
    ? { ...member, name: viewer.name, username: viewer.username, google_email: viewer.google_email } : member)

  function updateMember(member: AdminMember) {
    setChanged((previous) => {
      const list = previous ?? loaded.data ?? []
      return list.some(({ id }) => id === member.id)
        ? list.map((entry) => entry.id === member.id ? member : entry) : [...list, member]
    })
    if (member.id === viewer.id) updated({ ...viewer, name: member.name })
  }

  return <>
    <section className="panel settings-panel" aria-labelledby="members-title">
      <div className="section-heading"><div><h2 id="members-title">成员管理</h2>
        {version && <p className="muted">服务端版本 v{version}</p>}
      </div><button className="primary" disabled={!members} onClick={() => setAction({ kind: 'create' })}>新建成员</button></div>
      {members ? <Table columns={['显示名', '登录用户名', 'Google 账号邮箱', '密码状态', '角色', '启停状态', '操作']}>
        {members.map((member) => <tr key={member.id}>
          <th scope="row">{member.name}{member.id === viewer.id && <span className="self-label">我</span>}</th>
          <td>{member.username ?? '—'}</td><td>{member.google_email ?? '未填写'}</td><td>{member.has_password ? '已配置' : '待激活'}</td>
          <td>{roleLabel[member.role]}</td><td>{member.enabled ? '已启用' : '已停用'}</td>
          <td><div className="member-actions">
            <button onClick={() => setAction({ kind: 'rename', member })}>改名</button>
            <button onClick={() => setAction({ kind: member.enabled ? 'disable' : 'enable', member })}>{member.enabled ? '停用' : '启用'}</button>
            <button onClick={() => setAction({ kind: 'reset', member })}>重置登录激活码</button>
            <button onClick={() => setAction({ kind: 'rotate', member })}>轮转设备 Token</button>
          </div></td>
        </tr>)}
      </Table> : <LoadState error={loaded.error} retry={loaded.retry} />}
    </section>
    <GlobalSettings members={members ?? []} expired={expired} thresholdChanged={thresholdChanged} />
    {action && <MemberAction action={action} viewerId={viewer.id} close={() => setAction(undefined)}
      updated={updateMember} showResult={setResult} expired={expired} />}
    {result && <TokenResult title={result.title} webToken={result.webToken} ingestToken={result.ingestToken}
      initialDevice={result.initialDevice} close={() => {
        setResult(undefined)
        if (result.expiresSession) expired()
      }} />}
  </>
}
