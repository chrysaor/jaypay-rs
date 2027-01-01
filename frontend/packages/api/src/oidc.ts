import { z } from 'zod'

export type Tokens = { accessToken: string; refreshToken: string; idToken: string; expiresAt: number }

export type Departure = 'push' | 'replace'

type Client = {
  realm: string
  clientId: string
  pendingKey: string
  leave: (url: string, departure: Departure) => void
  callbackPath?: string
  authParams?: Record<string, string>
  origin?: string
}

const pendingSchema = z.object({ state: z.string(), verifier: z.string(), returnTo: z.string() })

const refreshRetryDelays = [1_000, 2_000, 4_000]

const tokenSchema = z.object({
  access_token: z.string(),
  refresh_token: z.string(),
  id_token: z.string(),
  expires_in: z.number(),
})

function base64url(bytes: Uint8Array) {
  return btoa(String.fromCharCode(...bytes))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replace(/=+$/, '')
}

function randomValue() {
  return base64url(crypto.getRandomValues(new Uint8Array(32)))
}

async function challengeOf(verifier: string) {
  return base64url(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier))))
}

export function claimsOf<S extends z.ZodType>(token: string, schema: S): z.output<S> {
  const payload = token.split('.')[1] ?? ''
  const bytes = Uint8Array.from(atob(payload.replaceAll('-', '+').replaceAll('_', '/')), (character) =>
    character.charCodeAt(0),
  )
  return schema.parse(JSON.parse(new TextDecoder().decode(bytes)))
}

export function oidcClient({ realm, clientId, pendingKey, leave, callbackPath = '/callback', authParams = {}, origin = '' }: Client) {
  const endpoints = `${origin}/realms/${realm}/protocol/openid-connect`

  function callbackUrl() {
    return `${window.location.origin}${callbackPath}`
  }

  function takePending() {
    const stored = sessionStorage.getItem(pendingKey)
    sessionStorage.removeItem(pendingKey)
    try {
      const parsed = pendingSchema.safeParse(JSON.parse(stored ?? 'null'))
      return parsed.success ? parsed.data : null
    } catch {
      return null
    }
  }

  async function post(grant: Record<string, string>, retryDelays: readonly number[]): Promise<Response> {
    const [delay, ...later] = retryDelays
    try {
      const response = await fetch(`${endpoints}/token`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
        body: new URLSearchParams({ client_id: clientId, ...grant }),
      })
      if (response.status < 500 || delay === undefined) return response
    } catch {
      if (delay === undefined) throw new Error('Could not reach the sign-in server.')
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    return post(grant, later)
  }

  async function requestTokens(grant: Record<string, string>, retryDelays: readonly number[] = []): Promise<Tokens> {
    const response = await post(grant, retryDelays)
    if (!response.ok) throw new Error('The sign-in server refused the request. Sign in again.')
    const parsed = tokenSchema.safeParse(await response.json())
    if (!parsed.success) throw new Error('The sign-in server answered in an unexpected format.')
    return {
      accessToken: parsed.data.access_token,
      refreshToken: parsed.data.refresh_token,
      idToken: parsed.data.id_token,
      expiresAt: Date.now() + parsed.data.expires_in * 1000,
    }
  }

  async function beginSignIn(returnTo: string, departure: Departure = 'push', asked: Record<string, string> = {}) {
    const state = randomValue()
    const verifier = randomValue()
    const challenge = await challengeOf(verifier)
    sessionStorage.setItem(pendingKey, JSON.stringify({ state, verifier, returnTo }))
    const query = new URLSearchParams({
      ...authParams,
      ...asked,
      client_id: clientId,
      response_type: 'code',
      scope: 'openid',
      redirect_uri: callbackUrl(),
      state,
      code_challenge: challenge,
      code_challenge_method: 'S256',
    })
    leave(`${endpoints}/auth?${query.toString()}`, departure)
  }

  async function finishSignIn(search: string) {
    const params = new URLSearchParams(search)
    const pending = takePending()
    const code = params.get('code')
    if (!pending || params.get('state') !== pending.state) {
      throw new Error('This sign-in did not start in this tab. Sign in again.')
    }
    if (params.has('error')) throw new Error(params.get('error_description') ?? 'The sign-in server refused the sign-in.')
    if (!code) throw new Error('This sign-in did not start in this tab. Sign in again.')
    const tokens = await requestTokens({
      grant_type: 'authorization_code',
      code,
      redirect_uri: callbackUrl(),
      code_verifier: pending.verifier,
    })
    return { tokens, returnTo: pending.returnTo }
  }

  function refreshTokens(tokens: Tokens) {
    return requestTokens({ grant_type: 'refresh_token', refresh_token: tokens.refreshToken }, refreshRetryDelays)
  }

  function endSession(tokens: Tokens) {
    const query = new URLSearchParams({
      client_id: clientId,
      id_token_hint: tokens.idToken,
      post_logout_redirect_uri: `${window.location.origin}/signed-out`,
    })
    leave(`${endpoints}/logout?${query.toString()}`, 'push')
  }

  return { beginSignIn, finishSignIn, refreshTokens, endSession }
}
