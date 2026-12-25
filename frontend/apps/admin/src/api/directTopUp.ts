import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { approvalSchema } from './approval'
import type { ReasonCode } from './remittanceReview'

const openDirectTopUpSchema = z.object({
  requestId: z.string(),
  membershipId: z.string().nullable(),
  amount: z.number(),
  openedAt: z.string(),
  ageSeconds: z.number(),
})

const settledSchema = z.union([z.object({ requestId: z.string(), outcome: z.string(), amount: z.number() }), approvalSchema])

export type OpenDirectTopUp = z.output<typeof openDirectTopUpSchema>
export type DirectTopUpSettlement = {
  requestId: string
  outcome: 'RECEIVED_BY_THE_BANK' | 'WRITTEN_OFF'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

const directTopUpPageSchema = z.object({
  directTopUps: z.array(openDirectTopUpSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findOpenDirectTopUps(after: string | null) {
  const path = `/ledger/clearing/direct-top-ups?size=50${after ? `&after=${encodeURIComponent(after)}` : ''}`
  return call('money', path, directTopUpPageSchema)
}

export function settleDirectTopUp({ requestId, outcome, reasonCode, reason, reference }: DirectTopUpSettlement) {
  const path = `/ledger/clearing/direct-top-ups/${encodeURIComponent(requestId)}/settle`
  return call('money', path, settledSchema, postJson({ outcome, reasonCode, reason, reference }))
}
