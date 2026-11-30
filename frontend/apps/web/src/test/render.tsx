import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter } from 'react-router'
import { App } from '../App'

export const member = {
  membershipId: '1',
  name: 'Hong Gildong',
  email: 'hong@example.com',
  address: 'Seoul',
  valid: true,
  corp: false,
  refreshToken: 'refresh-1',
}

export const pendingKey = 'jaypay.web.sign-in'
export const tokenRoute = 'POST /realms/customer/protocol/openid-connect/token'
export const testState = 'state-from-this-tab'
export const testVerifier = 'verifier-from-this-tab'
export const testCode = 'code-from-keycloak'

function base64url(value: unknown) {
  return btoa(JSON.stringify(value)).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

export function accessToken(claims: object = { membership_id: '1' }) {
  return [base64url({ alg: 'RS256' }), base64url(claims), 'signature'].join('.')
}

export const memberToken = accessToken()

export function tokenReply(expiresIn = 120, claims?: object) {
  return {
    body: {
      access_token: accessToken(claims),
      refresh_token: 'refresh-1',
      id_token: 'id-token-1',
      expires_in: expiresIn,
      token_type: 'Bearer',
    },
  }
}

export const signedInRoutes = {
  [tokenRoute]: tokenReply(),
  'GET /api/membership/memberships/1': { body: member },
}

export function pendingSignIn(returnTo = '/', state = testState) {
  sessionStorage.setItem(pendingKey, JSON.stringify({ state, verifier: testVerifier, returnTo }))
}

export function renderApp(path: string, { signedIn = false } = {}) {
  if (signedIn) pendingSignIn(path)
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const user = userEvent.setup()
  render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[signedIn ? `/callback?code=${testCode}&state=${testState}` : path]}>
        <App />
      </MemoryRouter>
    </QueryClientProvider>,
  )
  return user
}

export async function region(name: string) {
  return within(await screen.findByRole('region', { name }))
}
