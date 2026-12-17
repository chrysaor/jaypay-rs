import { call, postJson, queryJson } from '@jaypay/api/client'
import { memberMoneySchema, topUpHistorySchema } from '@jaypay/api/money'
import { historyQuery } from '@jaypay/ui/timeline'
import { z } from 'zod'

const moneyChangingResultSchema = z.object({
  moneyChangingRequestId: z.string(),
  moneyChangingType: z.number(),
  moneyChangingResultStatus: z.number(),
  amount: z.number(),
})

export function findTopUps(membershipId: string, before: string | null) {
  return call('money', `/money/top-ups/${encodeURIComponent(membershipId)}${historyQuery(before)}`, topUpHistorySchema)
}

export function requestTopUp(input: { requestId: string; targetMembershipId: string; amount: number }) {
  return call('money', '/money/increase-eda', moneyChangingResultSchema, postJson(input))
}

export async function findBalance(membershipId: string) {
  const wallets = await call(
    'money',
    '/money/member-money',
    z.array(memberMoneySchema),
    queryJson({ targetMembershipIds: [membershipId] }),
  )
  return wallets[0]?.balance ?? 0
}
