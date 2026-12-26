import { call, postJson } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'
import { whole } from './checkpoint'
import type { ReasonCode } from './remittanceReview'

const actionSchema = z.object({
  actionId: whole,
  action: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  paymentService: z.string().nullable(),
  ledger: z.string().nullable(),
  actedAt: z.string(),
})

const findingSchema = z.object({
  findingId: whole,
  paymentId: z.number().nullable(),
  refundId: z.number().nullable(),
  entryKey: z.string().nullable(),
  postingXid: z.string().nullable(),
  kind: z.string(),
  state: z.string(),
  passesSeen: whole,
  firstPassId: whole,
  lastPassId: whole,
  firstSeenAt: z.string(),
  lastSeenAt: z.string(),
  paymentService: z.string(),
  ledger: z.string(),
  lastAction: actionSchema.nullable(),
})

const passSchema = z.object({
  passId: whole,
  phase: z.string(),
  result: z.string().nullable(),
  startedAt: z.string(),
  movedAt: z.string(),
  endedAt: z.string().nullable(),
  startedBy: z.string(),
  askedByChange: z.number().nullable(),
  stopAskedByChange: z.number().nullable(),
  stopped: z.boolean(),
  gaveUp: z.boolean(),
  asksFailed: whole,
  walkFrom: z.string().nullable(),
  walkUntil: z.string().nullable(),
  walkAfter: z.string().nullable(),
  walkBoundSince: z.string().nullable(),
  walked: z.boolean(),
  walkStoppedBy: z.string().nullable(),
  ledgerWentBack: z.boolean(),
  entriesRead: whole,
  paymentEntries: whole,
  refundEntries: whole,
  entriesNotAsked: whole,
  entriesWithoutATransactionId: z.boolean(),
  compareFrom: whole,
  comparedTo: whole,
  compareUntil: whole,
  paymentsRead: whole,
  matched: whole,
  stillOpen: whole,
  differing: whole,
  notCompared: whole,
  refundCompareFrom: whole,
  refundComparedTo: whole,
  refundCompareUntil: whole,
  refundsRead: whole,
  refundsMatched: whole,
  refundsOpen: whole,
  refundsDiffering: whole,
  refundsNotCompared: whole,
  findings: whole.nullable(),
})

export type PaymentFindingAction = z.output<typeof actionSchema>
export type PaymentLedgerFinding = z.output<typeof findingSchema>
export type PaymentLedgerPass = z.output<typeof passSchema>
export type PaymentListedState = 'open' | 'accepted' | 'not-compared' | 'still-open'

const nextBefore = whole.nullable()

export function findPaymentLedgerPasses(before: number | null) {
  return call('payment', `/payment/ledger-passes${beforeOf(before)}`, z.object({ passes: z.array(passSchema), nextBefore }))
}

export function findPaymentLedgerFindings(state: PaymentListedState, before: number | null) {
  const from = before === null ? '' : `&before=${String(before)}`
  return call('payment', `/payment/ledger-findings?state=${state}${from}`, z.object({ findings: z.array(findingSchema), nextBefore }))
}

export function findPaymentFindingActions(findingId: number, before: number | null) {
  return call('payment', `/payment/ledger-findings/${String(findingId)}/actions${beforeOf(before)}`, z.object({ actions: z.array(actionSchema), nextBefore }))
}

type Evidence = { reasonCode: ReasonCode; reason: string; reference: string }

export function acceptPaymentFinding({ findingId, paymentService, ledger }: PaymentLedgerFinding, evidence: Evidence) {
  return call('payment', `/payment/ledger-findings/${String(findingId)}/accept`, findingSchema, postJson({ ...evidence, paymentService, ledger }))
}

export function withdrawPaymentAcceptance({ findingId }: PaymentLedgerFinding, { reasonCode, reason, reference }: Evidence) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/payment/ledger-findings/${String(findingId)}/withdraw`, findingSchema, postJson(evidence))
}
