import { call, postJson } from '@jaypay/api/client'
import { remittanceHistorySchema, remittanceSchema } from '@jaypay/api/remittance'
import { historyQuery } from '@jaypay/ui/timeline'

export const toMembership = 0
export const toBankAccount = 1

export type NewRemittance = { requestId: string; fromMembershipId: string; amount: number } & (
  | { remittanceType: typeof toMembership; toMembershipId: string }
  | { remittanceType: typeof toBankAccount; toBankName: string; toBankAccountNumber: string }
)

export function findRemittances(membershipId: string, before: string | null) {
  return call('remittance', `/remittance/${encodeURIComponent(membershipId)}${historyQuery(before)}`, remittanceHistorySchema)
}

export function requestRemittance(input: NewRemittance) {
  return call('remittance', '/remittance/request', remittanceSchema, postJson(input))
}
