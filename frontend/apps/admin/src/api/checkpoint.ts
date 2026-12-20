import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'

const base = '/ledger/bank-balance'

const whole = z.number().refine(Number.isSafeInteger, 'A sum is outside the integers this console shows exactly.')

const sumsSchema = z.object({
  openings: whole,
  remittances: whole,
  payouts: whole,
  other: whole,
  rechargesHeld: whole,
  entries: whole,
  lines: whole,
})

const readSchema = z.object({
  ordinal: z.number(),
  summed: sumsSchema.nullable(),
  complete: z.boolean(),
  scanFinished: z.boolean(),
  linesNotOfTheirEntry: z.number().nullable(),
  linesUnseen: z.number().nullable(),
  findingsUnsettled: z.number().nullable(),
  failure: z.string().nullable(),
  readAt: z.string(),
})

const candidateSchema = z.object({
  candidateId: z.number(),
  summed: sumsSchema,
  pendingRevision: z.number(),
  confirmedAt: z.string(),
})

const repairSchema = z.object({
  repairId: z.number(),
  state: z.string(),
  quarantinedFromCheckpointId: z.number(),
  scope: z.string().nullable(),
  scopeReason: z.string().nullable(),
  earliestInvalidCheckpointId: z.number().nullable(),
  cursorCheckpointId: z.number().nullable(),
  lastFailure: z.string().nullable(),
  startedAt: z.string(),
  changedAt: z.string(),
  readsKept: z.number(),
  reads: z.array(readSchema),
  candidate: candidateSchema.nullable(),
})

const findingSchema = z.object({
  findingId: z.number(),
  lineId: z.number(),
  entryKey: z.string(),
  accountType: z.string(),
  amount: z.number(),
  foundBy: z.string(),
  foundAt: z.string(),
  settled: z.boolean(),
  events: z.array(z.object({ event: z.string(), recordedAt: z.string() })),
})

const workSchema = z.object({
  work: z.string(),
  id: z.number(),
  reason: z.string(),
  generationId: z.number(),
  firstDay: z.string().nullable(),
  nextDay: z.string().nullable(),
  lastDay: z.string().nullable(),
  since: z.string(),
})

const stateSchema = z.object({
  revision: z.number(),
  eligibility: z.string(),
  trusted: z.boolean(),
  blockers: z.array(z.string()),
  facts: z.object({
    historyStopped: z.string().nullable(),
    quarantinedFromCheckpointId: z.number().nullable(),
    linesUnseen: z.number(),
    findingsUnsettled: z.number(),
    readsDiffer: z.boolean(),
    candidateConfirmed: z.boolean(),
    headStanding: z.string(),
    verificationOwedForCheckpointId: z.number().nullable(),
  }),
  head: z
    .object({ checkpointId: z.number(), origin: z.string(), watermark: z.string(), cutOff: z.string(), summed: sumsSchema.nullable() })
    .nullable(),
  repair: repairSchema.nullable(),
  works: z.array(workSchema),
  worksOpen: z.number(),
  findings: z.array(findingSchema),
  nextBefore: z.number().nullable(),
})

const stepAnswerSchema = z.object({ action: z.string() }).loose()

export type Sums = z.output<typeof sumsSchema>
export type CheckpointState = z.output<typeof stateSchema>
export type Finding = z.output<typeof findingSchema>
export type OwedWork = z.output<typeof workSchema>

export function findCheckpoint(before: number | null) {
  return call('money', `${base}/checkpoint${beforeOf(before)}`, stateSchema)
}

export type Asked = { requestId: string; revision: number; reason: string }

export type CheckpointStep =
  | { step: 'approve'; candidateId: number }
  | { step: 'record'; findingIds: number[]; event: 'REPORTED'; trackedAt: string }
  | { step: 'record'; findingIds: number[]; event: 'ACCEPTED_AS_POSTED'; explanation: string }
  | { step: 'dispose'; repairId: number; disposition: string }
  | { step: 'restart' }
  | { step: 'end'; obligationId: number }

function pathOf(step: CheckpointStep) {
  switch (step.step) {
    case 'approve':
      return `${base}/checkpoints/candidates/${String(step.candidateId)}/approval`
    case 'record':
      return `${base}/integrity-findings/events`
    case 'dispose':
      return `${base}/checkpoints/repairs/${String(step.repairId)}/disposition`
    case 'restart':
      return `${base}/checkpoints/restart`
    case 'end':
      return `${base}/coverage-obligations/${String(step.obligationId)}/end`
  }
}

function bodyOf(step: CheckpointStep, asked: Asked) {
  switch (step.step) {
    case 'record':
      return step.event === 'REPORTED'
        ? { ...asked, findingIds: step.findingIds, event: step.event, trackedAt: step.trackedAt }
        : { ...asked, findingIds: step.findingIds, event: step.event, explanation: step.explanation }
    case 'dispose':
      return { ...asked, disposition: step.disposition }
    default:
      return asked
  }
}

export function takeCheckpointStep(step: CheckpointStep, asked: Asked) {
  return call('money', pathOf(step), stepAnswerSchema, postJson(bodyOf(step, asked)))
}
