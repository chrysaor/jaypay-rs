import { call, postJson, ServerError } from '@jaypay/api/client'
import { payoutAccountsAreSwitchedOff, payoutAccountSchema, type PayoutAccountDetail } from './payoutAccountAnswers'

export type NamedAccount = { bankCode: string; bankAccountNumber: string }

function accountPath(merchantId: string) {
  return `/banking/payout-accounts/${encodeURIComponent(merchantId)}`
}

function putJson(value: unknown): RequestInit {
  return { ...postJson(value), method: 'PUT' }
}

export async function findPayoutAccount(merchantId: string): Promise<PayoutAccountDetail | 'NOT_OPEN' | null> {
  try {
    return await call('banking', accountPath(merchantId), payoutAccountSchema)
  } catch (error) {
    if (payoutAccountsAreSwitchedOff(error)) return 'NOT_OPEN'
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
