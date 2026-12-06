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

const reconcileScheduleSchema = z.object({
  everySeconds: z.number(),
  changedAt: z.string().nullable(),
  checkedAt: z.string().nullable(),
  dueAt: z.string().nullable(),
})

const reconcileScheduleChangeSchema = z.object({
  everySecondsBefore: z.number(),
  everySecondsAfter: z.number(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  staff: z.string(),
  changedAt: z.string(),
})

const reconcileSchedulePath = '/settlement/merchant-reconciliation/schedule'

export const reconcileEveryLimits = { shortest: 60, longest: 86400 } as const

export const payoutStatuses = ['UNCONFIRMED', 'REFUSED', 'PAID'] as const

export type PayoutStatus = (typeof payoutStatuses)[number]
export type UnpaidPayment = z.output<typeof unpaidPaymentSchema>
export type Payout = z.output<typeof payoutSchema>
export type ReconcileSchedule = z.output<typeof reconcileScheduleSchema>
export type ReconcileScheduleChange = z.output<typeof reconcileScheduleChangeSchema>
export type ReconcileScheduleRequest = { everySeconds: number; reasonCode: ReasonCode; reason: string; reference: string }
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

export function findReconcileSchedule() {
  return call('payment', reconcileSchedulePath, reconcileScheduleSchema)
}

export function findReconcileScheduleChanges() {
  return call('payment', `${reconcileSchedulePath}/changes`, z.array(reconcileScheduleChangeSchema))
}

export function changeReconcileSchedule({ everySeconds, reasonCode, reason, reference }: ReconcileScheduleRequest) {
  const body = reference === '' ? { everySeconds, reasonCode, reason } : { everySeconds, reasonCode, reason, reference }
  return call('payment', reconcileSchedulePath, reconcileScheduleSchema, { ...postJson(body), method: 'PUT' })
}
