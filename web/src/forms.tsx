import { useId, useState, type FormEvent } from 'react'
import { ApiError, type Member } from './api'
import { message } from './ui'

class ValidationError extends Error {}

export function useFormAction(expired: () => void) {
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState<{ text: string; error: boolean }>()

  function submit(action: (fields: FormData, form: HTMLFormElement) => Promise<void>, success?: string) {
    return async (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault()
      if (busy) return
      const form = event.currentTarget
      setBusy(true)
      setStatus(undefined)
      try {
        await action(new FormData(form), form)
        if (success) setStatus({ text: success, error: false })
      } catch (error) {
        if (error instanceof ApiError && error.status === 401 && error.detail !== 'invalid current password') expired()
        else setStatus({ text: error instanceof ValidationError ? error.message : message(error), error: true })
      } finally {
        setBusy(false)
      }
    }
  }

  const feedback = status && <p className={status.error ? 'form-error' : 'muted'} role={status.error ? 'alert' : 'status'}>{status.text}</p>
  return { submit, busy, feedback }
}

export function IdentityFields({ member }: { member: Member }) {
  return <>
    <label>登录用户名
      <input name="username" defaultValue={member.username ?? ''} autoComplete="username" autoCapitalize="none"
        spellCheck={false} pattern={String.raw`[a-z0-9._\-]{3,32}`} minLength={3} maxLength={32} required />
      <span className="muted">3–32 位小写字母、数字、点、下划线或连字符</span>
    </label>
    <label>显示名<input name="name" defaultValue={member.name} required /></label>
  </>
}

export function GoogleEmailField({ email, required, hint }: { email?: string | null; required?: boolean; hint?: string }) {
  const hintId = useId()
  return <label>Google 账号邮箱
    <input name="google_email" type="email" defaultValue={email ?? ''} autoComplete="email"
      pattern={String.raw`[^@\s]+@[^@\s]+\.[^@\s]+`} title="请输入有效的 Google 账号邮箱"
      required={required} aria-describedby={hint ? hintId : undefined} />
    {hint && <span id={hintId} className="muted">{hint}</span>}
  </label>
}

export function PasswordFields() {
  return <>
    <label>新密码<input name="new_password" type="password" autoComplete="new-password" minLength={8} required />
      <span className="muted">至少 8 个字符</span>
    </label>
    <label>确认密码<input name="confirmation" type="password" autoComplete="new-password" required /></label>
  </>
}

export function validatePassword(fields: FormData) {
  const password = String(fields.get('new_password'))
  if (Array.from(password).length < 8) throw new ValidationError('密码至少需要 8 个字符')
  if (password !== fields.get('confirmation')) throw new ValidationError('两次输入的密码不一致')
  return password
}
