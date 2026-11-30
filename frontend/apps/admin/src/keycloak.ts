import { claimsOf, oidcClient, type Tokens } from '@jaypay/api/oidc'
import { z } from 'zod'
import { leaveFor } from './leave'
import type { Role } from './permissions'

export type { Tokens }

export type Staff = { username: string; role: Role | null }

export const accountConsole = '/realms/staff/account'

const claimsSchema = z.object({
  preferred_username: z.string(),
  realm_access: z.object({ roles: z.array(z.string()) }).optional(),
})

const realmRoles: [string, Role][] = [
  ['admin', 'ADMIN'],
  ['operator', 'OPERATOR'],
  ['viewer', 'VIEWER'],
]

const keycloak = oidcClient({
  realm: 'staff',
  clientId: 'jaypay-admin-console',
  pendingKey: 'jaypay.admin.sign-in',
  leave: (url, departure) => {
    leaveFor(url, departure)
  },
})

export const { beginSignIn, finishSignIn, refreshTokens, endSession: endKeycloakSession } = keycloak

export function staffOf(tokens: Tokens): Staff {
  const claims = claimsOf(tokens.accessToken, claimsSchema)
  const held = claims.realm_access?.roles ?? []
  const role = realmRoles.find(([name]) => held.includes(name))?.[1] ?? null
  return { username: claims.preferred_username, role }
}
