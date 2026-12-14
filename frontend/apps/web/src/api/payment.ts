import { call, postJson } from '@jaypay/api/client'
import { paymentHistorySchema, paymentSchema } from '@jaypay/api/payment'
import { historyQuery } from '@jaypay/ui/timeline'

export type NewPayment = {
  requestId: string
  requestMembershipId: string
  franchiseId: string
  requestPrice: number
}

export function findPayments(membershipId: string, before: string | null) {
  return call('payment', `/payment/history/${encodeURIComponent(membershipId)}${historyQuery(before)}`, paymentHistorySchema)
}

export function requestPayment(input: NewPayment) {
  return call('payment', '/payment/request', paymentSchema, postJson(input))
}
