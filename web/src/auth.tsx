import { useState, type FormEvent } from 'react'
import { api, type LoginRequest, type Member } from './api'
import { GoogleEmailField, IdentityFields, PasswordFields, useFormAction, validatePassword } from './forms'
import { ThemeSwitch } from './ThemeSwitch'
import { message } from './ui'

export async function signIn(credentials: LoginRequest) {
  const { member } = await api.login(credentials)
  const url = new URL(window.location.href)
  if (url.searchParams.has('token')) {
    url.searchParams.delete('token')
    window.history.replaceState(window.history.state, '', url)
  }
  return member
}

export function Login({ signedIn, initialError }: { signedIn: (member: Member) => void; initialError: string }) {
  const [useToken, setUseToken] = useState(false)
  const [error, setError] = useState(initialError)
  const [busy, setBusy] = useState(false)

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (busy) return
    const fields = new FormData(event.currentTarget)
    const username = String(fields.get('username') ?? '').trim()
    const token = String(fields.get('token') ?? '').trim()
    if (useToken ? !token : !username) {
      setError(useToken ? '请输入激活 Token' : '请输入登录用户名')
      return
    }
    setError('')
    setBusy(true)
    try {
      signedIn(await signIn(useToken ? { token } : { username, password: String(fields.get('password')) }))
    } catch (error) {
      setError(message(error))
    } finally {
      setBusy(false)
    }
  }

  return <main className="auth-shell"><div className="auth-panel panel">
    <div className="auth-header">
      <div className="brand">agy-fam</div>
      <ThemeSwitch />
    </div>
    <h1>登录共享用量看板</h1>
    <form className="form-fields" onSubmit={(event) => void submit(event)}>
      {useToken ? <label key="token">激活 Token<input name="token" type="password" autoComplete="off" required /></label> : <>
        <label>登录用户名<input name="username" autoComplete="username" autoCapitalize="none" spellCheck={false} required /></label>
        <label>密码<input name="password" type="password" autoComplete="current-password" required /></label>
      </>}
      {error && <p className="form-error" role="alert">{error}</p>}
      <button className="primary" type="submit" disabled={busy}>{busy ? '正在登录…' : '登录'}</button>
    </form>
    <button className="text-button" type="button" disabled={busy} onClick={() => {
      setError('')
      setUseToken(!useToken)
    }}>{useToken ? '返回用户名和密码登录' : '首次使用 / 重置后？使用激活 Token 登录'}</button>
  </div></main>
}

export function CredentialSetup({ member, completed, expired }: { member: Member; completed: (member: Member) => void; expired: () => void }) {
  const { submit, busy, feedback } = useFormAction(expired)

  return <main className="auth-shell"><div className="auth-panel panel">
    <h1>设置用户名与密码</h1>
    <form className="form-fields" onSubmit={submit(async (fields) => {
      const password = validatePassword(fields)
      completed(await api.setup({
        username: String(fields.get('username')), name: String(fields.get('name')), password,
        google_email: String(fields.get('google_email') ?? '').trim(),
      }))
    })}>
      <IdentityFields member={member} />
      <GoogleEmailField email={member.google_email} required hint="用于关联本机 Magpie 的 agy 流量，其他 Google 账号用量将自动忽略" />
      <PasswordFields />
      {feedback}
      <button className="primary" type="submit" disabled={busy}>{busy ? '正在保存…' : '保存并进入总览'}</button>
    </form>
  </div></main>
}
