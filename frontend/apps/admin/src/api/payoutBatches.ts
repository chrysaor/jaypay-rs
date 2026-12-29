import { call, postJson, ServerError } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const workSchema = z.object({
  kind: z.string(),
  state: z.string(),
  payments: z.number(),
  amount: z.number(),
  queuedAt: z.string(),
  servedAt: z.string(),
  doneAt: z.string().nullable(),
  stoppedAt: z.string().nullable(),
  stoppedBecause: z.string().nullable(),
  stoppedAtPayment: z.string().nullable(),
})

const batchSchema = z.object({
  batchId: z.string(),
  merchantId: z.string(),
  payoutDay: z.string(),
  payments: z.number(),
  amount: z.number(),
  stage: z.string(),
  since: z.string(),
  stuck: z.boolean(),
  takenAgain: z.boolean(),
  merchantWaitsFor: z.string().nullable(),
  draft: z.object({
    payments: z.number(),
    amount: z.number(),
    queuedAt: z.string(),
    droppedAt: z.string().nullable(),
    droppedBecause: z.string().nullable(),
    stoppedAt: z.string().nullable(),
    stoppedBecause: z.string().nullable(),
    stoppedAtPayment: z.string().nullable(),
  }),
  madeAt: z.string().nullable(),
  grantedAt: z.string().nullable(),
  closedAt: z.string().nullable(),
  closedAs: z.string().nullable(),
  ofTheAccount: z.boolean().nullable(),
  transactionNumber: z.string().nullable(),
  returnNumber: z.string().nullable(),
  returnedAt: z.string().nullable(),
  held: z
    .object({ number: z.number(), since: z.string(), reason: z.string(), toldKind: z.string().nullable(), toldNumber: z.string().nullable() })
    .nullable(),
  work: z.array(workSchema),
})

const statementSchema = z.object({ step: z.string(), state: z.string(), day: z.string().nullable() })

const batchesSchema = z.object({ batches: z.array(batchSchema), nextAfter: z.string().nullable() })

const releaseSchema = z.object({
  holds: z.number(),
  throughHold: z.number().nullable(),
  unmet: z.array(z.string()),
  closesAs: z.string().nullable(),
  statementsThrough: z.string().nullable(),
  asked: z.object({ approvalId: z.number(), throughHold: z.number(), status: z.string(), askedAt: z.string() }).nullable(),
})

const detailSchema = z.object({ batch: batchSchema, statement: z.array(statementSchema).nullable(), release: releaseSchema.nullable() })

const holdSchema = z.object({
  number: z.number(),
  since: z.string(),
  reason: z.string(),
  toldKind: z.string().nullable(),
  toldNumber: z.string().nullable(),
  toldHold: z.number().nullable(),
  endedAt: z.string().nullable(),
  endedBecause: z.string().nullable(),
  release: z
    .object({ approvalId: z.number(), throughHold: z.number(), requestedBy: z.string().nullable(), approvedBy: z.string().nullable() })
    .nullable(),
})

const holdsSchema = z.object({ holds: z.array(holdSchema), nextBefore: z.number().nullable() })

const releaseAskedSchema = z.object({
  release: z.object({ releaseId: z.number(), approvalId: z.number(), throughHold: z.number(), requestKey: z.string(), askedAt: z.string() }),
  batch: batchSchema,
})

const cancelRequestSchema = z.object({
  cancelId: z.string(),
  batchId: z.string(),
  answer: z.string(),
  cancelledNumber: z.string().nullable(),
  askedBy: z.string(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  askedAt: z.string(),
})

const cancelRequestsSchema = z.object({ cancelRequests: z.array(cancelRequestSchema), cancelledNumber: z.string().nullable() })

const paymentsSchema = z.object({
  payments: z.array(z.object({ paymentId: z.string(), sent: z.number(), state: z.string() })),
  nextAfter: z.string().nullable(),
})

const waitSchema = z.object({
  merchantId: z.string(),
  reason: z.string(),
  since: z.string(),
  amount: z.number(),
  waitsFor: z.string().nullable(),
  notedAt: z.string(),
  stuck: z.boolean(),
})

const waitsSchema = z.object({ paysByBatch: z.boolean(), waits: z.array(waitSchema), nextAfter: z.string().nullable() })

const settlementSchema = z.object({
  batchId: z.string(),
  payments: z.number(),
  linkedPayments: z.number(),
  linkedAt: z.string().nullable(),
  outcome: z.string().nullable(),
  settledPayments: z.number(),
  settledAt: z.string().nullable(),
})

const recheckSchema = z.object({
  recheckId: z.number(),
  kind: z.string(),
  requestKey: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  askedAt: z.string(),
  stoppedAt: z.string(),
  stoppedBecause: z.string(),
  stoppedAtPayment: z.string().nullable(),
  payments: z.number(),
  amount: z.number(),
})

const recheckKeptSchema = recheckSchema.extend({
  outcome: z.string(),
  heldSince: z.string().nullable(),
  holdEndedAt: z.string().nullable(),
})

const recheckedSchema = z.object({ recheck: recheckSchema, batch: batchSchema })

const rechecksSchema = z.object({ rechecks: z.array(recheckKeptSchema), nextBefore: z.number().nullable() })

export type RecheckKept = z.output<typeof recheckKeptSchema>
export type CancelRequest = z.output<typeof cancelRequestSchema>
export type CancelAsk = { reasonCode: ReasonCode; reason: string; reference: string }
export type RecheckAsk = { reasonCode: ReasonCode; reason: string; reference: string; requestKey: string }
export type PayoutBatch = z.output<typeof batchSchema>
export type HoldRelease = z.output<typeof releaseSchema>
export type HoldKept = z.output<typeof holdSchema>
export type BatchWork = z.output<typeof workSchema>
export type BatchDetail = z.output<typeof detailSchema>
export type OnTheStatement = z.output<typeof statementSchema>
export type MerchantWait = z.output<typeof waitSchema>
export type BatchSettlement = z.output<typeof settlementSchema>

export const batchesPerPage = 20
export const paymentsPerPage = 50

const progress = '/ledger/payout-progress/batches'

function pageOf(size: number, after: string | null, stuck = false) {
  return new URLSearchParams({
    ...(stuck ? { stuck: 'true' } : {}),
    size: String(size),
    ...(after === null ? {} : { after }),
  }).toString()
}

export function findBatches(stuck: boolean, after: string | null) {
  return call('money', `${progress}?${pageOf(batchesPerPage, after, stuck)}`, batchesSchema)
}

export function findBatch(batchId: string) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}`, detailSchema)
}

export function findBatchPayments(batchId: string, after: string | null) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}/payments?${pageOf(paymentsPerPage, after)}`, paymentsSchema)
}

export function recheckBatch(batchId: string, { reference, ...rest }: RecheckAsk) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}/recheck`, recheckedSchema, postJson(reference === '' ? rest : { ...rest, reference }))
}

export function findRechecks(batchId: string, before: number | null) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}/rechecks${beforeOf(before)}`, rechecksSchema)
}

export function askHoldRelease(batchId: string, { reference, ...rest }: RecheckAsk) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}/hold-release`, releaseAskedSchema, postJson(reference === '' ? rest : { ...rest, reference }))
}

export function findHolds(batchId: string, before: number | null) {
  return call('money', `${progress}/${encodeURIComponent(batchId)}/holds${beforeOf(before)}`, holdsSchema)
}

const cancelRequests = (batchId: string) => `/banking/payout-batches/${encodeURIComponent(batchId)}/cancel-requests`

export async function findCancelRequests(batchId: string) {
  try {
    return await call('banking', cancelRequests(batchId), cancelRequestsSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

export function askToCancel(batchId: string, { reference, ...rest }: CancelAsk) {
  return call('banking', cancelRequests(batchId), cancelRequestSchema, postJson(reference === '' ? rest : { ...rest, reference }))
}

export function findMerchantWaits(stuck: boolean, after: string | null) {
  return call('payment', `/payment/payout-progress/waits?${pageOf(batchesPerPage, after, stuck)}`, waitsSchema)
}

export async function findSettlements(batchIds: readonly string[]) {
  const query = new URLSearchParams(batchIds.map((batchId) => ['batchId', batchId]))
  const { batches } = await call('payment', `/payment/payout-progress/batches?${query.toString()}`, z.object({ batches: z.array(settlementSchema) }))
  return batches
}
