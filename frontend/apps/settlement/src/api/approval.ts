import { call, postJson } from '@jaypay/api/client'
import { pageQuery } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { Evidence } from './payout'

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
  decisions: z.array(decisionSchema),
})

export const neededLabels = {
  ALONE: 'One person',
  SECOND_PERSON: 'A second settlement manager',
  SECOND_PERSON_AND_ADMIN: 'A second settlement manager and one who approves as admin',
}

export const approvalDecisions = ['approve', 'approve-as-admin', 'refuse', 'cancel'] as const

export type Approval = z.output<typeof approvalSchema>
export type ApprovalDecision = (typeof approvalDecisions)[number]
export type DecideApproval = Evidence & { approvalId: number; decision: ApprovalDecision }

export function isApproval(answer: object): answer is Approval {
  return 'approvalId' in answer
}

export function waitingFor(approval: Approval) {
  return `The action waits for approval ${String(approval.approvalId)}: ${neededLabels[approval.needed]} must approve it before it runs.`
}

export const approvalPageSchema = z.object({ approvals: z.array(approvalSchema), nextBefore: z.number().nullable() })

export function findApprovals(before: number | null) {
  return call('payment', `/settlement/approvals${pageQuery(before)}`, approvalPageSchema)
}

export function decideApproval({ approvalId, decision, reasonCode, reason, reference }: DecideApproval) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/settlement/approvals/${String(approvalId)}/${decision}`, approvalSchema, postJson(body))
}
