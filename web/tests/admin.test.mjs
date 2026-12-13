import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer, normalizePath } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const admin = normalizePath(fileURLToPath(new URL('../src/admin.tsx', import.meta.url)))
const vite = await createServer({
  root,
  configFile: false,
  server: { middlewareMode: true, ws: false, watch: null },
  plugins: [{
    name: 'export-settings-form-for-test',
    transform: (code, id) => id === admin ? `${code}\nexport { GlobalSettingsForm, settingsFromForm }` : undefined,
  }],
})
after(() => vite.close())

const { GlobalSettingsForm, settingsFromForm } = await vite.ssrLoadModule('/src/admin.tsx')
const current = {
  visibility_mode: 'transparent',
  usage_interval_minutes: 10,
  quota_interval_minutes: 3,
  probe_stale_cycles: 3,
  probe_stale_minutes: 9,
  auto_update_agents: true,
}

test('the settings form allows quota to be shorter than usage', () => {
  const form = renderToStaticMarkup(createElement(GlobalSettingsForm, { current }))
  for (const [field, value] of [['usage', 10], ['quota', 3]]) {
    const input = form.match(new RegExp(`<input\\b[^>]*\\bname="${field}_interval_minutes"[^>]*>`))?.[0]
    assert.ok(input, `${field} interval input is present`)
    assert.match(input, /\bmin="3"/)
    assert.match(input, /\bmax="60"/)
    assert.match(input, new RegExp(`\\bvalue="${value}"`))
  }
  assert.match(form, /探针设备按两者中的较短周期唤醒/)
  assert.match(form, /当前约 9 分钟无上报判定为离线/)
})

for (const enabled of [true, false]) {
  test(`the settings form renders auto-update as ${enabled} and submits the opposite state after toggling`, () => {
    const form = renderToStaticMarkup(createElement(GlobalSettingsForm, {
      current: { ...current, auto_update_agents: enabled },
    }))
    assert.match(form, /允许客户端自动更新/)
    const checkbox = form.match(/<input\b[^>]*\bname="auto_update_agents"[^>]*>/)?.[0]
    assert.ok(checkbox)
    assert.match(checkbox, /\btype="checkbox"/)
    assert.equal(/\bchecked=""/.test(checkbox), enabled)

    const fields = new FormData()
    const { probe_stale_minutes, auto_update_agents, ...editable } = current
    for (const [key, value] of Object.entries(editable)) fields.set(key, String(value))
    if (enabled) fields.set('auto_update_agents', 'on')
    assert.equal(settingsFromForm(fields).auto_update_agents, enabled)

    if (fields.has('auto_update_agents')) fields.delete('auto_update_agents')
    else fields.set('auto_update_agents', 'on')
    assert.deepEqual(settingsFromForm(fields), { ...editable, auto_update_agents: !enabled })
  })
}
