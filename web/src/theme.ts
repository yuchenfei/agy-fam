import { useSyncExternalStore } from 'react'

export type ThemeMode = 'auto' | 'light' | 'dark'
export type ResolvedTheme = 'light' | 'dark'

export type ThemeSnapshot = {
  mode: ThemeMode
  resolved: ResolvedTheme
}

export const THEME_STORAGE_KEY = 'agy-fam.theme'
export const themeOptions: readonly { value: ThemeMode; label: string }[] = [
  { value: 'auto', label: '自动' },
  { value: 'light', label: '亮色' },
  { value: 'dark', label: '夜间' },
]

const MEDIA_QUERY = '(prefers-color-scheme: dark)'
const SERVER_SNAPSHOT: ThemeSnapshot = { mode: 'auto', resolved: 'light' }

export function parseThemeMode(raw: unknown): ThemeMode {
  return raw === 'light' || raw === 'dark' ? raw : 'auto'
}

export function resolveTheme(mode: ThemeMode, systemDark: boolean): ResolvedTheme {
  if (mode === 'light' || mode === 'dark') return mode
  return systemDark ? 'dark' : 'light'
}

type MediaQueryLike = {
  matches: boolean
  addEventListener?: (type: 'change', listener: (event: { matches: boolean }) => void) => void
  removeEventListener?: (type: 'change', listener: (event: { matches: boolean }) => void) => void
  addListener?: (listener: (event: { matches: boolean }) => void) => void
  removeListener?: (listener: (event: { matches: boolean }) => void) => void
}

type StorageLike = Pick<Storage, 'getItem' | 'setItem'>

type ThemeEnv = {
  getStorage?: () => StorageLike | null
  matchMedia?: (query: string) => MediaQueryLike | null
  getRoot?: () => HTMLElement | null
  addStorageListener?: (listener: (event: { key: string | null }) => void) => () => void
}

function defaultEnv(): ThemeEnv {
  return {
    getStorage() {
      if (typeof window === 'undefined') return null
      try {
        return window.localStorage
      } catch {
        return null
      }
    },
    matchMedia(query) {
      if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return null
      return window.matchMedia(query)
    },
    getRoot() {
      return typeof document === 'undefined' ? null : document.documentElement
    },
    addStorageListener(listener) {
      if (typeof window === 'undefined') return () => {}
      const handler = (event: StorageEvent) => listener({ key: event.key })
      window.addEventListener('storage', handler)
      return () => window.removeEventListener('storage', handler)
    },
  }
}

export function createThemeStore(env: ThemeEnv = defaultEnv()) {
  const listeners = new Set<() => void>()
  let stopExternal: (() => void) | null = null

  function readStoredMode(): ThemeMode {
    try {
      return parseThemeMode(env.getStorage?.()?.getItem(THEME_STORAGE_KEY))
    } catch {
      return 'auto'
    }
  }

  function readSystemDark(): boolean {
    return Boolean(env.matchMedia?.(MEDIA_QUERY)?.matches)
  }

  function applyToDom(next: ThemeSnapshot) {
    const root = env.getRoot?.()
    if (!root) return
    root.dataset.theme = next.resolved
    root.dataset.themeMode = next.mode
  }

  let mode: ThemeMode = readStoredMode()
  let systemDark: boolean = readSystemDark()
  let snapshot: ThemeSnapshot = { mode, resolved: resolveTheme(mode, systemDark) }
  applyToDom(snapshot)

  function update(nextMode: ThemeMode, nextSystemDark: boolean) {
    mode = nextMode
    systemDark = nextSystemDark
    const nextResolved = resolveTheme(mode, systemDark)
    if (snapshot.mode === mode && snapshot.resolved === nextResolved) return
    snapshot = { mode, resolved: nextResolved }
    applyToDom(snapshot)
    for (const listener of listeners) listener()
  }

  function attachExternal() {
    if (stopExternal) return
    const media = env.matchMedia?.(MEDIA_QUERY)
    const onMediaChange = (event: { matches: boolean }) => {
      update(mode, Boolean(event.matches))
    }
    if (media) {
      if (media.addEventListener) media.addEventListener('change', onMediaChange)
      else media.addListener?.(onMediaChange)
    }
    const removeStorage = env.addStorageListener?.((event) => {
      if (event.key !== null && event.key !== THEME_STORAGE_KEY) return
      update(readStoredMode(), systemDark)
    })
    stopExternal = () => {
      if (media) {
        if (media.removeEventListener) media.removeEventListener('change', onMediaChange)
        else media.removeListener?.(onMediaChange)
      }
      removeStorage?.()
      stopExternal = null
    }
  }

  return {
    getSnapshot(): ThemeSnapshot {
      return snapshot
    },
    getServerSnapshot(): ThemeSnapshot {
      return SERVER_SNAPSHOT
    },
    setMode(next: ThemeMode) {
      const parsed = parseThemeMode(next)
      try {
        env.getStorage?.()?.setItem(THEME_STORAGE_KEY, parsed)
      } catch {
        // Ignore storage errors (e.g. private browsing) and keep in-memory state.
      }
      update(parsed, readSystemDark())
    },
    subscribe(listener: () => void) {
      if (listeners.size === 0) {
        attachExternal()
        update(readStoredMode(), readSystemDark())
      }
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
        if (listeners.size === 0) stopExternal?.()
      }
    },
  }
}

export const themeStore = createThemeStore()

export function setThemeMode(mode: ThemeMode) {
  themeStore.setMode(mode)
}

export function useTheme(): ThemeSnapshot {
  return useSyncExternalStore(themeStore.subscribe, themeStore.getSnapshot, themeStore.getServerSnapshot)
}
