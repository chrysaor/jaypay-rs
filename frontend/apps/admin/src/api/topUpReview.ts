import { call, postJson } from '@jaypay/api/client'
import type { Words } from '@jaypay/ui/words'
import { z } from 'zod'
import { approvalSchema } from './approval'
import type { ReasonCode } from './remittanceReview'

const actionTakenSchema = z.object({
  action: z.string(),
  outcome: z.string(),
  observed: z.string().nullable(),
  staff: z.string(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  approvalId: z.number().nullable(),
  actedAt: z.string(),
})

const topUpActionSchema = z.enum(['ASK_AGAIN', 'CHARGED', 'REFUNDED'])

const topUpReviewSchema = z.object({
  requestId: z.string(),
  membershipId: z.string(),
  amount: z.number(),
  status: z.enum(['REVIEW_NEEDED', 'LEDGER_REFUSED']),
  reason: z.enum(['CHARGE_REFUSED_BUT_MOVED', 'REFUND_REFUSED', 'REFUND_UNCONFIRMED']).nullable(),
  attempts: z.number().nullable(),
  step: z.string().nullable(),
  error: z.string().nullable(),
  requestedAt: z.string(),
  waitingSince: z.string(),
  refundSafety: z
    .enum(['NEVER_REQUESTED', 'UNKNOWN', 'TERMINAL_NO_REFUND', 'ROLLBACK_COMPLETED', 'CONFLICT'])
    .nullable(),
  approvalId: z.number().nullable(),
  pending: z
    .object({ action: topUpActionSchema, staff: z.string(), startedAt: z.string(), leasedUntil: z.string() })
    .nullable(),
  actions: z.array(actionTakenSchema),
})

const investigatedSchema = topUpReviewSchema.extend({
  ledger: z
    .object({ ownedByWalletService: z.boolean(), status: z.string().nullable(), amount: z.number().nullable() })
    .nullable(),
  moneyService: z
    .object({ started: z.boolean(), status: z.string().nullable(), amount: z.number().nullable() })
    .nullable(),
  bank: z.object({ charge: z.enum(['MOVED', 'NOT_MOVED', 'UNKNOWN']), amount: z.number().nullable() }).nullable(),
  movedWithoutAnOwner: z.boolean().nullable(),
})

const actedSchema = z.object({
  requestId: z.string(),
  action: z.string(),
  outcome: z.string(),
  status: z.enum(['SUCCEEDED', 'FAILED', 'REVIEW_NEEDED']),
  attempts: z.number(),
})

export type TopUpReview = z.output<typeof topUpReviewSchema>
export type InvestigatedTopUp = z.output<typeof investigatedSchema>
export type TopUpAction = z.output<typeof topUpActionSchema>
export type ActOnTopUp = {
  requestId: string
  action: TopUpAction
  reasonCode: ReasonCode
  reason: string
  reference: string
}

const reasons = {
  CHARGE_REFUSED_BUT_MOVED: 'The bank refused the charge although the money moved',
  REFUND_REFUSED: 'The bank refused the refund of the charge',
  REFUND_UNCONFIRMED: 'The refund of the charge is not confirmed',
}

export const refundSafeties = {
  NEVER_REQUESTED: 'No refund was asked for',
  UNKNOWN: 'The bank has not said how the refund ended',
  TERMINAL_NO_REFUND: 'The bank refused the refund for good',
  ROLLBACK_COMPLETED: 'The bank finished the refund',
  CONFLICT: 'The bank said both that the refund finished and that it refused it',
}

export const refundAnswers: Words = {
  REQUESTED: 'Asked, and no answer is kept yet',
  FINISHED: 'The bank finished it',
  REFUSED: 'The bank refused it',
  REFUSED_UNPROVEN: 'The bank refused it without a proof that no money moved',
  UNCONFIRMED: 'The bank did not confirm it',
  NOT_ANSWERED: 'The bank did not answer',
}

export function whyTopUpWaits({ reason, step, error }: TopUpReview) {
  return reason === null ? `The ledger refused the step ${step ?? 'unknown'}: ${error ?? 'no reason'}` : reasons[reason]
}

const allowedBy: Record<keyof typeof refundSafeties, TopUpAction[]> = {
  NEVER_REQUESTED: ['ASK_AGAIN', 'CHARGED', 'REFUNDED'],
  UNKNOWN: ['ASK_AGAIN'],
  TERMINAL_NO_REFUND: ['CHARGED', 'REFUNDED'],
  ROLLBACK_COMPLETED: ['ASK_AGAIN', 'REFUNDED'],
  CONFLICT: [],
}

export function chargeConfirmed({ bank, amount }: InvestigatedTopUp) {
  return bank?.charge === 'MOVED' && bank.amount === amount
}

export function allowedByRefund({ status, refundSafety, pending }: TopUpReview): TopUpAction[] {
  if (status !== 'REVIEW_NEEDED' || refundSafety === null || refundSafety === 'CONFLICT') return []
  if (pending === null) return allowedBy[refundSafety]
  if (pending.action === 'ASK_AGAIN') return ['ASK_AGAIN']
  return allowedBy[refundSafety].filter((action) => action === pending.action)
}

export function actionsOn(topUp: InvestigatedTopUp): TopUpAction[] {
  return allowedByRefund(topUp).filter(
    (action) =>
      action === 'ASK_AGAIN' || (topUp.approvalId === null && (action === 'REFUNDED' || chargeConfirmed(topUp))),
  )
}

const topUpReviewQueueSchema = z.object({
  reviews: z.array(topUpReviewSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findTopUpReviews(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('wallet', `/wallet/reviews?size=50${from}`, topUpReviewQueueSchema)
}

export function investigateTopUp(requestId: string) {
  return call('wallet', `/wallet/reviews/${encodeURIComponent(requestId)}`, investigatedSchema)
}

export function actOnTopUp({ requestId, action, reasonCode, reason, reference }: ActOnTopUp) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  const [route, body] = action === 'ASK_AGAIN' ? ['ask-again', evidence] : ['resolve', { outcome: action, ...evidence }]
  return call(
    'wallet',
    `/wallet/reviews/${encodeURIComponent(requestId)}/${route}`,
    z.union([actedSchema, approvalSchema]),
    postJson(body),
  )
}
