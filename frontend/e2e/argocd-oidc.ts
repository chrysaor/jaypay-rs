import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { parseEnv } from 'node:util'
import { chromium, type Browser } from '@playwright/test'

const settings = parseEnv(readFileSync(0, 'utf8'))

function setting(key: string) {
  const value = settings[key]
  if (!value) throw new Error('Missing ' + key)
  return value
}

function origin(key: string) {
  const value = setting(key)
  if (!URL.canParse(value)) throw new Error('Invalid origin for ' + key)
  const url = new URL(value)
  if (value !== url.origin || url.protocol !== 'https:' || !['localhost', '127.0.0.1'].includes(url.hostname)) {
    throw new Error('Expected a loopback HTTPS origin for ' + key)
  }
  return value
}

const argo = origin('ARGOCD_TEST_URL')
const issuer = origin('KEYCLOAK_TEST_URL')
assert.notEqual(new URL(argo).hostname, new URL(issuer).hostname)
const pin = setting('OIDC_TEST_SPKI')
assert.match(pin, /^[a-zA-Z0-9+/]{43}=$/)
const accounts = [
  { name: 'reader', password: setting('OIDC_READER_PASSWORD'), reader: true },
  { name: 'unmapped', password: setting('OIDC_UNMAPPED_PASSWORD'), reader: false },
]
let stage = 'start Chromium'

async function check(browser: Browser, account: typeof accounts[number]) {
  const context = await browser.newContext({ serviceWorkers: 'block' })
  try {
    const page = await context.newPage()
    page.setDefaultTimeout(20000)
    await context.routeWebSocket('**/*', socket => { void socket.close() })
    await context.route('**/*', async route => {
      let mainFrame: boolean
      try {
        mainFrame = route.request().frame() === page.mainFrame()
      } catch {
        await route.abort()
        return
      }
      if (mainFrame) await route.continue()
      else await route.abort()
    })
    const session = await context.newCDPSession(page)
    session.on('Fetch.requestPaused', ({ requestId, request }) => {
      const url = new URL(request.url)
      const allowed = url.origin === issuer || (url.origin === argo && request.method !== 'POST')
      const decision = allowed
        ? session.send('Fetch.continueRequest', { requestId })
        : session.send('Fetch.failRequest', { requestId, errorReason: 'BlockedByClient' })
      void decision.catch(() => page.close())
    })
    await session.send('Fetch.enable')
    stage = 'Argo CD login'
    await page.goto(argo + '/login')
    await page.getByText(/Log in via Keycloak/i).first().click()
    stage = 'staff realm sign-in'
    await page.waitForURL(issuer + '/realms/staff/**')
    await page.locator('#username').fill(account.name)
    await page.locator('#password').fill(account.password)
    await page.locator('#kc-login').click()
    stage = 'OIDC callback'
    await page.waitForURL(argo + '/applications**')
    stage = 'staff group and application list'
    const access = await page.evaluate(async () => {
      async function read<T>(path: string) {
        const response = await fetch('/api/v1/' + path, { redirect: 'error', signal: AbortSignal.timeout(10000) })
        if (!response.ok) throw new Error('API request failed')
        return await response.json() as T
      }
      const user = await read<{ loggedIn: boolean, groups?: string[] }>('session/userinfo')
      const apps = await read<{ items?: { metadata: { name: string } }[] }>('applications')
      return {
        loggedIn: user.loggedIn,
        member: (user.groups ?? []).includes('example:money-readers'),
        names: (apps.items ?? []).map(app => app.metadata.name),
      }
    })
    assert.equal(access.loggedIn, true)
    assert.equal(access.member, account.reader)
    assert.deepEqual(access.names, account.reader ? ['dev-money-service'] : [])
    for (const permission of [
      'applications/get/dev/dev-money-service',
      'applications/get/dev/dev-money-query-service',
      'applications/get/prod/prod-money-service',
      'applications/sync/dev/dev-money-service',
      'applications/override/dev/dev-money-service',
      'logs/get/dev/dev-money-service',
      'exec/create/dev/dev-money-service',
    ]) {
      stage = 'permission ' + permission
      const answer = await page.evaluate(async path => {
        const response = await fetch('/api/v1/account/can-i/' + path, { redirect: 'error', signal: AbortSignal.timeout(10000) })
        if (!response.ok) throw new Error('Permission query failed')
        return (await response.json() as { value: string }).value
      }, permission)
      const allowed = account.reader && permission === 'applications/get/dev/dev-money-service'
      assert.equal(answer, allowed ? 'yes' : 'no')
    }
    if (account.reader) {
      stage = 'application card'
      await page.getByText('dev-money-service', { exact: true }).first().waitFor()
    }
    console.log(account.name + ': sign-in, application visibility and permissions passed')
  } finally {
    await context.close()
  }
}

try {
  const browser = await chromium.launch({
    args: ['--ignore-certificate-errors-spki-list=' + pin],
    env: { PATH: process.env.PATH, HOME: process.env.HOME, TMPDIR: process.env.TMPDIR },
  })
  try {
    for (const account of accounts) await check(browser, account)
  } finally {
    await browser.close()
  }
} catch {
  console.error('Argo CD OIDC check failed at ' + stage)
  process.exitCode = 1
}
