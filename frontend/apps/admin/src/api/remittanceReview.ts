import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { approvalSchema } from './approval'

const remittanceReviewSchema = z.object({
  remittanceId: z.string(),
  requestId: z.string(),
  fromMembershipId: z.string(),
  amount: z.number(),
  state: z.string(),
  requestedAt: z.string(),
  ageSeconds: z.number(),
  attempts: z.number(),
  lastError: z.string(),
  reviewReason: z.enum([
    'REFUNDED_BUT_PAID',
    'SWEEP_GAVE_UP',
    'BANK_STILL_PROCESSING',
    'BANK_NOT_REACHED',
    'BANK_ANSWER_MISMATCH',
    'REFUND_REFUSED',
  ]),
  bankAnswer: z.string().nullable(),
  bankAnsweredAt: z.string().nullable(),
  bankProcessingSince: z.string().nullable(),
  bankUnreachedSince: z.string().nullable(),
  refusalCode: z.string().nullable(),
  refusalMessage: z.string().nullable(),
  bankAnswerMismatch: z.boolean(),
  refundRefusal: z.string().nullable(),
  refundRefusedAt: z.string().nullable(),
})

const actedSchema = z.object({
  remittanceId: z.string(),
  remittanceStatus: z.string(),
  decidedBy: z.enum(['STAFF', 'BANK', 'LEDGER']).optional(),
  outcome: z.string().optional(),
  bankAnswer: z.string().nullable().optional(),
})

export const reasonCodes = {
  SYSTEM_FAULT: 'System fault',
  CONFIRMED_WITH_THE_OTHER_SIDE: 'Confirmed with the other side',
  CUSTOMER_REQUEST: 'Customer request',
  OTHER: 'Other',
}

export const reviewReasons = {
  REFUNDED_BUT_PAID: 'The bank paid a transfer a person closed as not paid',
  SWEEP_GAVE_UP: 'The sweep gave up',
  BANK_STILL_PROCESSING: 'The bank still processes the transfer',
  BANK_NOT_REACHED: 'The inquiry does not reach the bank',
  BANK_ANSWER_MISMATCH: 'The bank refused the transfer although its money moved',
  REFUND_REFUSED: 'The ledger refuses the refund of the sender',
}

export type ReasonCode = keyof typeof reasonCodes
export type RemittanceReview = z.output<typeof remittanceReviewSchema>
export type RemittanceReviewAction = {
  remittanceId: string
  action:
    | 'retry'
    | 'refund'
    | 'confirm-bank-mismatch'
    | 'close-as-paid'
    | 'close-as-not-paid'
    | 'acknowledge-refunded-but-paid'
    | 'close-refused-refund'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

const remittanceReviewQueueSchema = z.object({
  reviews: z.array(remittanceReviewSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findRemittanceReviews(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('remittance', `/remittance/reviews?size=50${from}`, remittanceReviewQueueSchema)
}

export function actOnRemittanceReview({ remittanceId, action, reasonCode, reason, reference }: RemittanceReviewAction) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call(
    'remittance',
    `/remittance/reviews/${encodeURIComponent(remittanceId)}/${action}`,
    z.union([actedSchema, approvalSchema]),
    postJson(body),
  )
}
