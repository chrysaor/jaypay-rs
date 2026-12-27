import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { membershipSchema, type Membership } from '@jaypay/api/membership'
import { z } from 'zod'
import { pageSize } from '@jaypay/ui/pages'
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
export type MembershipEdit = Omit<Membership, 'valid'> & { reasonCode: ReasonCode; reason: string; reference: string }

function membershipPath(membershipId: string) {
  return `/memberships/${encodeURIComponent(membershipId)}`
}

export function modifyMembership({ reference, ...edit }: MembershipEdit) {
  return call('membership', membershipPath(edit.membershipId), membershipSchema, {
    ...postJson(reference === '' ? edit : { ...edit, reference }),
    method: 'PUT',
  })
}

export function findMembershipChanges(membershipId: string, before: number | null) {
  return call('membership', `${membershipPath(membershipId)}/changes${beforeOf(before)}`, membershipChangesSchema)
}

const pendingAccountSchema = z.object({
  membershipId: z.string(),
  name: z.string().nullable(),
  pendingSince: z.string(),
  checks: z.number(),
  givenUp: z.boolean(),
})

const accountCheckedSchema = z.object({
  membershipId: z.string(),
  outcome: z.enum(['ACCOUNT_CREATED', 'SIGN_UP_UNDONE']),
})

export type PendingAccount = z.output<typeof pendingAccountSchema>
export type PendingAccountCheck = { membershipId: string; reasonCode: ReasonCode; reason: string; reference: string }

const pendingQueueSchema = z.object({
  pendingAccounts: z.array(pendingAccountSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findPendingAccounts(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('membership', `/memberships/pending-accounts?size=50${from}`, pendingQueueSchema)
}

export function checkPendingAccountAgain({ membershipId, reasonCode, reason, reference }: PendingAccountCheck) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call(
    'membership',
    `/memberships/pending-accounts/${encodeURIComponent(membershipId)}/check-again`,
    accountCheckedSchema,
    postJson(body),
  )
}
