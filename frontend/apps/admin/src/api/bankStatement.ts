import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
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
  revision: z.number().nullable(),
  rechecks: z.number(),
  lastRecheckedAt: z.string().nullable(),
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
  revision: z.number(),
  followsDifferenceId: z.number().nullable(),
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

const lineSchema = z.object({
  transactionNumber: z.number(),
  requestId: z.string(),
  amount: z.number(),
  bookedAt: z.string(),
})

const movedSchema = z.object({ before: z.number(), after: z.number() }).nullable()

const revisionSchema = z.object({
  revision: z.number(),
  receivedAt: z.string(),
  inForce: z.boolean(),
  openingBalance: z.number(),
  closingBalance: z.number(),
  lines: z.array(lineSchema),
  changes: z
    .object({
      openingBalance: movedSchema,
      closingBalance: movedSchema,
      linesAdded: z.array(lineSchema),
      linesRemoved: z.array(lineSchema),
      amountsChanged: z.array(z.object({ transactionNumber: z.number(), requestId: z.string(), before: z.number(), after: z.number() })),
    })
    .nullable(),
})

export type StatementRevision = z.output<typeof revisionSchema>
export type StatementRun = z.output<typeof runSchema>
export type StatementDifference = z.output<typeof differenceSchema>
export type DifferenceChange = z.output<typeof changeSchema>

export function findStatementRuns(before: number | null) {
  return call('banking', `${base}/runs${beforeOf(before)}`, z.object({ runs: z.array(runSchema), nextBefore: z.number().nullable() }))
}

export function findStatementRevisions(day: string) {
  return call('banking', `${base}/statements/${day}`, z.object({ day: z.string(), revisions: z.array(revisionSchema) }))
}

export function findStatementDifferences(before: number | null) {
  return call('banking', `${base}/differences${beforeOf(before)}`, z.object({ differences: z.array(differenceSchema), nextBefore: z.number().nullable() }))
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
