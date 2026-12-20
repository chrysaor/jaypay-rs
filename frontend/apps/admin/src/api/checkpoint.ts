import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'

const base = '/ledger/bank-balance'

export const whole = z.number().refine(Number.isSafeInteger, 'A number is outside the integers this console keeps exactly.')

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
  ordinal: whole,
  summed: sumsSchema.nullable(),
  complete: z.boolean(),
  scanFinished: z.boolean(),
  linesNotOfTheirEntry: whole.nullable(),
  linesUnseen: whole.nullable(),
  findingsUnsettled: whole.nullable(),
  failure: z.string().nullable(),
  readAt: z.string(),
})

const candidateSchema = z.object({
  candidateId: whole,
  summed: sumsSchema,
  pendingRevision: whole,
  confirmedAt: z.string(),
})

const repairSchema = z.object({
  repairId: whole,
  state: z.string(),
  quarantinedFromCheckpointId: whole,
  scope: z.string().nullable(),
  scopeReason: z.string().nullable(),
  earliestInvalidCheckpointId: whole.nullable(),
  cursorCheckpointId: whole.nullable(),
  lastFailure: z.string().nullable(),
  startedAt: z.string(),
  changedAt: z.string(),
  readsKept: whole,
  reads: z.array(readSchema),
  candidate: candidateSchema.nullable(),
})

const findingSchema = z.object({
  findingId: whole,
  lineId: whole,
  entryKey: z.string(),
  accountType: z.string(),
  amount: whole,
  foundBy: z.string(),
  foundAt: z.string(),
  settled: z.boolean(),
  events: z.array(z.object({ event: z.string(), recordedAt: z.string() })),
})

const workSchema = z.object({
  work: z.string(),
  id: whole,
  reason: z.string(),
  generationId: whole,
  firstDay: z.string().nullable(),
  nextDay: z.string().nullable(),
  lastDay: z.string().nullable(),
  since: z.string(),
})

const stateSchema = z.object({
  revision: whole,
  eligibility: z.string(),
  trusted: z.boolean(),
  blockers: z.array(z.string()),
  facts: z.object({
    historyStopped: z.string().nullable(),
    quarantinedFromCheckpointId: whole.nullable(),
    linesUnseen: whole,
    findingsUnsettled: whole,
    readsDiffer: z.boolean(),
    candidateConfirmed: z.boolean(),
    headStanding: z.string(),
    verificationOwedForCheckpointId: whole.nullable(),
  }),
  head: z
    .object({ checkpointId: whole, origin: z.string(), watermark: z.string(), cutOff: z.string(), summed: sumsSchema.nullable() })
    .nullable(),
  repair: repairSchema.nullable(),
  worksOpen: whole,
  findings: z.array(findingSchema),
  nextBefore: whole.nullable(),
})

const owedWorksSchema = z.object({ works: z.array(workSchema), nextAfter: z.string().nullable(), total: whole })

const stepAnswerSchema = z.object({ action: z.string() }).loose()

export type Sums = z.output<typeof sumsSchema>
export type CheckpointState = z.output<typeof stateSchema>
export type Finding = z.output<typeof findingSchema>
export type OwedWork = z.output<typeof workSchema>

export function findCheckpoint(before: number | null) {
  return call('money', `${base}/checkpoint${beforeOf(before)}`, stateSchema)
}

export function findOwedWorks(after: string | null) {
  return call('money', `${base}/checkpoint/works?size=50${after === null ? '' : `&after=${encodeURIComponent(after)}`}`, owedWorksSchema)
}

export type Asked = { requestId: string; revision: number; reason: string }

export const stepSchema = z.union([
  z.object({ step: z.literal('approve'), candidateId: whole }),
  z.object({ step: z.literal('record'), findingIds: z.array(whole), event: z.literal('REPORTED'), trackedAt: z.string() }),
  z.object({ step: z.literal('record'), findingIds: z.array(whole), event: z.literal('ACCEPTED_AS_POSTED'), explanation: z.string() }),
  z.object({ step: z.literal('dispose'), repairId: whole, disposition: z.string() }),
  z.object({ step: z.literal('restart') }),
  z.object({ step: z.literal('end'), obligationId: whole }),
])

export type CheckpointStep = z.output<typeof stepSchema>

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
