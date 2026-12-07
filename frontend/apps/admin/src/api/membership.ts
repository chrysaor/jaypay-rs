import { call, postJson } from '@jaypay/api/client'
import { membershipSchema, type Membership } from '@jaypay/api/membership'
import { z } from 'zod'
import { pageSize } from '../pages'
import type { ReasonCode } from './remittanceReview'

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

const membershipChangesSchema = z.object({
  changes: z.array(
    z.object({
      changeId: z.number(),
      field: z.string(),
      valueBefore: z.string().nullable(),
      valueAfter: z.string().nullable(),
      changedBy: z.string(),
      staff: z.string().nullable(),
      reasonCode: z.string().nullable(),
      reason: z.string().nullable(),
      reference: z.string().nullable(),
      service: z.string().nullable(),
      changedAt: z.string(),
    }),
  ),
  nextBefore: z.number().nullable(),
})

export type MembershipChange = z.output<typeof membershipChangesSchema>['changes'][number]
export type MembershipEdit = Membership & { reasonCode: ReasonCode; reason: string; reference: string }

function membershipPath(membershipId: string) {
  return `/memberships/${encodeURIComponent(membershipId)}`
}

export function modifyMembership({ reference, ...edit }: MembershipEdit) {
  return call('membership', membershipPath(edit.membershipId), membershipSchema, {
    ...postJson(reference === '' ? edit : { ...edit, reference }),
    method: 'PUT',
  })
}

export function findMembershipChanges(membershipId: string) {
  return call('membership', `${membershipPath(membershipId)}/changes`, membershipChangesSchema)
}
