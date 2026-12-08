import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const paymentReviewSchema = z.object({
  paymentId: z.number(),
  requestId: z.string(),
  requestMembershipId: z.string(),
  franchiseId: z.string(),
  amount: z.number(),
  state: z.string(),
  requestedAt: z.string(),
  ageSeconds: z.number(),
  attempts: z.number(),
  lastError: z.string(),
})

const retriedSchema = z.object({ paymentId: z.number(), paymentStatus: z.string() })

const closedSchema = z.object({
  paymentId: z.number(),
  paymentStatus: z.string(),
  debit: z.enum(['VOIDED', 'FAILED', 'APPLIED']),
})

export type PaymentReview = z.output<typeof paymentReviewSchema>
export type PaymentRetry = { paymentId: number; reasonCode: ReasonCode; reason: string; reference: string }

export function findPaymentReviews() {
  return call('payment', '/payment/reviews', z.array(paymentReviewSchema))
}

export function retryPaymentReview({ paymentId, reasonCode, reason, reference }: PaymentRetry) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/payment/reviews/${String(paymentId)}/retry`, retriedSchema, postJson(body))
}

export function closePaymentReview({ paymentId, reasonCode, reason, reference }: PaymentRetry) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/payment/reviews/${String(paymentId)}/close`, closedSchema, postJson(body))
}
