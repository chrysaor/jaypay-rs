import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const actionSchema = z.object({
  actionId: z.number(),
  action: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  walletService: z.string().nullable(),
  ledger: z.string().nullable(),
  actedAt: z.string(),
})

const findingSchema = z.object({
  findingId: z.number(),
  requestId: z.string(),
  kind: z.string(),
  state: z.string(),
  passesSeen: z.number(),
  firstPassId: z.number(),
  lastPassId: z.number(),
  firstSeenAt: z.string(),
  lastSeenAt: z.string(),
  walletService: z.string().nullable(),
  ledger: z.string().nullable(),
  lastAction: actionSchema.nullable(),
})

const lapSchema = z.object({
  lapId: z.number(),
  startedAt: z.string(),
  movedAt: z.string(),
  endedAt: z.string().nullable(),
  afterTheLedgerWentBack: z.boolean(),
  reads: z.string(),
  topUpsRead: z.number(),
  entriesRead: z.number(),
  heldBy: z.string().nullable(),
  givenUpBy: z.string().nullable(),
})

const passSchema = z.object({
  passId: z.number(),
  phase: z.string(),
  result: z.string().nullable(),
  startedAt: z.string(),
  movedAt: z.string(),
  endedAt: z.string().nullable(),
  startedBy: z.string(),
  askedByChange: z.number().nullable(),
  stopAskedByChange: z.number().nullable(),
  stopped: z.boolean(),
  walked: z.boolean(),
  entriesNotAsked: z.number(),
  movedByAnotherBuild: z.boolean(),
  ledgerWentBack: z.boolean(),
  asksFailed: z.number(),
  entriesWalked: z.number(),
  entriesOfTopUps: z.number(),
  topUpsRead: z.number(),
  matched: z.number(),
  inProgress: z.number(),
  refused: z.number(),
  differing: z.number(),
  notCompared: z.number(),
  findings: z.number().nullable(),
  lap: lapSchema.nullable(),
})

export type FindingAction = z.output<typeof actionSchema>
export type LedgerFinding = z.output<typeof findingSchema>
export type LedgerPass = z.output<typeof passSchema>
export type LedgerLap = z.output<typeof lapSchema>
export type ListedState = 'open' | 'accepted' | 'not-compared'

const nextBefore = z.number().nullable()

export function findLedgerPasses(before: number | null) {
  return call('wallet', `/wallet/ledger-passes${beforeOf(before)}`, z.object({ passes: z.array(passSchema), nextBefore }))
}

export function findLedgerFindings(state: ListedState, before: number | null) {
  const from = before === null ? '' : `&before=${String(before)}`
  return call('wallet', `/wallet/ledger-findings?state=${state}${from}`, z.object({ findings: z.array(findingSchema), nextBefore }))
}

export function findFindingActions(findingId: number, before: number | null) {
  return call('wallet', `/wallet/ledger-findings/${String(findingId)}/actions${beforeOf(before)}`, z.object({ actions: z.array(actionSchema), nextBefore }))
}

type Evidence = { reasonCode: ReasonCode; reason: string; reference: string }

export function acceptFinding({ findingId, walletService, ledger }: LedgerFinding, evidence: Evidence) {
  return call('wallet', `/wallet/ledger-findings/${String(findingId)}/accept`, findingSchema, postJson({ ...evidence, walletService, ledger }))
}

export function withdrawAcceptance({ findingId }: LedgerFinding, { reasonCode, reason, reference }: Evidence) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('wallet', `/wallet/ledger-findings/${String(findingId)}/withdraw`, findingSchema, postJson(evidence))
}
