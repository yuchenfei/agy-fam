import assert from 'node:assert/strict'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer, normalizePath } from 'vite'

test('the settings form allows quota to be shorter than usage', async () => {
  const root = fileURLToPath(new URL('..', import.meta.url))
  const admin = normalizePath(fileURLToPath(new URL('../src/admin.tsx', import.meta.url)))
  const vite = await createServer({
    root,
    configFile: false,
    server: { middlewareMode: true, ws: false, watch: null },
    plugins: [{
      name: 'export-settings-form-for-test',
      transform: (code, id) => id === admin ? `${code}\nexport { GlobalSettingsForm }` : undefined,
    }],
  })
  try {
    const { GlobalSettingsForm } = await vite.ssrLoadModule('/src/admin.tsx')
    const form = renderToStaticMarkup(createElement(GlobalSettingsForm, {
      current: {
        visibility_mode: 'transparent',
        usage_interval_minutes: 10,
        quota_interval_minutes: 3,
        probe_stale_cycles: 3,
        probe_stale_minutes: 9,
      },
    }))
    for (const [field, value] of [['usage', 10], ['quota', 3]]) {
      const input = form.match(new RegExp(`<input\\b[^>]*\\bname="${field}_interval_minutes"[^>]*>`))?.[0]
      assert.ok(input, `${field} interval input is present`)
      assert.match(input, /\bmin="3"/)
      assert.match(input, /\bmax="60"/)
      assert.match(input, new RegExp(`\\bvalue="${value}"`))
    }
    assert.match(form, /探针设备按两者中的较短周期唤醒/)
    assert.match(form, /当前约 9 分钟无上报判定为离线/)
  } finally {
    await vite.close()
  }
})
