import { useCallback, useEffect, useState, type MouseEvent } from 'react'
import { createRoot } from 'react-dom/client'
import { CredentialSetup, Login, signIn } from './auth'
import { api, ApiError, type Member, type Range } from './api'
import { MyDetails, Overview } from './dashboard'
import { Install } from './devices'
import { SettingsPage } from './settings'
import { useTheme } from './theme'
import { ThemeSwitch } from './ThemeSwitch'
import { message, roleLabel } from './ui'
import { UpdateBanner, watchForeground } from './UpdateBanner'
import './styles.css'

const pages = [
  { href: '/', label: '总览' }, { href: '/me', label: '我的明细' },
  { href: '/install', label: '接入设备' }, { href: '/settings', label: '设置' },
] as const
const ranges: { value: Range; label: string }[] = [
  { value: '5h', label: '近 5 小时' }, { value: '7d', label: '近 7 天' }, { value: '30d', label: '近 30 天' },
]

function Dashboard({ version }: { version?: string }) {
  const [viewer, setViewer] = useState<Member | null>()
  const [authError, setAuthError] = useState('')
  const [logoutError, setLogoutError] = useState('')
  const [loggingOut, setLoggingOut] = useState(false)
  const [path, setPath] = useState(window.location.pathname)
  const [range, setRange] = useState<Range>('5h')
  useEffect(() => {
    const token = new URLSearchParams(window.location.search).get('token')
    const session = token ? signIn({ token }) : api.viewer()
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
  const page = pages.find(({ href }) => href === (path === '/admin' ? '/settings' : path)) ?? pages[0]
  useEffect(() => {
    if (viewer && !viewer.needs_credential_setup && page.href !== path) {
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
  function updateViewer(member: Member) {
    setViewer((current) => current?.id === member.id ? member : current)
  }
  function completeSetup(member: Member) {
    window.history.replaceState(window.history.state, '', '/')
    setPath('/')
    updateViewer(member)
  }
  if (viewer === undefined) return <main className="auth-shell"><p role="status">正在验证登录…</p></main>
  if (!viewer) return <Login signedIn={setViewer} initialError={authError} />
  const settingUp = viewer.needs_credential_setup
  const identity = viewer.username ? `@${viewer.username} · ${roleLabel[viewer.role]}` : roleLabel[viewer.role]
  return <>
    <header className="topbar"><div className="topbar-inner">
      {settingUp ? <span className="brand">agy-fam</span> : <>
        <a className="brand" href="/" onClick={(event) => navigate(event, '/')}>agy-fam</a>
        <nav aria-label="看板导航">{pages.map(({ href, label }) =>
          <a href={href} key={href} aria-current={page.href === href ? 'page' : undefined} onClick={(event) => navigate(event, href)}>{label}</a>,
        )}</nav>
      </>}
      <ThemeSwitch />
      <div className="account"><div className="account-badge" title={`${viewer.name} · ${identity}`}>
        <span>{viewer.name}</span><small className="muted">{identity}</small>
      </div><button onClick={() => void logout()} disabled={loggingOut}>退出登录</button></div>
    </div></header>
    {logoutError && <p className="workspace form-error" role="alert">{logoutError}</p>}
    {settingUp ? <CredentialSetup member={viewer} completed={completeSetup} expired={expired} /> : <main className="workspace">
      <div className="page-heading"><h1>{page.label}</h1>
        {(page.href === '/' || page.href === '/me') && <fieldset className="range"><legend className="sr-only">用量统计范围</legend>
          {ranges.map(({ value, label }) => <label key={value}><input type="radio" name="range" checked={range === value} onChange={() => setRange(value)} /><span>{label}</span></label>)}
        </fieldset>}
      </div>
      {page.href === '/' && <Overview range={range} expired={expired} />}
      {page.href === '/me' && <MyDetails key={viewer.id} viewerId={viewer.id} range={range} expired={expired} />}
      {page.href === '/install' && <Install expired={expired} />}
      {page.href === '/settings' && <SettingsPage viewer={viewer} updated={updateViewer} expired={expired} version={version} />}
    </main>}
  </>
}

function App() {
  useTheme()
  const [health, setHealth] = useState<Awaited<ReturnType<typeof api.health>>>()
  useEffect(() => {
    const controller = new AbortController()
    void api.health(controller.signal).then(setHealth).catch(() => {
      // Build metadata is optional when the server is unreachable.
    })
    const stop = watchForeground(() => {
      void api.health(controller.signal).catch(() => {})
    })
    return () => {
      stop()
      controller.abort()
    }
  }, [])

  return <>
    <UpdateBanner />
    <Dashboard version={health?.version} />
    {health?.version && health.repository && <footer className="site-footer muted">
      <span>v{health.version}</span>
      <a href={health.repository} target="_blank" rel="noreferrer">GitHub 仓库</a>
    </footer>}
  </>
}

createRoot(document.getElementById('root')!).render(<App />)
