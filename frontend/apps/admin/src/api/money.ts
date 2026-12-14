import { call, postJson, queryJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

export function aggregateMoneySum(address: string) {
  return call('money-aggregation', '/money/aggregation/get-money-sum-by-address', z.number(), queryJson({ address }))
}

export function queryMoneySum(address: string) {
  return call('money-query', `/money/query/get-money-sum-by-address/${encodeURIComponent(address)}`, z.number())
}

const waitingRechargeSchema = z.object({
  messageId: z.string(),
  rechargingRequestId: z.string(),
  membershipId: z.string(),
  amount: z.number(),
  rechargedAt: z.string(),
  reason: z.string(),
  waitingSince: z.string(),
  tries: z.number(),
  triedAt: z.string().nullable(),
})

export type WaitingRecharge = z.infer<typeof waitingRechargeSchema>

const waiting = '/money/query/recharges-waiting-for-address'

export function findWaitingRecharges() {
  return call('money-query', waiting, z.object({ count: z.number(), recharges: z.array(waitingRechargeSchema) }))
}

export type WaitingRechargeClosing = {
  messageId: string
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function closeWaitingRecharge({ messageId, reasonCode, reason, reference }: WaitingRechargeClosing) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call(
    'money-query',
    `${waiting}/${encodeURIComponent(messageId)}/close`,
    z.object({ messageId: z.string(), closedBy: z.string() }),
    postJson(evidence),
  )
}
