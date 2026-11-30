import { registeredBankAccountSchema } from '@jaypay/api/banking'
import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'
import { memberMoneySchema, topUpSchema } from '@jaypay/api/money'
import { madePaymentSchema } from '@jaypay/api/payment'
import { remittanceSchema } from '@jaypay/api/remittance'
import { z } from 'zod'

function memberPath(prefix: string, membershipId: string) {
  return `${prefix}/${encodeURIComponent(membershipId)}`
}

export async function findWallet(membershipId: string) {
  const wallets = await call('money', '/money/member-money', z.array(memberMoneySchema), postJson({ targetMembershipIds: [membershipId] }))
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

export function findTopUps(membershipId: string) {
  return call('money', memberPath('/money/top-ups', membershipId), z.array(topUpSchema))
}

export function findRemittances(membershipId: string) {
  return call('remittance', memberPath('/remittance', membershipId), z.array(remittanceSchema))
}

export function findPayments(membershipId: string) {
  return call('payment', memberPath('/payment/history', membershipId), z.array(madePaymentSchema))
}
