import { registeredBankAccountSchema } from '@jaypay/api/banking'
import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'

export type NewBankAccount = {
  membershipId: string
  bankName: string
  bankAccountNumber: string
  expectedChangeId: number | null
}

export function registerBankAccount(input: NewBankAccount) {
  return call('banking', '/banking/account/register', registeredBankAccountSchema, postJson(input))
}

export async function findBankAccount(membershipId: string) {
  try {
    return parse(await request('banking', `/banking/account/${encodeURIComponent(membershipId)}`), registeredBankAccountSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}
