import { useState } from 'react'
import { AdminPanels } from './admin'
import { api, type Member } from './api'
import { DeviceList } from './devices'
import { GoogleEmailField, IdentityFields, PasswordFields, useFormAction, validatePassword } from './forms'
import { LoadState, Modal, TokenResult, useResource } from './ui'

type AccountProps = { viewer: Member; updated: (member: Member) => void; expired: () => void }

function PersonalSettings({ viewer, updated, expired }: AccountProps) {
  const profile = useFormAction(expired)
  const password = useFormAction(expired)

  return <section className="panel settings-panel" aria-labelledby="personal-settings-title">
    <h2 id="personal-settings-title">个人设置</h2>
    <div className="personal-forms">
      <form className="form-fields" onSubmit={profile.submit(async (fields) => {
        updated(await api.updateProfile({
          username: String(fields.get('username')), name: String(fields.get('name')),
          google_email: String(fields.get('google_email') ?? '').trim() || undefined,
        }))
      }, '已保存个人资料')}>
        <h3>个人资料</h3>
        <IdentityFields key={`${viewer.username}:${viewer.name}`} member={viewer} />
        <GoogleEmailField key={viewer.google_email ?? ''} email={viewer.google_email} required={Boolean(viewer.google_email)}
          hint={viewer.google_email ? undefined : '尚未填写，填写后将自动同步到你名下的 agy-agent 用于按邮箱过滤 Magpie 记录'} />
        {profile.feedback}
        <button className="primary" type="submit" disabled={profile.busy}>{profile.busy ? '正在保存…' : '保存个人资料'}</button>
      </form>
      <form className="form-fields" onSubmit={password.submit(async (fields, form) => {
        const new_password = validatePassword(fields)
        await api.changePassword({ current_password: String(fields.get('current_password')), new_password })
        form.reset()
      }, '密码已更新')}>
        <h3>修改密码</h3>
        <label>当前密码<input name="current_password" type="password" autoComplete="current-password" required /></label>
        <PasswordFields />
        {password.feedback}
        <button className="primary" type="submit" disabled={password.busy}>{password.busy ? '正在修改…' : '更新密码'}</button>
      </form>
    </div>
  </section>
}

async function loadMyDevices(signal: AbortSignal) {
  const [devices, summary] = await Promise.all([api.myDevices(signal), api.summary('5h', signal)])
  return { devices, staleMinutes: summary.probe_status.stale_after_minutes }
}

function RotateMyToken({ rotated, close, expired }: { rotated: (token: string) => void; close: () => void; expired: () => void }) {
  const { submit, busy, feedback } = useFormAction(expired)
  return <Modal title="轮转设备 Token" close={close} busy={busy}>
    <form onSubmit={submit(async () => {
      const { ingest_token } = await api.rotateMyIngestToken()
      rotated(ingest_token)
      close()
    })}>
      <p>旧设备 Token 将立即失效。轮转后，请用新 Token 更新每台设备的配置以恢复上报。</p>
      {feedback}
      <div className="dialog-actions"><button type="button" disabled={busy} onClick={close}>取消</button>
        <button className="primary" type="submit" disabled={busy}>{busy ? '正在轮转…' : '确认轮转'}</button>
      </div>
    </form>
  </Modal>
}

function MyDevices({ expired, staleMinutes }: { expired: () => void; staleMinutes?: number }) {
  const { data, error, retry } = useResource(loadMyDevices, expired)
  const [confirm, setConfirm] = useState(false)
  const [token, setToken] = useState<string>()

  return <section className="panel settings-panel" aria-labelledby="my-devices-title">
    <div className="section-heading"><h2 id="my-devices-title">我的设备与探针心跳</h2>
      <div className="flex flex-wrap gap-2"><button onClick={retry}>刷新</button>
        <button onClick={() => setConfirm(true)}>轮转设备 Token</button>
      </div>
    </div>
    {data ? <DeviceList devices={data.devices} staleMinutes={staleMinutes ?? data.staleMinutes} /> : <LoadState error={error} retry={retry} />}
    {confirm && <RotateMyToken rotated={setToken} close={() => setConfirm(false)} expired={expired} />}
    {token && <TokenResult title="新设备 Token" ingestToken={token} close={() => setToken(undefined)} />}
  </section>
}

export function SettingsPage({ version, ...account }: AccountProps & { version?: string }) {
  const [staleMinutes, setStaleMinutes] = useState<number>()
  return <div className="stack">
    <PersonalSettings {...account} />
    <MyDevices expired={account.expired} staleMinutes={staleMinutes} />
    {account.viewer.role === 'admin' && <AdminPanels {...account} version={version} thresholdChanged={setStaleMinutes} />}
  </div>
}
