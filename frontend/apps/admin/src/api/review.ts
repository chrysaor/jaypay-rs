import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { approvalSchema } from './approval'
import type { ReasonCode } from './remittanceReview'

const reviewSchema = z.object({
  requestId: z.string(),
  membershipId: z.string(),
  amount: z.number(),
  state: z.string(),
  reviewNeededAt: z.string(),
  ageSeconds: z.number(),
  attempts: z.number(),
  lastError: z.string().nullable(),
  deadlineId: z.string().nullable(),
})

const actedSchema = z.union([z.object({ requestId: z.string(), outcome: z.string() }), approvalSchema])

export type Review = z.output<typeof reviewSchema>
export type ReviewAction = {
  requestId: string
  action: 'ask-again' | 'REFUNDED' | 'CHARGED'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function findReviews() {
  return call('money', '/money/reviews', z.array(reviewSchema))
}

export function actOnReview({ requestId, action, reasonCode, reason, reference }: ReviewAction) {
  const path = `/money/reviews/${encodeURIComponent(requestId)}`
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return action === 'ask-again'
    ? call('money', `${path}/ask-again`, actedSchema, postJson(evidence))
    : call('money', `${path}/resolve`, actedSchema, postJson({ outcome: action, ...evidence }))
}
