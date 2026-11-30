import { claimsOf, type Tokens } from '@jaypay/api/oidc'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { z } from 'zod'
import type { SignIn } from './keycloak'

export type Visit = { signIn: SignIn; tokens: Tokens; claims: Record<string, unknown> }

const visitKey = ['visit']

export function useVisit() {
  return useQuery<Visit | null>({
    queryKey: visitKey,
    queryFn: () => null,
    initialData: null,
    staleTime: Infinity,
  }).data
}

export function useFinishSignIn(signIn: SignIn, search: string) {
  const queryClient = useQueryClient()
  return useQuery({
    queryKey: ['sign-in', signIn.method, search],
    queryFn: async () => {
      const { tokens } = await signIn.finishSignIn(search)
      const visit: Visit = { signIn, tokens, claims: claimsOf(tokens.idToken, z.record(z.string(), z.unknown())) }
      queryClient.setQueryData(visitKey, visit)
      return visit
    },
    retry: false,
    staleTime: Infinity,
  })
}

export function useSignOut({ signIn, tokens }: Visit) {
  const queryClient = useQueryClient()
  return () => {
    queryClient.setQueryData(visitKey, null)
    signIn.endSession(tokens)
  }
}
