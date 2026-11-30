import { claimsOf, oidcClient, type Tokens } from '@jaypay/api/oidc'
import { z } from 'zod'
import { leaveFor } from './leave'

export type { Tokens }

const claimsSchema = z.object({ membership_id: z.string() })

const keycloak = oidcClient({
  realm: 'customer',
  clientId: 'jaypay-customer-site',
  pendingKey: 'jaypay.web.sign-in',
  leave: (url, departure) => {
    leaveFor(url, departure)
  },
})

export const { beginSignIn, finishSignIn, refreshTokens, endSession: endKeycloakSession } = keycloak

export function membershipIdOf(tokens: Tokens) {
  const claims = claimsSchema.safeParse(claimsOf(tokens.accessToken, z.unknown()))
  if (!claims.success) throw new Error('This account is not linked to a membership.')
  return claims.data.membership_id
}
