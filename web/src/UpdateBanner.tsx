import { useSyncExternalStore } from 'react'
import { updates } from './api'

export function watchForeground(check: () => void) {
  let lastCheck = -Infinity
  function onVisibilityChange() {
    const now = Date.now()
    if (document.visibilityState !== 'visible' || now - lastCheck < 60_000) return
    lastCheck = now
    check()
  }
  document.addEventListener('visibilitychange', onVisibilityChange)
  return () => document.removeEventListener('visibilitychange', onVisibilityChange)
}

export function UpdateBanner() {
  const update = useSyncExternalStore(updates.subscribe, updates.current, updates.current)
  if (!update) return null
  return <aside className="update-banner" role="status">
    <p>{update.version
      ? `发现新版本（v${update.version}），刷新页面以加载最新内容`
      : '服务端已更新，刷新页面以加载最新版本'}</p>
    <button className="primary" onClick={() => window.location.reload()}>立即刷新</button>
    <button onClick={updates.dismiss}>稍后</button>
  </aside>
}
