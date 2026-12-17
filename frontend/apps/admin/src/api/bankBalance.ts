import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const base = '/ledger/bank-balance'

const comparisonSchema = z.object({
  comparisonId: z.number(),
  day: z.string(),
  outcome: z.string(),
  attempts: z.number(),
  cutOff: z.string().nullable(),
  ledgerBalance: z.number().nullable(),
  bankBalance: z.number().nullable(),
  openingBalances: z.number().nullable(),
  statementDifferences: z.number().nullable(),
  bookedAfterTheCutOff: z.number().nullable(),
  payoutsInFlight: z.number().nullable(),
  remittancesInFlight: z.number().nullable(),
  topUpsInFlight: z.number().nullable(),
  unexplained: z.number().nullable(),
  lastTriedAt: z.string(),
  comparedAt: z.string().nullable(),
})

const balanceDifferenceSchema = z.object({
  differenceId: z.number(),
  day: z.string(),
  amount: z.number(),
  state: z.string(),
  resolution: z.string().nullable(),
  closedByDay: z.string().nullable(),
  foundAt: z.string(),
  resolvedAt: z.string().nullable(),
})

const changeSchema = z.object({
  changeId: z.number(),
  action: z.string(),
  stateAfter: z.string(),
  changedBy: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  service: z.string().nullable(),
  changedAt: z.string(),
})

export type BalanceComparison = z.output<typeof comparisonSchema>
export type BalanceDifference = z.output<typeof balanceDifferenceSchema>

export function findBalanceComparisons(before: number | null) {
  return call('money', `${base}/comparisons${beforeOf(before)}`, z.object({ comparisons: z.array(comparisonSchema), nextBefore: z.number().nullable() }))
}

export function findBalanceDifferences(before: number | null) {
  return call('money', `${base}/differences${beforeOf(before)}`, z.object({ differences: z.array(balanceDifferenceSchema), nextBefore: z.number().nullable() }))
}

export function findBalanceDifferenceChanges(differenceId: number) {
  return call('money', `${base}/differences/${String(differenceId)}/changes`, z.object({ changes: z.array(changeSchema) }))
}

export type BalanceDifferenceAction = {
  differenceId: number
  action: 'investigate' | 'resolve'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function actOnBalanceDifference({ differenceId, action, reasonCode, reason, reference }: BalanceDifferenceAction) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('money', `${base}/differences/${String(differenceId)}/${action}`, balanceDifferenceSchema, postJson(evidence))
}
