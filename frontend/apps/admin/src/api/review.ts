import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'

const reviewSchema = z.object({
  requestId: z.string(),
  membershipId: z.string(),
  amount: z.number(),
  state: z.string(),
  reviewNeededAt: z.string(),
  ageSeconds: z.number(),
  attempts: z.number(),
  lastError: z.string().nullable(),
})

const actedSchema = z.object({ requestId: z.string(), outcome: z.string() })

export type Review = z.output<typeof reviewSchema>
export type ReviewAction = { requestId: string; reason: string; action: 'ask-again' | 'REFUNDED' | 'CHARGED' }

export function findReviews() {
  return call('money', '/money/reviews', z.array(reviewSchema))
}

export function actOnReview({ requestId, reason, action }: ReviewAction) {
  const path = `/money/reviews/${encodeURIComponent(requestId)}`
  return action === 'ask-again'
    ? call('money', `${path}/ask-again`, actedSchema, postJson({ reason }))
    : call('money', `${path}/resolve`, actedSchema, postJson({ outcome: action, reason }))
}
