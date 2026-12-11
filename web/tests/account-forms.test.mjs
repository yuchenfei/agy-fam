import assert from 'node:assert/strict'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createServer } from 'vite'

const vite = await createServer({
  root: fileURLToPath(new URL('..', import.meta.url)),
  configFile: false,
  server: { middlewareMode: true, ws: false, watch: null },
})
after(() => vite.close())

const { CredentialSetup } = await vite.ssrLoadModule('/src/auth.tsx')
const { SettingsPage } = await vite.ssrLoadModule('/src/settings.tsx')
const member = {
  id: 1,
  name: '测试成员',
  username: 'member',
  google_email: null,
  role: 'member',
  needs_credential_setup: false,
}

function emailInput(markup) {
  const input = markup.match(/<input\b[^>]*\bname="google_email"[^>]*>/)?.[0]
  assert.ok(input, 'the Google account email input is present')
  assert.match(input, /\btype="email"/)
  return input
}

test('activation requires a Google account email with a dotted domain', () => {
  const markup = renderToStaticMarkup(createElement(CredentialSetup, { member }))
  const input = emailInput(markup)
  assert.match(input, /\brequired=""/)
  const pattern = input.match(/\bpattern="([^"]+)"/)?.[1]
  assert.ok(pattern)
  const validEmail = new RegExp(`^(?:${pattern})$`, 'v')
  assert.ok(validEmail.test('member+test@example.com'))
  assert.ok(!validEmail.test('member@example'))
  assert.match(markup, /用于关联本机 Magpie 的 agy 流量，其他 Google 账号用量将自动忽略/)
})

test('an existing account without an email can still save other profile fields', () => {
  const markup = renderToStaticMarkup(createElement(SettingsPage, { viewer: member }))
  const input = emailInput(markup)
  assert.doesNotMatch(input, /\brequired=/)
  assert.match(input, /\bvalue=""/)
  assert.match(markup, /尚未填写，填写后将自动同步到你名下的 agy-agent 用于按邮箱过滤 Magpie 记录/)
})

test('personal settings prefill the linked Google account email', () => {
  const viewer = { ...member, google_email: 'member@example.com' }
  const markup = renderToStaticMarkup(createElement(SettingsPage, { viewer }))
  assert.match(emailInput(markup), /\bvalue="member@example\.com"/)
  assert.doesNotMatch(markup, /尚未填写/)
})
