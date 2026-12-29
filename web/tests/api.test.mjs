import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { test } from 'node:test'
import ts from 'typescript'

const source = await readFile(new URL('../src/api.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext },
})
const { api, ApiError } = await import(`data:text/javascript,${encodeURIComponent(outputText)}`)

function expectRequest(t, method, path, body, response = new Response(null, { status: 204 })) {
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, `/api/v1${path}`)
    assert.equal(options.method, method)
    assert.deepEqual(options.body && JSON.parse(options.body), body)
    return response
  })
}

test('password login sends username and password without a token', async (t) => {
  expectRequest(t, 'POST', '/auth/login', { username: 'member', password: 'test-password' })
  await api.login({ username: 'member', password: 'test-password' })
})

test('activation login sends only the activation token', async (t) => {
  expectRequest(t, 'POST', '/auth/login', { token: 'test-activation' })
  await api.login({ token: 'test-activation' })
})

test('a configured-account response is distinguishable from a bad password', async (t) => {
  expectRequest(t, 'POST', '/auth/login', { token: 'test-activation' }, Response.json(
    { error: 'account already configured; sign in with username and password' }, { status: 401 },
  ))
  await assert.rejects(api.login({ token: 'test-activation' }), { name: 'Error', status: 401, message: '账号已配置，请使用用户名和密码登录' })
})

const profile = { username: 'member', name: '测试成员', google_email: 'member@example.com' }
const member = { ...profile, id: 1, role: 'member', needs_credential_setup: false }
const credentials = { ...profile, password: 'test-password' }

test('account setup sends the Google account email with the credentials', async (t) => {
  expectRequest(t, 'POST', '/account/setup', credentials, Response.json(member))
  assert.deepEqual(await api.setup(credentials), member)
})

test('profile PATCH sends the Google account email and returns the updated member', async (t) => {
  expectRequest(t, 'PATCH', '/account/profile', profile, Response.json(member))
  assert.deepEqual(await api.updateProfile(profile), member)
})

test('account setup shows a Chinese validation message for a rejected Google account email', async (t) => {
  const detail = 'google_email must be a valid email address'
  expectRequest(t, 'POST', '/account/setup', credentials, Response.json({ error: detail }, { status: 400 }))
  await assert.rejects(api.setup(credentials), { status: 400, detail, message: '请输入有效的 Google 账号邮箱' })
})

const settingsUpdate = {
  visibility_mode: 'anonymous_others',
  usage_interval_minutes: 10,
  quota_interval_minutes: 3,
  probe_stale_cycles: 3,
  auto_update_agents: false,
}
const settingsView = { ...settingsUpdate, probe_stale_minutes: 9 }

test('global settings PATCH sends editable fields and receives the computed timeout', async (t) => {
  expectRequest(t, 'PATCH', '/admin/settings', settingsUpdate, Response.json(settingsView))
  assert.deepEqual(await api.updateSettings(settingsUpdate), settingsView)
})

for (const [detail, message] of [
  ['usage_interval_minutes must be between 3 and 60', '用量同步周期须为 3–60 分钟'],
  ['quota_interval_minutes must be between 3 and 60', '额度探针周期须为 3–60 分钟'],
  ['probe_stale_cycles must be between 2 and 10', '探针离线判定轮数须为 2–10 轮'],
]) {
  test(`global settings shows a Chinese validation message for ${detail}`, async (t) => {
    expectRequest(t, 'PATCH', '/admin/settings', settingsUpdate, Response.json({ error: detail }, { status: 400 }))
    await assert.rejects(api.updateSettings(settingsUpdate), { status: 400, message, detail })
  })
}

test('rate limiting displays the delay from Retry-After', async (t) => {
  expectRequest(t, 'POST', '/auth/login', { username: 'member', password: 'test-password' }, Response.json(
    { error: 'too many failed login attempts' }, { status: 429, headers: { 'Retry-After': '42' } },
  ))
  await assert.rejects(api.login({ username: 'member', password: 'test-password' }), (error) => {
    assert.ok(error instanceof ApiError)
    assert.equal(error.status, 429)
    assert.match(error.message, /42 秒/)
    return true
  })
})

test('dashboard defaults to the current Gemini cycle on both pages', async (t) => {
  const requests = []
  t.mock.method(globalThis, 'fetch', async (url) => {
    requests.push(url)
    return Response.json({})
  })
  const { signal } = new AbortController()
  await api.summary('5h', signal)
  await api.details('7d', signal)
  assert.deepEqual(requests, ['/api/v1/dashboard/summary?range=5h&pool=gemini', '/api/v1/dashboard/me?range=7d&pool=gemini'])
})

test('dashboard requests the same Claude cycle by official end on both pages', async (t) => {
  const requests = []
  t.mock.method(globalThis, 'fetch', async (url) => {
    requests.push(url)
    return Response.json({})
  })
  const { signal } = new AbortController()
  await api.summary('7d', signal, 'claude', 1700604800)
  await api.details('7d', signal, 'claude', 1700604800)
  assert.deepEqual(requests, [
    '/api/v1/dashboard/summary?range=7d&pool=claude&cycle=1700604800',
    '/api/v1/dashboard/me?range=7d&pool=claude&cycle=1700604800',
  ])
})

test('dashboard never pins a 30 day range to a cycle', async (t) => {
  expectRequest(t, 'GET', '/dashboard/me?range=30d&pool=claude')
  await api.details('30d', new AbortController().signal, 'claude', 1700604800)
})
