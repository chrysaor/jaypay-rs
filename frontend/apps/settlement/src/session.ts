import { authorize } from '@jaypay/api/client'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'
import { useOutletContext } from 'react-router'
import { endKeycloakSession, finishSignIn, refreshTokens, staffOf, type Tokens } from './keycloak'
import type { Group, SettlementRole } from './roles'

export type Session = { tokens: Tokens; staff: { username: string; role: SettlementRole; groups: Group[] } }

export type SessionState =
  | { status: 'signed-in'; session: Session }
  | { status: 'no-role'; tokens: Tokens; username: string; hasRole: boolean }
  | { status: 'signed-out'; notice: string | null }

const sessionKey = ['staff-session']
const endedNotice = 'Your session has ended. Sign in again.'
const signedOutNotice = 'You signed out.'
const refreshAhead = 30_000

function open(queryClient: QueryClient, tokens: Tokens): SessionState {
  const { username, role, groups } = staffOf(tokens)
  if (!role || groups.length === 0) {
    authorize(null)
    return { status: 'no-role', tokens, username, hasRole: role !== null }
  }
  authorize({
    token: tokens.accessToken,
    refresh: () => renew(queryClient, tokens),
    end: () => {
      if (current(queryClient)) end(queryClient, endedNotice)
    },
  })
  return { status: 'signed-in', session: { tokens, staff: { username, role, groups } } }
}

function end(queryClient: QueryClient, notice: string | null) {
  authorize(null)
  queryClient.removeQueries({ predicate: (query) => query.queryKey[0] !== sessionKey[0] })
  const signedOut: SessionState = { status: 'signed-out', notice }
  queryClient.setQueryData(sessionKey, signedOut)
}

function current(queryClient: QueryClient) {
  const state = queryClient.getQueryData<SessionState>(sessionKey)
  return state?.status === 'signed-in' ? state.session : null
}

const renewals = new WeakMap<Tokens, Promise<string | null>>()

function renew(queryClient: QueryClient, tokens: Tokens) {
  const session = current(queryClient)
  if (session?.tokens !== tokens) return Promise.resolve(session?.tokens.accessToken ?? null)
  const running = renewals.get(tokens)
  if (running) return running
  const renewal = refreshTokens(tokens).then(
    (fresh) => {
      if (current(queryClient)?.tokens === tokens) queryClient.setQueryData(sessionKey, open(queryClient, fresh))
      return current(queryClient)?.tokens.accessToken ?? null
    },
    () => {
      if (current(queryClient)?.tokens === tokens) end(queryClient, endedNotice)
      return null
    },
  )
  renewals.set(tokens, renewal)
  return renewal
}

export function useSession() {
  return useQuery<SessionState>({
    queryKey: sessionKey,
    queryFn: () => ({ status: 'signed-out', notice: null }),
    initialData: { status: 'signed-out', notice: null },
    staleTime: Infinity,
    meta: { local: true },
  }).data
}

export function useFinishSignIn(search: string) {
  const queryClient = useQueryClient()
  return useQuery({
    queryKey: ['sign-in', search],
    queryFn: async () => {
      const { tokens, returnTo } = await finishSignIn(search)
      queryClient.setQueryData(sessionKey, open(queryClient, tokens))
      return returnTo
    },
    retry: false,
    staleTime: Infinity,
    meta: { local: true },
  })
}

export function useSignOut(tokens: Tokens) {
  const queryClient = useQueryClient()
  return () => {
    end(queryClient, signedOutNotice)
    endKeycloakSession(tokens)
  }
}

export function useKeepFresh(tokens: Tokens) {
  const queryClient = useQueryClient()
  useEffect(() => {
    const timer = setTimeout(
      () => {
        void renew(queryClient, tokens)
      },
      Math.max(0, tokens.expiresAt - Date.now() - refreshAhead),
    )
    return () => {
      clearTimeout(timer)
    }
  }, [queryClient, tokens])
}

export function useStaff() {
  return useOutletContext<Session>()
}
