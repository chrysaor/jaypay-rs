import { call, parse, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const publicMembershipSchema = z.object({
  membershipId: z.string(),
  name: z.string().nullish(),
  corp: z.boolean(),
})

export type PublicMembership = z.output<typeof publicMembershipSchema>

export function findMerchants() {
  return call('membership', '/memberships/merchants', z.array(publicMembershipSchema))
}

export async function findMemberName(membershipId: string) {
  try {
    return parse(await request('membership', `/memberships/${encodeURIComponent(membershipId)}/name`), publicMembershipSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}
