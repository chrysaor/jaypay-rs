import { evidenceReasonCodes, type EvidenceReasonCode } from '@jaypay/ui/words'
import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { approvalSchema } from './approval'

export const reasonCodes = evidenceReasonCodes

export type ReasonCode = EvidenceReasonCode

const unpaidPaymentSchema = z.object({
  paymentId: z.number(),
  publicId: z.string().nullish(),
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
  publicId: z.string().nullish(),
  requestId: z.string(),
  paymentId: z.number(),
  attempt: z.number(),
  merchantId: z.string(),
  amount: z.number(),
  bankName: z.string(),
  bankAccountNumber: z.string(),
  payoutStatus: z.string(),
  refusalCode: z.string().nullable(),
  refusalMessage: z.string().nullable(),
  paymentStatus: z.string(),
  lastAttempt: z.boolean(),
  requestedAt: z.string(),
  answeredAt: z.string().nullable(),
  acknowledgedAt: z.string().nullable(),
  outcome: z.string().nullable(),
  waitingSeconds: z.number(),
})

const settledAgainSchema = z.object({
  paymentId: z.number(),
  paymentStatus: z.string(),
})

const mismatchSchema = z.object({
  mismatchId: z.number(),
  merchantId: z.string().nullable(),
  equation: z.string(),
  expected: z.number(),
  found: z.number(),
  inFlight: z.number(),
  holdsPayouts: z.boolean(),
  firstSeenAt: z.string(),
  lastCheckedAt: z.string(),
})

const reconciliationSchema = z.object({
  checkedAt: z.string().nullable(),
  mismatches: z.array(mismatchSchema),
})

const reconciledAgainSchema = z.object({
  merchantId: z.string(),
  status: z.string(),
  checkedAt: z.string().nullable(),
  mismatches: z.array(mismatchSchema),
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

const controlBlockSchema = z.object({
  blockId: z.number(),
  scope: z.string(),
  merchantId: z.string().nullable(),
  cause: z.string(),
  openedAt: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string().nullable(),
  reason: z.string().nullable(),
  reference: z.string().nullable(),
})

const controlSchema = z.object({
  read: z.boolean(),
  incarnation: z.string().nullable(),
  revision: z.number().nullable(),
  evidenceReadAt: z.string().nullable(),
  evidenceMaxAgeSeconds: z.number().nullable(),
  runsPastTheirDeadline: z.number().nullish(),
  blocks: z.array(controlBlockSchema),
})

const payoutStopSchema = z.object({
  authority: z.string().optional(),
  blockId: z.number().nullish(),
  newPayoutsStart: z.boolean().optional(),
  newPayoutsHeldBy: z.string().optional(),
  control: controlSchema.optional(),
  stopId: z.number().nullable(),
  stopped: z.boolean(),
  stoppedAt: z.string().nullable(),
  reason: z.string().nullable(),
  liftedAt: z.string().nullable(),
  liftedBy: z.string().nullable(),
  liftReason: z.string().nullable(),
  liftReasonCode: z.string().nullable(),
  liftReference: z.string().nullable(),
  cause: z.string().nullable(),
  merchantId: z.string().nullable(),
  stoppedBy: z.string().nullable(),
  reasonCode: z.string().nullable(),
  reference: z.string().nullable(),
})

const reconcileSchedulePath = '/settlement/merchant-reconciliation/schedule'

export const reconcileEveryLimits = { shortest: 60, longest: 86400 } as const

export const payoutStatuses = [
  'CLOSED_BUT_PAID',
  'UNCONFIRMED',
  'PROCESSING',
  'NEEDS_REVIEW',
  'REFUSED',
  'PAID_DESPITE_REFUSAL',
  'NOT_SENT',
  'PAID',
  'CLOSED_AS_PAID',
  'CLOSED_AS_NOT_PAID',
] as const

export const payoutActions = [
  'ask-again',
  'new-attempt',
  'acknowledge',
  'acknowledge-closed-but-paid',
  'close-as-paid',
  'close-as-not-paid',
] as const

export type PayoutStatus = (typeof payoutStatuses)[number]
export type UnpaidPayment = z.output<typeof unpaidPaymentSchema>
export type Payout = z.output<typeof payoutSchema>
export type PayoutAction = (typeof payoutActions)[number]
export type Mismatch = z.output<typeof mismatchSchema>
export type Evidence = { reasonCode: ReasonCode; reason: string; reference: string }
export type PayoutAct = Evidence & { payoutId: number; action: PayoutAction }
export type SettleAgain = Evidence & { paymentId: number }
export type ReconcileAgain = Evidence & { merchantId: string }
export type ReconcileSchedule = z.output<typeof reconcileScheduleSchema>
export type ReconcileScheduleChange = z.output<typeof reconcileScheduleChangeSchema>
export type ReconcileScheduleRequest = Evidence & { everySeconds: number }
export type PayoutStop = z.output<typeof payoutStopSchema>
export type ControlBlock = z.output<typeof controlBlockSchema>
export type ControlSeen = { incarnation: string; revision: number }

function bodyOf({ reasonCode, reason, reference }: Evidence) {
  return reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
}

const unpaidQueueSchema = z.object({
  payments: z.array(unpaidPaymentSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
  byReason: z.array(z.object({ reason: z.string(), payments: z.number() })),
})

export function findUnpaidPayments(reason: string, after: string | null) {
  const query = new URLSearchParams({ size: '50' })
  if (reason) query.set('reason', reason)
  if (after !== null) query.set('after', after)
  return call('payment', `/settlement/unpaid-payments?${query.toString()}`, unpaidQueueSchema)
}

const payoutPageSchema = z.union([
  z.object({ payouts: z.array(payoutSchema), nextBefore: z.number().nullable() }),
  z.array(payoutSchema).transform((payouts) => ({ payouts, nextBefore: null })),
])

export function findPayouts(status: PayoutStatus, before: number | null) {
  const page = before === null ? '' : `&before=${String(before)}`
  return call('payment', `/settlement/payouts?status=${status}&size=50${page}`, payoutPageSchema)
}

export function actOnPayout({ payoutId, action, ...evidence }: PayoutAct) {
  return call(
    'payment',
    `/settlement/payouts/${String(payoutId)}/${action}`,
    z.union([payoutSchema, approvalSchema]),
    postJson(bodyOf(evidence)),
  )
}

export function settleAgain({ paymentId, ...evidence }: SettleAgain) {
  return call(
    'payment',
    `/settlement/unpaid-payments/${String(paymentId)}/settle-again`,
    settledAgainSchema,
    postJson(bodyOf(evidence)),
  )
}

export function findMerchantReconciliation() {
  return call('payment', '/settlement/merchant-reconciliation', reconciliationSchema)
}

export function reconcileAgain({ merchantId, ...evidence }: ReconcileAgain) {
  return call(
    'payment',
    `/settlement/merchant-reconciliation/${encodeURIComponent(merchantId)}/reconcile-again`,
    reconciledAgainSchema,
    postJson(bodyOf(evidence)),
  )
}

export function findReconcileSchedule() {
  return call('payment', reconcileSchedulePath, reconcileScheduleSchema)
}

const reconcileScheduleChangesSchema = z.object({
  changes: z.array(reconcileScheduleChangeSchema),
  nextBefore: z.string().nullable(),
})

export function findReconcileScheduleChanges(before: string | null) {
  const page = before === null ? '' : `&before=${encodeURIComponent(before)}`
  return call('payment', `${reconcileSchedulePath}/changes?size=50${page}`, reconcileScheduleChangesSchema)
}

export function changeReconcileSchedule({ everySeconds, ...evidence }: ReconcileScheduleRequest) {
  const body = { everySeconds, ...bodyOf(evidence) }
  return call('payment', reconcileSchedulePath, reconcileScheduleSchema, { ...postJson(body), method: 'PUT' })
}

const currentPayoutStopSchema = payoutStopSchema.extend({
  authority: z.enum(['LEGACY', 'CUTOVER', 'MONEY']),
})

export function findPayoutStop() {
  return call('payment', '/settlement/payout-stop', currentPayoutStopSchema)
}

const merchantPayoutStopsSchema = z.object({ stops: z.array(payoutStopSchema), nextBefore: z.number().nullable() })

export function findMerchantPayoutStops(before: number | null) {
  const page = before === null ? '' : `&before=${String(before)}`
  return call('payment', `/settlement/payout-stop/merchants?size=50${page}`, merchantPayoutStopsSchema)
}

const commandedSchema = z.object({
  stopped: z.boolean(),
  merchantId: z.string().nullish(),
  outcome: z.string().optional(),
})

export type StopPayouts = Evidence & { commandKey: string; merchantId?: string }
export type LiftPayoutStop = StopPayouts & { blockId?: number; seen?: ControlSeen }

export function stopPayouts({ commandKey, merchantId, ...evidence }: StopPayouts) {
  const body = { ...bodyOf(evidence), commandKey, ...(merchantId === undefined ? {} : { merchantId }) }
  return call('payment', '/settlement/payout-stop', commandedSchema, postJson(body))
}

export function liftPayoutStop({ commandKey, merchantId, blockId, seen, ...evidence }: LiftPayoutStop) {
  const body = {
    ...bodyOf(evidence),
    commandKey,
    ...(merchantId === undefined ? {} : { merchantId }),
    ...(blockId === undefined ? {} : { blockId }),
    ...(seen === undefined ? {} : seen),
  }
  return call('payment', '/settlement/payout-stop/lift', commandedSchema, postJson(body))
}
