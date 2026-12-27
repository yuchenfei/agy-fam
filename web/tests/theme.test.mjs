import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())

const { THEME_STORAGE_KEY, createThemeStore, parseThemeMode, resolveTheme } = await vite.ssrLoadModule('/src/theme.ts')
const { ThemeSwitch } = await vite.ssrLoadModule('/src/ThemeSwitch.tsx')
const { Login } = await vite.ssrLoadModule('/src/auth.tsx')

function createMockEnv({ stored = null, systemDark = false, throwStorage = false } = {}) {
  const data = new Map(stored === null ? [] : [[THEME_STORAGE_KEY, stored]])
  const root = { dataset: {} }
  const mediaListeners = new Set()
  const storageListeners = new Set()
  const media = {
    matches: systemDark,
    addEventListener(type, fn) {
      if (type === 'change') mediaListeners.add(fn)
    },
    removeEventListener(type, fn) {
      if (type === 'change') mediaListeners.delete(fn)
    },
  }
  const storage = {
    getItem(key) {
      if (throwStorage) throw new Error('storage disabled')
      return data.has(key) ? data.get(key) : null
    },
    setItem(key, value) {
      if (throwStorage) throw new Error('storage disabled')
      data.set(key, String(value))
    },
  }
  return {
    data,
    root,
    mediaListeners,
    storageListeners,
    env: {
      getStorage: () => storage,
      matchMedia: () => media,
      getRoot: () => root,
      addStorageListener(fn) {
        storageListeners.add(fn)
        return () => storageListeners.delete(fn)
      },
    },
    setSystemDark(next) {
      media.matches = next
      for (const fn of mediaListeners) fn({ matches: next })
    },
    dispatchStorage(key, value) {
      if (value === null) data.delete(key)
      else data.set(key, value)
      for (const fn of storageListeners) fn({ key })
    },
  }
}

test('parseThemeMode and resolveTheme fall back to auto and system preference', () => {
  assert.equal(parseThemeMode(null), 'auto')
  assert.equal(parseThemeMode('auto'), 'auto')
  assert.equal(parseThemeMode('invalid'), 'auto')
  assert.equal(parseThemeMode('light'), 'light')
  assert.equal(parseThemeMode('dark'), 'dark')

  assert.equal(resolveTheme('auto', false), 'light')
  assert.equal(resolveTheme('auto', true), 'dark')
  assert.equal(resolveTheme('light', true), 'light')
  assert.equal(resolveTheme('dark', false), 'dark')
})

test('store defaults to auto and follows live OS color-scheme changes', () => {
  const mock = createMockEnv({ systemDark: true })
  const store = createThemeStore(mock.env)
  assert.deepEqual(store.getSnapshot(), { mode: 'auto', resolved: 'dark' })
  assert.equal(mock.root.dataset.theme, 'dark')
  assert.equal(mock.root.dataset.themeMode, 'auto')

  let notifications = 0
  const unsubscribe = store.subscribe(() => {
    notifications += 1
  })
  mock.setSystemDark(false)
  assert.deepEqual(store.getSnapshot(), { mode: 'auto', resolved: 'light' })
  assert.equal(mock.root.dataset.theme, 'light')
  assert.equal(notifications, 1)

  mock.setSystemDark(true)
  assert.deepEqual(store.getSnapshot(), { mode: 'auto', resolved: 'dark' })
  assert.equal(mock.root.dataset.theme, 'dark')
  assert.equal(notifications, 2)

  unsubscribe()
  assert.equal(mock.mediaListeners.size, 0)
  assert.equal(mock.storageListeners.size, 0)
})

test('explicit light and dark modes persist and ignore OS switches until back to auto', () => {
  const mock = createMockEnv({ systemDark: false })
  const store = createThemeStore(mock.env)
  let notifications = 0
  const unsubscribe = store.subscribe(() => {
    notifications += 1
  })

  store.setMode('dark')
  assert.equal(mock.data.get(THEME_STORAGE_KEY), 'dark')
  assert.deepEqual(store.getSnapshot(), { mode: 'dark', resolved: 'dark' })
  assert.equal(mock.root.dataset.theme, 'dark')
  assert.equal(mock.root.dataset.themeMode, 'dark')
  assert.equal(notifications, 1)

  mock.setSystemDark(true)
  assert.deepEqual(store.getSnapshot(), { mode: 'dark', resolved: 'dark' })
  assert.equal(notifications, 1)

  store.setMode('light')
  assert.equal(mock.data.get(THEME_STORAGE_KEY), 'light')
  assert.deepEqual(store.getSnapshot(), { mode: 'light', resolved: 'light' })
  assert.equal(mock.root.dataset.theme, 'light')
  assert.equal(notifications, 2)

  store.setMode('auto')
  assert.equal(mock.data.get(THEME_STORAGE_KEY), 'auto')
  assert.deepEqual(store.getSnapshot(), { mode: 'auto', resolved: 'dark' })
  assert.equal(mock.root.dataset.theme, 'dark')
  assert.equal(mock.root.dataset.themeMode, 'auto')
  assert.equal(notifications, 3)

  unsubscribe()
})

test('store handles invalid persisted values, storage errors and cross-tab storage events', () => {
  const invalid = createMockEnv({ stored: 'sepia', systemDark: true })
  const invalidStore = createThemeStore(invalid.env)
  assert.deepEqual(invalidStore.getSnapshot(), { mode: 'auto', resolved: 'dark' })

  const broken = createMockEnv({ systemDark: false, throwStorage: true })
  const brokenStore = createThemeStore(broken.env)
  assert.deepEqual(brokenStore.getSnapshot(), { mode: 'auto', resolved: 'light' })
  brokenStore.setMode('dark')
  assert.deepEqual(brokenStore.getSnapshot(), { mode: 'dark', resolved: 'dark' })

  const synced = createMockEnv({ systemDark: false })
  const syncedStore = createThemeStore(synced.env)
  const unsubscribe = syncedStore.subscribe(() => {})
  synced.dispatchStorage('other-key', 'dark')
  assert.deepEqual(syncedStore.getSnapshot(), { mode: 'auto', resolved: 'light' })
  synced.dispatchStorage(THEME_STORAGE_KEY, 'dark')
  assert.deepEqual(syncedStore.getSnapshot(), { mode: 'dark', resolved: 'dark' })
  assert.equal(synced.root.dataset.theme, 'dark')
  unsubscribe()
})

test('ThemeSwitch and Login render accessible auto, light and dark options with auto checked by default', () => {
  const markup = renderToStaticMarkup(createElement(ThemeSwitch))
  assert.match(markup, /主题模式/)
  assert.match(markup, /<input[^>]*checked=""[^>]*value="auto"/)
  assert.doesNotMatch(markup, /<input[^>]*checked=""[^>]*value="(?:light|dark)"/)
  assert.match(markup, /自动/)
  assert.match(markup, /亮色/)
  assert.match(markup, /夜间/)

  const loginMarkup = renderToStaticMarkup(createElement(Login, { signedIn: () => {}, initialError: '' }))
  assert.match(loginMarkup, /class="auth-header"/)
  assert.match(loginMarkup, /class="theme-switch"/)
})
