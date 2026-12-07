import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const base = '/banking/statement-reconciliation'

const runSchema = z.object({
  runId: z.number(),
  day: z.string(),
  outcome: z.string(),
  attempts: z.number(),
  matched: z.number(),
  differences: z.number(),
  firstTriedAt: z.string(),
  lastTriedAt: z.string(),
  reconciledAt: z.string().nullable(),
})

const differenceSchema = z.object({
  differenceId: z.number(),
  requestId: z.string(),
  kind: z.string(),
  state: z.string(),
  day: z.string(),
  ourStatus: z.string().nullable(),
  ourAmount: z.number().nullable(),
  bankAmount: z.number().nullable(),
  bankLines: z.number(),
  foundAt: z.string(),
  resolution: z.string().nullable(),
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

export type StatementRun = z.output<typeof runSchema>
export type StatementDifference = z.output<typeof differenceSchema>
export type DifferenceChange = z.output<typeof changeSchema>

export function findStatementRuns() {
  return call('banking', `${base}/runs`, z.object({ runs: z.array(runSchema) }))
}

export function findStatementDifferences() {
  return call('banking', `${base}/differences`, z.object({ differences: z.array(differenceSchema) }))
}

export function findDifferenceChanges(differenceId: number) {
  return call('banking', `${base}/differences/${String(differenceId)}/changes`, z.object({ changes: z.array(changeSchema) }))
}

export type DifferenceAction = {
  differenceId: number
  action: 'investigate' | 'resolve'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function actOnDifference({ differenceId, action, reasonCode, reason, reference }: DifferenceAction) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('banking', `${base}/differences/${String(differenceId)}/${action}`, differenceSchema, postJson(evidence))
}
