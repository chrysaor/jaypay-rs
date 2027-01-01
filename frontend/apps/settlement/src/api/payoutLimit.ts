import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { bodyOf, type Evidence } from './payout'

const path = '/settlement/payout-limits'

const won = z.number().int()
const ownLimit = won.nullish().transform((own) => own ?? null)

export const payoutLimitSchema = z.object({
  applied: won,
  own: ownLimit,
  default: won,
  largestByOnePerson: won,
  smallerTotal: won,
  wait: z
    .object({
      reason: z.string(),
      amount: won,
      since: z.string(),
      notedAt: z.string(),
      stuck: z.boolean(),
    })
    .nullish()
    .transform((wait) => wait ?? null),
})

const changeByOnePersonSchema = z.object({
  by: z.literal('ONE_PERSON'),
  commandKey: z.string(),
  merchantId: z.string(),
  ownBefore: ownLimit,
  ownAfter: ownLimit,
  defaultThen: won,
  staff: z.string(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullish(),
  changedAt: z.string(),
})

const changeByTwoLoginsSchema = z.object({
  by: z.literal('TWO_LOGINS'),
  requestKey: z.string(),
  merchantId: z.string(),
  ownBefore: ownLimit,
  ownAfter: won,
  requestedBy: z.string(),
  approvedBy: z.string(),
  reason: z.string(),
  reference: z.string().nullish(),
  changedAt: z.string(),
})

const limitChangesSchema = z.object({
  changes: z.array(z.discriminatedUnion('by', [changeByOnePersonSchema, changeByTwoLoginsSchema])),
  nextBefore: z.string().nullish(),
})

export type PayoutLimit = z.output<typeof payoutLimitSchema>
export type PayoutLimitWait = NonNullable<PayoutLimit['wait']>
export type ChangeByOnePerson = z.output<typeof changeByOnePersonSchema>
export type PayoutLimitChange = z.output<typeof limitChangesSchema>['changes'][number]
export type NewLimit = { maximum: number } | { toDefault: true }
export type LimitCommand = Evidence & {
  commandKey: string
  merchantId: string
  expectedMaximum: number | null
  to: NewLimit
}

export const largestTransfer = 100_000_000_000

export function findPayoutLimit(merchantId: string) {
  return call('payment', `${path}?merchantId=${encodeURIComponent(merchantId)}`, payoutLimitSchema)
}

export function findPayoutLimitChanges(merchantId: string | null, before: string | null) {
  const query = new URLSearchParams({ size: '50' })
  if (merchantId !== null) query.set('merchantId', merchantId)
  if (before !== null) query.set('before', before)
  return call('payment', `${path}/changes?${query.toString()}`, limitChangesSchema)
}

export function changePayoutLimit({ commandKey, merchantId, expectedMaximum, to, ...evidence }: LimitCommand) {
  const body = { ...bodyOf(evidence), commandKey, merchantId, expectedMaximum, ...to }
  return call('payment', path, changeByOnePersonSchema, postJson(body))
}
