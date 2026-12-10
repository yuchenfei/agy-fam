import { useCallback, useEffect, useState, type FormEvent, type MouseEvent } from 'react'
import { createRoot } from 'react-dom/client'
import { Admin } from './admin'
import { api, ApiError, type Member, type Range } from './api'
import { MyDetails, Overview } from './dashboard'
import { Copy, LoadState, message, useResource } from './ui'
import './styles.css'

const pages = [
  { href: '/', label: '总览' }, { href: '/me', label: '我的明细' },
  { href: '/install', label: '接入设备' }, { href: '/admin', label: '管理' },
] as const
const ranges: { value: Range; label: string }[] = [
  { value: '5h', label: '近 5 小时' }, { value: '7d', label: '近 7 天' }, { value: '30d', label: '近 30 天' },
]

async function signIn(token: string) {
  const { member } = await api.login(token)
  const url = new URL(window.location.href)
  if (url.searchParams.has('token')) {
    url.searchParams.delete('token')
    window.history.replaceState(window.history.state, '', url)
  }
  return member
}

function Login({ signedIn, initialError }: { signedIn: (member: Member) => void; initialError: string }) {
  const [token, setToken] = useState('')
  const [error, setError] = useState(initialError)
  const [busy, setBusy] = useState(false)
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (busy || !token.trim()) return
    setError('')
    setBusy(true)
    try { signedIn(await signIn(token.trim())) }
    catch (error) { setError(message(error)) }
    finally { setBusy(false) }
  }
  return <main className="auth-shell"><div className="auth-panel panel">
    <div className="brand">agy-fam</div>
    <h1>登录共享用量看板</h1>
    <form onSubmit={(event) => void submit(event)}>
      <label htmlFor="web-token">个人网页访问 Token</label>
      <input id="web-token" type="password" value={token} onChange={(event) => setToken(event.target.value)} autoComplete="current-password" required />
      {error && <p className="form-error" role="alert">{error}</p>}
      <button className="primary" type="submit" disabled={busy || !token.trim()}>{busy ? '正在登录…' : '登录'}</button>
    </form>
  </div></main>
}

function Install({ expired }: { expired: () => void }) {
  const { data, error, retry } = useResource(api.guide, expired)
  if (!data) return <LoadState error={error} retry={retry} />
  const commands = [
    { os: 'macOS', shell: '终端', command: data.macos_command },
    { os: 'Linux', shell: '终端', command: data.linux_command },
    { os: 'Windows', shell: 'PowerShell', command: data.windows_command },
  ]
  return <div className="stack">
    <p className="muted">在新设备上运行对应命令，并按提示输入管理员发放的设备上报 Token。</p>
    {commands.map(({ os, shell, command }) => <section className="panel" key={os}>
      <div className="section-heading"><div><h2>{os}</h2><p className="muted">{shell}</p></div><Copy text={command} /></div>
      <pre><code>{command}</code></pre>
    </section>)}
  </div>
}

function App() {
  const [viewer, setViewer] = useState<Member | null>()
  const [authError, setAuthError] = useState('')
  const [logoutError, setLogoutError] = useState('')
  const [loggingOut, setLoggingOut] = useState(false)
  const [path, setPath] = useState(window.location.pathname)
  const [range, setRange] = useState<Range>('5h')
  useEffect(() => {
    const token = new URLSearchParams(window.location.search).get('token')
    const session = token ? signIn(token) : api.viewer()
    void session.then(setViewer).catch((error: unknown) => {
      if (token || !(error instanceof ApiError && error.status === 401)) setAuthError(message(error))
      setViewer(null)
    })
    const pop = () => setPath(window.location.pathname)
    window.addEventListener('popstate', pop)
    return () => window.removeEventListener('popstate', pop)
  }, [])
  const expired = useCallback(() => {
    setAuthError('会话已失效，请重新登录')
    setViewer(null)
  }, [])
  const page = pages.find(({ href }) => href === path && (href !== '/admin' || viewer?.role === 'admin')) ?? pages[0]
  useEffect(() => {
    if (viewer && page.href !== path) {
      window.history.replaceState(window.history.state, '', page.href)
      setPath(page.href)
    }
  }, [page.href, path, viewer])
  function navigate(event: MouseEvent<HTMLAnchorElement>, href: string) {
    if (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
    event.preventDefault()
    if (href === path) return
    window.history.pushState(null, '', href)
    setPath(href)
    window.scrollTo(0, 0)
  }
  async function logout() {
    setLogoutError('')
    setLoggingOut(true)
    try {
      await api.logout()
      setAuthError('')
      setViewer(null)
    } catch (error) {
      setLogoutError(message(error))
    } finally {
      setLoggingOut(false)
    }
  }
  if (viewer === undefined) return <main className="auth-shell"><p role="status">正在验证登录…</p></main>
  if (!viewer) return <Login signedIn={setViewer} initialError={authError} />
  return <>
    <header className="topbar"><div className="topbar-inner">
      <a className="brand" href="/" onClick={(event) => navigate(event, '/')}>agy-fam</a>
      <nav aria-label="看板导航">{pages.filter(({ href }) => href !== '/admin' || viewer.role === 'admin').map(({ href, label }) =>
        <a href={href} key={href} aria-current={page.href === href ? 'page' : undefined} onClick={(event) => navigate(event, href)}>{label}</a>,
      )}</nav>
      <div className="account"><span title={viewer.name}>{viewer.name}</span><button onClick={() => void logout()} disabled={loggingOut}>退出</button></div>
    </div></header>
    <main className="workspace">
      <div className="page-heading"><h1>{page.label}</h1>
        {(page.href === '/' || page.href === '/me') && <fieldset className="range"><legend className="sr-only">用量统计范围</legend>
          {ranges.map(({ value, label }) => <label key={value}><input type="radio" name="range" checked={range === value} onChange={() => setRange(value)} /><span>{label}</span></label>)}
        </fieldset>}
      </div>
      {logoutError && <p className="form-error" role="alert">{logoutError}</p>}
      {page.href === '/' && <Overview range={range} expired={expired} />}
      {page.href === '/me' && <MyDetails range={range} expired={expired} />}
      {page.href === '/install' && <Install expired={expired} />}
      {page.href === '/admin' && viewer.role === 'admin' && <Admin viewer={viewer} expired={expired} />}
    </main>
  </>
}

createRoot(document.getElementById('root')!).render(<App />)
