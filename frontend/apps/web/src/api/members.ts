import { call, parse, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const publicMembershipSchema = z.object({
  membershipId: z.string(),
  name: z.string().nullish(),
  corp: z.boolean(),
})

export type PublicMembership = z.output<typeof publicMembershipSchema>

const merchantListSchema = z.object({ merchants: z.array(publicMembershipSchema), nextBefore: z.number().nullable() })

export const MERCHANTS_SHOWN = 50

export function findMerchants(name: string) {
  const named = name.trim() === '' ? '' : `name=${encodeURIComponent(name.trim())}&`
  return call('membership', `/memberships/merchants?${named}size=${String(MERCHANTS_SHOWN)}`, merchantListSchema)
}

export function findMerchantsWith(ids: readonly string[]) {
  return call('membership', `/memberships/merchants?ids=${ids.map(encodeURIComponent).join(',')}`, merchantListSchema)
}

export async function findMemberName(membershipId: string) {
  try {
    return parse(await request('membership', `/memberships/${encodeURIComponent(membershipId)}/name`), publicMembershipSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}
