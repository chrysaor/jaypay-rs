import { call, postJson } from '@jaypay/api/client'
import { pageQuery } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const decisionSchema = z.object({
  decision: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string().nullable(),
  reason: z.string().nullable(),
  reference: z.string().nullable(),
  decidedAt: z.string(),
})

export const approvalSchema = z.object({
  approvalId: z.number(),
  action: z.string(),
  subject: z.string(),
  amount: z.number(),
  needed: z.enum(['ALONE', 'SECOND_PERSON', 'SECOND_PERSON_AND_ADMIN']),
  why: z.string(),
  requestedBy: z.string(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string(),
  status: z.string(),
  outcome: z.string().nullable(),
  requestedAt: z.string(),
  detail: z.object({ outcome: z.string().optional(), throughHold: z.number().optional(), batchId: z.string().optional(), closesAs: z.string().nullish() }).nullish(),
  decisions: z.array(decisionSchema),
})

export const approvalPlaces = {
  money: {
    service: 'money',
    prefix: '/money',
    label: 'Wallets and the ledger',
  },
  remittance: {
    service: 'remittance',
    prefix: '/remittance',
    label: 'Remittances',
  },
  wallet: {
    service: 'wallet',
    prefix: '/wallet',
    label: 'Top-ups',
  },
} as const

export const neededLabels = {
  ALONE: 'One person',
  SECOND_PERSON: 'A second person',
  SECOND_PERSON_AND_ADMIN: 'A second person and an admin',
}

export type ApprovalPlace = keyof typeof approvalPlaces
export type Approval = z.output<typeof approvalSchema>
export type ApprovalDecision =
  'approve' | 'approve-as-admin' | 'refuse' | 'cancel'
export type DecideApproval = {
  place: ApprovalPlace
  approvalId: number
  decision: ApprovalDecision
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function isApproval(answer: object): answer is Approval {
  return 'approvalId' in answer
}

export function waitingFor(approval: Approval) {
  return `The action waits for approval ${String(approval.approvalId)}: ${neededLabels[approval.needed]} must approve it before it runs.`
}

export const approvalPageSchema = z.object({ approvals: z.array(approvalSchema), nextBefore: z.number().nullable() })

export function findApprovals(place: ApprovalPlace, before: number | null) {
  const { service, prefix } = approvalPlaces[place]
  return call(service, `${prefix}/approvals${pageQuery(before)}`, approvalPageSchema)
}

export function decideApproval({
  place,
  approvalId,
  decision,
  reasonCode,
  reason,
  reference,
}: DecideApproval) {
  const { service, prefix } = approvalPlaces[place]
  const body =
    reference === ''
      ? { reasonCode, reason }
      : { reasonCode, reason, reference }
  return call(
    service,
    `${prefix}/approvals/${String(approvalId)}/${decision}`,
    approvalSchema,
    postJson(body),
  )
}
