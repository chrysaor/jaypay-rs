import { call, postJson, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const payoutAccountSchema = z.object({
  accountId: z.string(),
  revision: z.number().int(),
  bankName: z.string(),
  bankAccountNumber: z.string(),
  designatedAt: z.string(),
  eligibleAt: z.string(),
})

const keptAccountSchema = z.object({ payoutAccount: payoutAccountSchema })

export type PayoutAccountDetail = z.output<typeof payoutAccountSchema>
export type NamedAccount = { bankCode: string; bankAccountNumber: string }

function accountPath(merchantId: string) {
  return `/banking/payout-accounts/${encodeURIComponent(merchantId)}`
}

function putJson(value: unknown): RequestInit {
  return { ...postJson(value), method: 'PUT' }
}

export async function findPayoutAccount(merchantId: string): Promise<PayoutAccountDetail | null> {
  try {
    return await call('banking', accountPath(merchantId), payoutAccountSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404 && error.code === 'PAYOUT_ACCOUNT_NOT_DESIGNATED') return null
    throw error
  }
}

export function changePayoutAccount(merchantId: string, account: NamedAccount, expectedRevision: number) {
  return call('banking', accountPath(merchantId), payoutAccountSchema, putJson({ ...account, expectedRevision }))
}

export function nameFirstPayoutAccount(merchantId: string, account: NamedAccount) {
  return call('payment', `/merchants/${encodeURIComponent(merchantId)}/payout-account`, payoutAccountSchema, putJson(account))
}

export function keptAccountOf(error: ServerError): PayoutAccountDetail | null {
  const told = keptAccountSchema.safeParse(error.body)
  return told.success ? told.data.payoutAccount : null
}
