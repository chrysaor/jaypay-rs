import { fakeRoutes, fakeServer, heldReply, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { screen, waitFor } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { leaveFor } from './leave'
import {
  memberToken,
  pendingKey,
  pendingSignIn,
  renderApp,
  signedInRoutes,
  testCode,
  testVerifier,
  tokenReply,
  tokenRoute,
} from './test/render'

const endpoints = '/realms/customer/protocol/openid-connect'
const balanceRoute = 'POST /api/money/money/member-money'
const walletRoutes = { ...signedInRoutes, [balanceRoute]: { body: [] } }

function lastExit() {
  const url = vi.mocked(leaveFor).mock.lastCall?.[0] ?? ''
  const [path, query = ''] = url.split('?')
  return { path, params: new URLSearchParams(query) }
}

function pending() {
  return JSON.parse(sessionStorage.getItem(pendingKey) ?? 'null') as {
    state: string
    verifier: string
    returnTo: string
  } | null
}

async function challengeOf(verifier: string) {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier)))
  return btoa(String.fromCharCode(...digest)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

function formOf(body: string | null | undefined) {
  return Object.fromEntries(new URLSearchParams(body ?? ''))
}

function tokenRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url === `${endpoints}/token`)
}

function settle() {
  return new Promise((resolve) => setTimeout(resolve, 100))
}

const refused = { status: 401, body: { error: 'UNAUTHENTICATED', message: 'Sign in again.' } }

describe('signing in', () => {
  test('a visitor who is not signed in sees the sign-in page and nothing is called', async () => {
    const requests = fakeRoutes({})
    renderApp('/send')

    expect(await screen.findByRole('heading', { name: 'Sign in to JayPay' })).toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'Create an account' })).toHaveAttribute('href', '/sign-up')
    expect(screen.queryByRole('navigation', { name: 'Main menu' })).not.toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
    expect(requests).toEqual([])
  })

  test('the sign-in button sends the visitor to Keycloak with a PKCE challenge and the page to come back to', async () => {
    fakeRoutes({})
    const user = renderApp('/send')

    await user.click(await screen.findByRole('button', { name: 'Sign in' }))

    await waitFor(() => {
      expect(leaveFor).toHaveBeenCalledOnce()
    })
    const { path, params } = lastExit()
    const started = pending()
    expect(path).toBe(`${endpoints}/auth`)
    expect(params.get('client_id')).toBe('jaypay-customer-site')
    expect(params.get('response_type')).toBe('code')
    expect(params.get('scope')).toBe('openid')
    expect(params.get('redirect_uri')).toBe(`${window.location.origin}/callback`)
    expect(params.get('code_challenge_method')).toBe('S256')
    expect(params.get('state')).toBe(started?.state)
    expect(params.get('code_challenge')).toBe(await challengeOf(started?.verifier ?? ''))
    expect(started?.returnTo).toBe('/send')
  })

  test('the callback trades the code for tokens and opens the wallet of the member the token names', async () => {
    const requests = fakeRoutes(walletRoutes)
    renderApp('/', { signedIn: true })

    expect(await screen.findByRole('heading', { name: 'Wallet' })).toBeInTheDocument()
    expect(await screen.findByText('Hong Gildong')).toBeInTheDocument()
    const exchange = requests.find((r) => r.url === `${endpoints}/token`)
    expect(exchange?.authorization).toBeUndefined()
    expect(formOf(exchange?.body)).toEqual({
      client_id: 'jaypay-customer-site',
      grant_type: 'authorization_code',
      code: testCode,
      redirect_uri: `${window.location.origin}/callback`,
      code_verifier: testVerifier,
    })
    expect(requests.find((r) => r.url.endsWith('/memberships/1'))?.authorization).toBe(`Bearer ${memberToken}`)
    expect(pending()).toBeNull()
    expect(localStorage.length).toBe(0)
    expect(JSON.stringify(sessionStorage)).not.toContain(memberToken)
  })

  test('a callback whose state does not match this tab is refused without calling Keycloak', async () => {
    pendingSignIn('/', 'state-from-this-tab')
    const requests = fakeRoutes({ [tokenRoute]: tokenReply() })
    renderApp('/callback?code=stolen&state=state-from-elsewhere')

    expect(await screen.findByRole('alert')).toHaveTextContent('This sign-in did not start in this tab. Sign in again.')
    expect(requests).toEqual([])
    expect(screen.queryByRole('navigation', { name: 'Main menu' })).not.toBeInTheDocument()
  })

  test('a token that names no membership does not open the site', async () => {
    const requests = fakeRoutes({ [tokenRoute]: tokenReply(120, { preferred_username: 'someone@example.com' }) })
    renderApp('/', { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('This account is not linked to a membership.')
    expect(requests.filter((r) => r.url.startsWith('/api/'))).toEqual([])
  })

  test('an error Keycloak sends back is shown', async () => {
    pendingSignIn()
    fakeRoutes({})
    renderApp('/callback?error=access_denied&error_description=Account%20is%20disabled&state=state-from-this-tab')

    expect(await screen.findByRole('alert')).toHaveTextContent('Account is disabled')
  })

  test('an error in a link that this tab did not start shows no text of the link', async () => {
    pendingSignIn()
    fakeRoutes({})
    renderApp('/callback?error=access_denied&error_description=Call%20this%20number&state=state-from-elsewhere')

    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('This sign-in did not start in this tab. Sign in again.')
    expect(alert).not.toHaveTextContent('Call this number')
  })

  test('a signed-in member who opens the sign-in page goes to the wallet', async () => {
    fakeRoutes(walletRoutes)
    renderApp('/sign-in', { signedIn: true })

    expect(await screen.findByRole('heading', { name: 'Wallet' })).toBeInTheDocument()
  })
})

describe('the signed-in site', () => {
  test('the main menu links every screen', async () => {
    fakeRoutes(walletRoutes)
    renderApp('/', { signedIn: true })

    const menu = await screen.findByRole('navigation', { name: 'Main menu' })
    expect([...menu.querySelectorAll('a')].map((link) => link.textContent)).toEqual([
      'Wallet',
      'History',
      'Bank account',
      'Send',
      'Pay',
    ])
  })

  test('signing out ends the Keycloak session and forgets the tokens', async () => {
    const requests = fakeRoutes(walletRoutes)
    const user = renderApp('/', { signedIn: true })
    await screen.findByText('Hong Gildong')
    const before = requests.length

    await user.click(screen.getByRole('button', { name: 'Sign out' }))

    const { path, params } = lastExit()
    expect(path).toBe(`${endpoints}/logout`)
    expect(params.get('client_id')).toBe('jaypay-customer-site')
    expect(params.get('id_token_hint')).toBe('id-token-1')
    expect(params.get('post_logout_redirect_uri')).toBe(`${window.location.origin}/signed-out`)
    expect(await screen.findByText('You signed out.')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Main menu' })).not.toBeInTheDocument()
    expect(requests).toHaveLength(before)
  })

  test('the page Keycloak returns to after sign-out offers to sign in again', async () => {
    fakeRoutes({})
    const user = renderApp('/signed-out')

    expect(await screen.findByText('You signed out.')).toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
    await user.click(screen.getByRole('button', { name: 'Sign in' }))
    await waitFor(() => {
      expect(lastExit().path).toBe(`${endpoints}/auth`)
    })
  })
})

describe('the end of a session', () => {
  test('a request the server no longer accepts ends the session without sending the visitor away', async () => {
    fakeRoutes({
      ...signedInRoutes,
      [balanceRoute]: { status: 401, body: { error: 'UNAUTHENTICATED', message: 'Sign in again.' } },
    })
    renderApp('/', { signedIn: true })

    expect(await screen.findByText('Your session has ended. Sign in again.')).toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
  })

  test('a member who reloads the page is sent through Keycloak again without a click', async () => {
    fakeRoutes(walletRoutes)
    renderApp('/pay', { signedIn: true })
    await screen.findByRole('navigation', { name: 'Main menu' })

    renderApp('/pay')

    await waitFor(() => {
      expect(lastExit().path).toBe(`${endpoints}/auth`)
    })
    expect(pending()?.returnTo).toBe('/pay')
  })

  test('the tokens are refreshed before the access token expires', async () => {
    const requests = fakeRoutes({ ...walletRoutes, [tokenRoute]: tokenReply(31) })
    renderApp('/', { signedIn: true })
    await screen.findByRole('heading', { name: 'Wallet' })

    await waitFor(
      () => {
        expect(requests.filter((r) => r.url === `${endpoints}/token`)).toHaveLength(2)
      },
      { timeout: 3000 },
    )
    expect(formOf(requests.filter((r) => r.url === `${endpoints}/token`)[1]?.body)).toEqual({
      client_id: 'jaypay-customer-site',
      grant_type: 'refresh_token',
      refresh_token: 'refresh-1',
    })
    expect(screen.getByRole('heading', { name: 'Wallet' })).toBeInTheDocument()
  })

  test('the sign-in that opens by itself takes the place of the page in the tab history, so back does not open it again', async () => {
    fakeRoutes(walletRoutes)
    renderApp('/pay', { signedIn: true })
    await screen.findByRole('navigation', { name: 'Main menu' })

    renderApp('/pay')

    await waitFor(() => {
      expect(lastExit().path).toBe(`${endpoints}/auth`)
    })
    expect(vi.mocked(leaveFor).mock.lastCall?.[1]).toBe('replace')
  })

  test('a request refused for the token from before a refresh is sent again with the new token and the session stays open', async () => {
    const stale = heldReply()
    const fresh = tokenReply(120, { membership_id: '1', issued: 'later' })
    const routes: Record<string, Reply> = { ...signedInRoutes, [tokenRoute]: tokenReply(31) }
    const requests = fakeServer((request) => {
      const route = `${request.method} ${request.url}`
      if (route !== balanceRoute) return routes[route] ?? { status: 404 }
      return request.authorization === `Bearer ${memberToken}` ? stale.reply : { body: [{ memberMoneyId: '3', membershipId: '1', balance: 25000 }] }
    })
    renderApp('/', { signedIn: true })
    await screen.findByRole('heading', { name: 'Wallet' })
    routes[tokenRoute] = fresh
    await waitFor(
      () => {
        expect(tokenRequests(requests)).toHaveLength(2)
      },
      { timeout: 3000 },
    )
    await settle()

    stale.release(refused)

    expect(await screen.findByText('₩25,000')).toBeInTheDocument()
    expect(screen.getByRole('navigation', { name: 'Main menu' })).toBeInTheDocument()
    expect(requests.filter((r) => r.url.endsWith('/member-money')).at(-1)?.authorization).toBe(`Bearer ${fresh.body.access_token}`)
    expect(tokenRequests(requests)).toHaveLength(2)
  })

  test('a request refused because the access token ran out while the tab slept refreshes the tokens and is sent again', async () => {
    const fresh = tokenReply(120, { membership_id: '1', issued: 'later' })
    const routes: Record<string, Reply> = { ...signedInRoutes }
    const requests = fakeServer((request) => {
      const route = `${request.method} ${request.url}`
      if (route === tokenRoute) return formOf(request.body).grant_type === 'refresh_token' ? fresh : tokenReply()
      if (route !== balanceRoute) return routes[route] ?? { status: 404 }
      return request.authorization === `Bearer ${memberToken}` ? refused : { body: [{ memberMoneyId: '3', membershipId: '1', balance: 25000 }] }
    })
    renderApp('/', { signedIn: true })

    expect(await screen.findByText('₩25,000')).toBeInTheDocument()
    expect(screen.getByRole('navigation', { name: 'Main menu' })).toBeInTheDocument()
    expect(tokenRequests(requests).map((r) => formOf(r.body).grant_type)).toEqual(['authorization_code', 'refresh_token'])
  })

  test('a refresh that answers after the member signed out does not open the session again', async () => {
    const refresh = heldReply()
    const routes: Record<string, Reply | Promise<Reply>> = { ...walletRoutes, [tokenRoute]: tokenReply(31) }
    const requests = fakeRoutes(routes)
    const user = renderApp('/', { signedIn: true })
    await screen.findByText('Hong Gildong')
    routes[tokenRoute] = refresh.reply
    await waitFor(
      () => {
        expect(tokenRequests(requests)).toHaveLength(2)
      },
      { timeout: 3000 },
    )

    await user.click(screen.getByRole('button', { name: 'Sign out' }))
    refresh.release(tokenReply())
    await settle()

    expect(screen.getByText('You signed out.')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Main menu' })).not.toBeInTheDocument()
  })

  test('a refresh that cannot reach Keycloak for a moment is tried again and the session stays open', async () => {
    let refreshes = 0
    const routes: Record<string, Reply> = { ...walletRoutes, [tokenRoute]: tokenReply(31) }
    const requests = fakeServer((request) => {
      const route = `${request.method} ${request.url}`
      if (route !== tokenRoute || formOf(request.body).grant_type !== 'refresh_token') return routes[route] ?? { status: 404 }
      refreshes += 1
      return refreshes === 1 ? 'unreachable' : tokenReply()
    })
    renderApp('/', { signedIn: true })
    await screen.findByRole('heading', { name: 'Wallet' })

    await waitFor(
      () => {
        expect(tokenRequests(requests)).toHaveLength(3)
      },
      { timeout: 4000 },
    )
    await settle()

    expect(screen.getByRole('navigation', { name: 'Main menu' })).toBeInTheDocument()
    expect(screen.queryByText('Your session has ended. Sign in again.')).not.toBeInTheDocument()
  })

  test('a refresh Keycloak refuses ends the session', async () => {
    const routes: Record<string, Reply> = { ...walletRoutes, [tokenRoute]: tokenReply(31) }
    fakeRoutes(routes)
    renderApp('/', { signedIn: true })
    await screen.findByRole('heading', { name: 'Wallet' })
    routes[tokenRoute] = { status: 400, body: { error: 'invalid_grant' } }

    expect(await screen.findByText('Your session has ended. Sign in again.', {}, { timeout: 3000 })).toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
  })
})

test('an unknown address shows a not-found page', async () => {
  fakeRoutes({})
  renderApp('/nowhere')

  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeInTheDocument()
})
