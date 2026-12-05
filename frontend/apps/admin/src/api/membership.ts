import { call, postJson } from '@jaypay/api/client'
import { membershipSchema, type Membership } from '@jaypay/api/membership'
import { z } from 'zod'
import { pageSize } from '../pages'

const memberListSchema = z.object({
  members: z.array(z.object({ membershipId: z.string(), name: z.string().nullish(), corp: z.boolean(), valid: z.boolean() })),
  page: z.number(),
  size: z.number(),
  total: z.number(),
})

export type MemberList = z.output<typeof memberListSchema>

export function findMemberships(search: string, page: number) {
  const query = new URLSearchParams({ ...(search ? { search } : {}), page: String(page), size: String(pageSize) })
  return call('membership', `/memberships?${query.toString()}`, memberListSchema)
}

export function modifyMembership(membership: Membership) {
  return call('membership', `/memberships/${encodeURIComponent(membership.membershipId)}`, membershipSchema, {
    ...postJson(membership),
    method: 'PUT',
  })
}
