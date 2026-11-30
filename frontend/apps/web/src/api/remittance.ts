import { call, postJson } from '@jaypay/api/client'
import { remittanceSchema } from '@jaypay/api/remittance'
import { z } from 'zod'

export const toMembership = 0
export const toBankAccount = 1

export type NewRemittance = { requestId: string; fromMembershipId: string; amount: number } & (
  | { remittanceType: typeof toMembership; toMembershipId: string }
  | { remittanceType: typeof toBankAccount; toBankName: string; toBankAccountNumber: string }
)

export function findRemittances(membershipId: string) {
  return call('remittance', `/remittance/${encodeURIComponent(membershipId)}`, z.array(remittanceSchema))
}

export function requestRemittance(input: NewRemittance) {
  return call('remittance', '/remittance/request', remittanceSchema, postJson(input))
}
