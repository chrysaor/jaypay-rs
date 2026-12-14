import { registeredBankAccountSchema } from '@jaypay/api/banking'
import { call, parse, queryJson, request, ServerError } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { memberMoneySchema, topUpHistorySchema } from '@jaypay/api/money'
import { paymentHistorySchema } from '@jaypay/api/payment'
import { remittanceHistorySchema } from '@jaypay/api/remittance'
import { historyQuery } from '@jaypay/ui/timeline'
import { z } from 'zod'

function memberPath(prefix: string, membershipId: string) {
  return `${prefix}/${encodeURIComponent(membershipId)}`
}

export async function findWallet(membershipId: string) {
  const wallets = await call('money', '/money/member-money', z.array(memberMoneySchema), queryJson({ targetMembershipIds: [membershipId] }))
  return wallets[0] ?? null
}

export async function findBankAccount(membershipId: string) {
  try {
    return parse(await request('banking', memberPath('/banking/account', membershipId)), registeredBankAccountSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

const bankAccountChangesSchema = z.object({
  changes: z.array(
    z.object({
      changeId: z.number(),
      accountBefore: registeredBankAccountSchema.omit({ membershipId: true }).nullable(),
      accountAfter: registeredBankAccountSchema.omit({ membershipId: true }),
      changedBy: z.string(),
      staff: z.string().nullable(),
      reasonCode: z.string().nullable(),
      reason: z.string().nullable(),
      reference: z.string().nullable(),
      service: z.string().nullable(),
      changedAt: z.string(),
    }),
  ),
  nextBefore: z.number().nullable(),
})

export type BankAccountChange = z.output<typeof bankAccountChangesSchema>['changes'][number]

export function findBankAccountChanges(membershipId: string, before: number | null) {
  return call('banking', `${memberPath('/banking/account', membershipId)}/changes${beforeOf(before)}`, bankAccountChangesSchema)
}

export function findTopUps(membershipId: string, before: string | null) {
  return call('money', `${memberPath('/money/top-ups', membershipId)}${historyQuery(before)}`, topUpHistorySchema)
}

export function findRemittances(membershipId: string, before: string | null) {
  return call('remittance', `${memberPath('/remittance', membershipId)}${historyQuery(before)}`, remittanceHistorySchema)
}

export function findPayments(membershipId: string, before: string | null) {
  return call('payment', `${memberPath('/payment/history', membershipId)}${historyQuery(before)}`, paymentHistorySchema)
}
