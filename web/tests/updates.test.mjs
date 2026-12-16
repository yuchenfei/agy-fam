import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  configFile: false,
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())
const { api, updates } = await vite.ssrLoadModule('/src/api.ts')
const { UpdateBanner, watchForeground } = await vite.ssrLoadModule('/src/UpdateBanner.tsx')

test('API headers and health checks show updates and dismiss only the selected build', async (t) => {
  let build = 'a'
  let version = '1.0.0'
  t.mock.method(globalThis, 'fetch', async url => url === '/healthz'
    ? Response.json({ version, build_id: build })
    : Response.json({}, { status: 401, headers: { 'X-App-Build': build, 'X-App-Version': version } }))
  const viewer = () => assert.rejects(api.viewer(), { status: 401 })
  const health = () => api.health(new AbortController().signal)
  const banner = () => renderToStaticMarkup(createElement(UpdateBanner))
  const notify = t.mock.fn()
  const unsubscribe = updates.subscribe(notify)
  await viewer()
  await health()
  assert.equal(banner(), '')
  build = 'b'
  await viewer()
  assert.match(banner(), /服务端已更新/)
  assert.match(banner(), /立即刷新/)
  assert.match(banner(), /稍后/)
  updates.dismiss()
  await health()
  await viewer()
  assert.equal(banner(), '')
  version = '1.1.0'
  build = 'c'
  await health()
  assert.match(banner(), /发现新版本（v1\.1\.0）/)
  assert.equal(notify.mock.callCount(), 3)
  unsubscribe()
  updates.dismiss()
  assert.equal(notify.mock.callCount(), 3)
})

test('foreground checks ignore hidden events and throttle to once per minute', (t) => {
  const doc = new EventTarget()
  globalThis.document = doc
  t.after(() => { delete globalThis.document })
  let now = 0
  t.mock.method(Date, 'now', () => now)
  const check = t.mock.fn()
  const stop = watchForeground(check)
  const change = state => {
    doc.visibilityState = state
    doc.dispatchEvent(new Event('visibilitychange'))
  }
  change('hidden')
  assert.equal(check.mock.callCount(), 0)
  change('visible')
  now = 59_999
  change('visible')
  assert.equal(check.mock.callCount(), 1)
  now = 60_000
  change('visible')
  stop()
  now = 120_000
  change('visible')
  assert.equal(check.mock.callCount(), 2)
})
