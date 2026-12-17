import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { Evidence } from './payout'

const refundSchema = z.object({
  refundId: z.number(),
  publicId: z.string().nullish(),
  paymentId: z.number(),
  paymentPublicId: z.string().nullish(),
  merchantId: z.string(),
  payerId: z.string(),
  amount: z.number(),
  feeBack: z.number(),
  merchantShare: z.number(),
  reason: z.string(),
  memo: z.string().nullable(),
  requesterKind: z.string(),
  requester: z.string().nullable(),
  reference: z.string().nullable(),
  refundStatus: z.string(),
  refusalReason: z.string().nullable(),
  approvalReason: z.string().nullable(),
  afterPayout: z.boolean(),
  requestedAt: z.string(),
  concludedAt: z.string().nullable(),
  ledgerDefectAt: z.string().nullish(),
})

const negativeBalanceSchema = z.object({
  merchantId: z.string(),
  balance: z.number(),
  owed: z.number(),
  receivable: z.number(),
  negativeSince: z.string(),
  overdue: z.boolean(),
})

export const refundStatuses = ['REQUESTED', 'AWAITING_APPROVAL', 'NO_WALLET_TO_RECEIVE', 'SUCCEEDED', 'REFUSED'] as const

export const refundActions = ['ask-again', 'close', 'approve', 'refuse'] as const

export type RefundStatus = (typeof refundStatuses)[number]
export type RefundAction = (typeof refundActions)[number]
export type Refund = z.output<typeof refundSchema>
export type NegativeBalance = z.output<typeof negativeBalanceSchema>
export type RefundAct = Evidence & { refundId: number; action: RefundAction }

export function findRefunds(status: RefundStatus, before: number | null) {
  const page = before === null ? '' : `&before=${String(before)}`
  return call(
    'payment',
    `/settlement/refunds?status=${status}&size=50${page}`,
    z.object({ refunds: z.array(refundSchema), nextBefore: z.number().nullable() }),
  )
}

export function actOnRefund({ refundId, action, reasonCode, reason, reference }: RefundAct) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/settlement/refunds/${String(refundId)}/${action}`, refundSchema, postJson(body))
}

export function findNegativeBalances() {
  return call('payment', '/settlement/negative-balances', z.object({ merchants: z.array(negativeBalanceSchema) }))
}
