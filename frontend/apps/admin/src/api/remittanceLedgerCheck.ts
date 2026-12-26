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
  remittanceService: z.string().nullable(),
  ledger: z.string().nullable(),
  actedAt: z.string(),
})

const findingSchema = z.object({
  findingId: z.number(),
  namedId: z.string(),
  kind: z.string(),
  state: z.string(),
  passesSeen: z.number(),
  firstPassId: z.number(),
  lastPassId: z.number(),
  firstSeenAt: z.string(),
  lastSeenAt: z.string(),
  remittanceService: z.string().nullable(),
  ledger: z.string().nullable(),
  lastAction: actionSchema.nullable(),
})

const lapSchema = z.object({
  lapId: z.number(),
  startedAt: z.string(),
  movedAt: z.string(),
  endedAt: z.string().nullable(),
  afterTheLedgerWentBack: z.boolean(),
  reads: z.enum(['REMITTANCES', 'ENTRIES']),
  remittancesRead: z.number(),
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
  walked: z.boolean(),
  entriesNotAsked: z.number(),
  startedBy: z.string(),
  askedByChange: z.number().nullable(),
  stopAskedByChange: z.number().nullable(),
  stopped: z.boolean(),
  ledgerWentBack: z.boolean(),
  asksFailed: z.number(),
  entriesWalked: z.number(),
  entriesOfRemittances: z.number(),
  remittancesRead: z.number(),
  matched: z.number(),
  inProgress: z.number(),
  differing: z.number(),
  notCompared: z.number(),
  findings: z.number().nullable(),
  lap: lapSchema.nullable(),
})

const waitingSchema = z.object({ remittances: z.number(), oldestListedAt: z.string().nullable() })

export type RemittanceFindingAction = z.output<typeof actionSchema>
export type RemittanceLedgerFinding = z.output<typeof findingSchema>
export type RemittanceLedgerPass = z.output<typeof passSchema>
export type RemittanceLedgerLap = z.output<typeof lapSchema>
export type RemittancesWaiting = z.output<typeof waitingSchema>
export type RemittanceListedState = 'open' | 'accepted' | 'not-compared'

const nextBefore = z.number().nullable()
const at = '/remittance/ledger-findings'

export function findRemittanceLedgerPasses(before: number | null) {
  return call('remittance', `/remittance/ledger-passes${beforeOf(before)}`, z.object({ passes: z.array(passSchema), nextBefore, listed: waitingSchema }))
}

export function findRemittanceLedgerFindings(state: RemittanceListedState, before: number | null) {
  const from = before === null ? '' : `&before=${String(before)}`
  return call('remittance', `${at}?state=${state}${from}`, z.object({ findings: z.array(findingSchema), nextBefore }))
}

export function findRemittanceFindingActions(findingId: number, before: number | null) {
  return call('remittance', `${at}/${String(findingId)}/actions${beforeOf(before)}`, z.object({ actions: z.array(actionSchema), nextBefore }))
}

type Evidence = { reasonCode: ReasonCode; reason: string; reference: string }

export function acceptRemittanceFinding({ findingId, remittanceService, ledger }: RemittanceLedgerFinding, evidence: Evidence) {
  return call('remittance', `${at}/${String(findingId)}/accept`, findingSchema, postJson({ ...evidence, remittanceService, ledger }))
}

export function withdrawRemittanceAcceptance({ findingId }: RemittanceLedgerFinding, { reasonCode, reason, reference }: Evidence) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('remittance', `${at}/${String(findingId)}/withdraw`, findingSchema, postJson(evidence))
}
