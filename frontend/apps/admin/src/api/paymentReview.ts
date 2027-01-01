import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const paymentReviewSchema = z.object({
  paymentId: z.number(),
  publicId: z.string().nullish(),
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

const paidDespiteCloseSchema = z.object({
  paymentId: z.number(),
  publicId: z.string().nullish(),
  requestId: z.string(),
  requestMembershipId: z.string(),
  franchiseId: z.string(),
  amount: z.number(),
  state: z.string(),
  closeRequestedAt: z.string(),
  paidAt: z.string(),
  refundedAmount: z.number(),
  refundOpen: z.boolean(),
  closedBy: z.string().nullable(),
  closeReason: z.string().nullable(),
  closeReference: z.string().nullable(),
})

const paidDespiteCloseQueueSchema = z.object({
  payments: z.array(paidDespiteCloseSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

const retriedSchema = z.object({ paymentId: z.number(), paymentStatus: z.string() })

const closedSchema = z.object({
  paymentId: z.number(),
  paymentStatus: z.string(),
  debit: z.enum(['VOIDED', 'FAILED', 'APPLIED']),
})

export type PaymentReview = z.output<typeof paymentReviewSchema>
export type PaidDespiteClose = z.output<typeof paidDespiteCloseSchema>
export type PaymentRetry = { paymentId: number; reasonCode: ReasonCode; reason: string; reference: string }

const paymentReviewQueueSchema = z.object({
  reviews: z.array(paymentReviewSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findPaymentReviews(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('payment', `/payment/reviews?size=50${from}`, paymentReviewQueueSchema)
}

export function retryPaymentReview({ paymentId, reasonCode, reason, reference }: PaymentRetry) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/payment/reviews/${String(paymentId)}/retry`, retriedSchema, postJson(body))
}

export function closePaymentReview({ paymentId, reasonCode, reason, reference }: PaymentRetry) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/payment/reviews/${String(paymentId)}/close`, closedSchema, postJson(body))
}

export function findPaidDespiteClose(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('payment', `/payment/reviews/paid-despite-close?size=50${from}`, paidDespiteCloseQueueSchema)
}

export function acknowledgePaidDespiteClose({ paymentId, reasonCode, reason, reference }: PaymentRetry) {
  return call(
    'payment',
    `/payment/reviews/${String(paymentId)}/acknowledge-paid-despite-close`,
    retriedSchema,
    postJson({ reasonCode, reason, reference }),
  )
}
