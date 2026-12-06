import { claimsOf, oidcClient, type Tokens } from '@jaypay/api/oidc'
import { z } from 'zod'
import { leaveFor } from './leave'
import { groups, settlementRoles, type Group, type SettlementRole } from './roles'

export type { Tokens }

export type Staff = { username: string; role: SettlementRole | null; groups: Group[] }

export const accountConsole = '/realms/staff/account'

const claimsSchema = z.object({
  preferred_username: z.string(),
  realm_access: z.object({ roles: z.array(z.string()) }).optional(),
  groups: z.array(z.string()).optional(),
})

const keycloak = oidcClient({
  realm: 'staff',
  clientId: 'jaypay-settlement-site',
  pendingKey: 'jaypay.settlement.sign-in',
  leave: (url, departure) => {
    leaveFor(url, departure)
  },
})

export const { beginSignIn, finishSignIn, refreshTokens, endSession: endKeycloakSession } = keycloak

export function staffOf(tokens: Tokens): Staff {
  const claims = claimsOf(tokens.accessToken, claimsSchema)
  const held = claims.realm_access?.roles ?? []
  const role = [...settlementRoles].reverse().find((name) => held.includes(name)) ?? null
  const inGroups = groups.filter((group) => (claims.groups ?? []).some((name) => name.replace(/^\//, '') === group))
  return { username: claims.preferred_username, role, groups: inGroups }
}
