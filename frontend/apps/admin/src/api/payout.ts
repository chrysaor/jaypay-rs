import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const unpaidPaymentSchema = z.object({
  paymentId: z.number(),
  requestId: z.string(),
  franchiseId: z.string(),
  amount: z.number(),
  reason: z.string(),
  paidAt: z.string(),
  waitingSeconds: z.number(),
  payoutId: z.number().nullable(),
  payoutStatus: z.string().nullable(),
})

const payoutSchema = z.object({
  payoutId: z.number(),
  requestId: z.string(),
  paymentId: z.number(),
  attempt: z.number(),
  merchantId: z.string(),
  amount: z.number(),
  bankName: z.string(),
  bankAccountNumber: z.string(),
  payoutStatus: z.string(),
  paymentStatus: z.string(),
  lastAttempt: z.boolean(),
  requestedAt: z.string(),
  answeredAt: z.string().nullable(),
  waitingSeconds: z.number(),
})

export const payoutStatuses = ['UNCONFIRMED', 'REFUSED', 'PAID'] as const

export type PayoutStatus = (typeof payoutStatuses)[number]
export type UnpaidPayment = z.output<typeof unpaidPaymentSchema>
export type Payout = z.output<typeof payoutSchema>
export type PayoutAsk = { payoutId: number; reasonCode: ReasonCode; reason: string; reference: string }

export function findUnpaidPayments() {
  return call('payment', '/settlement/unpaid-payments', z.array(unpaidPaymentSchema))
}

export function findPayouts(status: PayoutStatus) {
  return call('payment', `/settlement/payouts?status=${status}`, z.array(payoutSchema))
}

export function askBankAgain({ payoutId, reasonCode, reason, reference }: PayoutAsk) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/settlement/payouts/${String(payoutId)}/ask-again`, payoutSchema, postJson(body))
}
