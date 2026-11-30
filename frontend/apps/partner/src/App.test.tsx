import { fakeRoutes } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { leaveFor } from './leave'
import { renderApp } from './test/render'

const thisTab = 'state-from-this-tab'
const verifier = 'verifier-from-this-tab'
const code = 'code-from-keycloak'

const methods = [
  {
    method: 'oidc',
    label: 'OIDC',
    endpoints: 'http://localhost:8090/realms/customer/protocol/openid-connect',
    clientId: 'jaypay-partner-site',
    issuer: 'http://localhost:8090/realms/customer',
    hint: null,
  },
  {
    method: 'saml',
    label: 'SAML',
    endpoints: '/realms/partner/protocol/openid-connect',
    clientId: 'partner-site',
    issuer: 'http://localhost:8094/realms/partner',
    hint: 'jaypay',
  },
] as const

type Method = (typeof methods)[number]

function base64url(value: unknown) {
  return btoa(JSON.stringify(value)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

function jwt(claims: object) {
  return [base64url({ alg: 'RS256' }), base64url(claims), 'signature'].join('.')
}

function idTokenOf({ issuer }: Method) {
  return jwt({
    iss: issuer,
    sub: 'user-7',
    name: 'Hong Gildong',
    email: 'hong@example.com',
    membership_id: '1',
    auth_time: 1700000000,
  })
}

function tokenRoutes(method: Method) {
  return {
    [`POST ${method.endpoints}/token`]: {
      body: {
        access_token: jwt({ iss: method.issuer }),
        refresh_token: 'refresh-1',
        id_token: idTokenOf(method),
        expires_in: 300,
        token_type: 'Bearer',
      },
    },
  }
}

function pendingKeyOf({ method }: Method) {
  return `jaypay.partner.sign-in.${method}`
}

function startedIn(method: Method, state = thisTab) {
  sessionStorage.setItem(pendingKeyOf(method), JSON.stringify({ state, verifier, returnTo: '/' }))
}

function pendingOf(method: Method) {
  return JSON.parse(sessionStorage.getItem(pendingKeyOf(method)) ?? 'null') as { state: string; verifier: string } | null
}

function lastExit() {
  const url = vi.mocked(leaveFor).mock.lastCall?.[0] ?? ''
  const [path, query = ''] = url.split('?')
  return { path, params: new URLSearchParams(query) }
}

async function challengeOf(value: string) {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value)))
  return btoa(String.fromCharCode(...digest)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

function formOf(body: string | null | undefined) {
  return Object.fromEntries(new URLSearchParams(body ?? ''))
}

function signInAt(method: Method) {
  startedIn(method)
  const requests = fakeRoutes(tokenRoutes(method))
  const user = renderApp(`/callback/${method.method}?code=${code}&state=${thisTab}`)
  return { requests, user }
}

async function claimRows() {
  const table = await screen.findByRole('table', { name: 'Claims in the ID token' })
  return within(table)
    .getAllByRole('row')
    .slice(1)
    .map((row) => [...row.querySelectorAll('th, td')].map((cell) => cell.textContent))
}

describe('the sign-in page', () => {
  test('offers both ways to sign in and calls nothing', async () => {
    const requests = fakeRoutes({})
    renderApp('/')

    expect(await screen.findByRole('heading', { name: 'Sign in with your JayPay account' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Sign in over OIDC' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Sign in over SAML' })).toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
    expect(requests).toEqual([])
  })

  test.each(methods)('the $label button sends the visitor to its realm with a PKCE challenge', async (method) => {
    fakeRoutes({})
    const user = renderApp('/')

    await user.click(await screen.findByRole('button', { name: `Sign in over ${method.label}` }))

    await waitFor(() => {
      expect(leaveFor).toHaveBeenCalledOnce()
    })
    const { path, params } = lastExit()
    const started = pendingOf(method)
    expect(path).toBe(`${method.endpoints}/auth`)
    expect(params.get('client_id')).toBe(method.clientId)
    expect(params.get('response_type')).toBe('code')
    expect(params.get('scope')).toBe('openid')
    expect(params.get('redirect_uri')).toBe(`${window.location.origin}/callback/${method.method}`)
    expect(params.get('code_challenge_method')).toBe('S256')
    expect(params.get('state')).toBe(started?.state)
    expect(params.get('code_challenge')).toBe(await challengeOf(started?.verifier ?? ''))
    expect(params.get('kc_idp_hint')).toBe(method.hint)
  })

  test('the page Keycloak returns to after sign-out says so and offers to sign in again', async () => {
    fakeRoutes({})
    renderApp('/signed-out')

    expect(await screen.findByRole('status')).toHaveTextContent('You signed out.')
    expect(screen.getByRole('button', { name: 'Sign in over OIDC' })).toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
  })
})

describe('the callback', () => {
  test.each(methods)('over $label trades the code at its realm and shows the claims it received', async (method) => {
    const { requests } = signInAt(method)

    expect(await screen.findByRole('heading', { name: `Signed in over ${method.label}` })).toBeInTheDocument()
    expect(await claimRows()).toEqual([
      ['Issuer iss', method.issuer],
      ['Name name', 'Hong Gildong'],
      ['Email email', 'hong@example.com'],
      ['Membership ID membership_id', '1'],
      ['auth_time', '1700000000'],
      ['sub', 'user-7'],
    ])
    expect(requests).toHaveLength(1)
    expect(requests[0]?.url).toBe(`${method.endpoints}/token`)
    expect(formOf(requests[0]?.body)).toEqual({
      client_id: method.clientId,
      grant_type: 'authorization_code',
      code,
      redirect_uri: `${window.location.origin}/callback/${method.method}`,
      code_verifier: verifier,
    })
    expect(pendingOf(method)).toBeNull()
    expect(localStorage.length).toBe(0)
    expect(JSON.stringify(sessionStorage)).not.toContain(idTokenOf(method))
  })

  test('a claim the token leaves out shows as not sent', async () => {
    const [oidc] = methods
    startedIn(oidc)
    fakeRoutes({
      [`POST ${oidc.endpoints}/token`]: {
        body: {
          access_token: jwt({}),
          refresh_token: 'refresh-1',
          id_token: jwt({ iss: oidc.issuer, sub: 'user-7' }),
          expires_in: 300,
        },
      },
    })
    renderApp(`/callback/oidc?code=${code}&state=${thisTab}`)

    expect(await claimRows()).toEqual([
      ['Issuer iss', oidc.issuer],
      ['Name name', 'Not sent'],
      ['Email email', 'Not sent'],
      ['Membership ID membership_id', 'Not sent'],
      ['sub', 'user-7'],
    ])
  })

  test('a callback whose state does not match this tab is refused without calling Keycloak', async () => {
    const [oidc] = methods
    startedIn(oidc)
    const requests = fakeRoutes(tokenRoutes(oidc))
    renderApp(`/callback/oidc?code=stolen&state=state-from-elsewhere`)

    expect(await screen.findByRole('alert')).toHaveTextContent('This sign-in did not start in this tab. Sign in again.')
    expect(screen.getByRole('button', { name: 'Sign in over OIDC' })).toBeInTheDocument()
    expect(requests).toEqual([])
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
  })

  test('a callback of the other way to sign in is refused even with the state of this tab', async () => {
    const [oidc, saml] = methods
    startedIn(saml)
    const requests = fakeRoutes({ ...tokenRoutes(oidc), ...tokenRoutes(saml) })
    renderApp(`/callback/oidc?code=${code}&state=${thisTab}`)

    expect(await screen.findByRole('alert')).toHaveTextContent('This sign-in did not start in this tab. Sign in again.')
    expect(requests).toEqual([])
  })

  test('an error Keycloak sends back is shown', async () => {
    const [, saml] = methods
    startedIn(saml)
    fakeRoutes({})
    renderApp(`/callback/saml?error=access_denied&error_description=Account%20is%20disabled&state=${thisTab}`)

    expect(await screen.findByRole('alert')).toHaveTextContent('Account is disabled')
  })

  test('an error in a link that this tab did not start shows no text of the link', async () => {
    const [oidc] = methods
    startedIn(oidc)
    fakeRoutes({})
    renderApp('/callback/oidc?error=access_denied&error_description=Call%20this%20number&state=state-from-elsewhere')

    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('This sign-in did not start in this tab. Sign in again.')
    expect(alert).not.toHaveTextContent('Call this number')
  })
})

describe('signing out', () => {
  test.each(methods)('after $label ends the session at its realm and forgets the tokens', async (method) => {
    const { requests, user } = signInAt(method)
    await screen.findByRole('heading', { name: `Signed in over ${method.label}` })

    await user.click(screen.getByRole('button', { name: 'Sign out' }))

    const { path, params } = lastExit()
    expect(path).toBe(`${method.endpoints}/logout`)
    expect(params.get('client_id')).toBe(method.clientId)
    expect(params.get('id_token_hint')).toBe(idTokenOf(method))
    expect(params.get('post_logout_redirect_uri')).toBe(`${window.location.origin}/signed-out`)
    expect(await screen.findByRole('button', { name: 'Sign in over OIDC' })).toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
    expect(requests).toHaveLength(1)
  })
})

test('an unknown address shows a not-found page', async () => {
  fakeRoutes({})
  renderApp('/callback/oauth?code=x&state=y')

  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeInTheDocument()
})
