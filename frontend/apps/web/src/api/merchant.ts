import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const merchantSchema = z.object({
  merchantId: z.string(),
  feeRateBasisPoints: z.number(),
  merchantStatus: z.string(),
  businessNumber: z.string(),
  representativeName: z.string().nullish(),
  admittedAt: z.string(),
  payoutAccount: z.object({ state: z.string(), reason: z.string().nullish() }).nullish(),
  newPayoutAccountNeeded: z.object({ accountId: z.string(), since: z.string() }).nullish(),
})

export type Merchant = z.output<typeof merchantSchema>
export type MerchantApplication = { merchantId: string; businessNumber: string; representativeName: string; termsAccepted: boolean }

const figuresSchema = z.object({
  count: z.number(),
  sales: z.number(),
  refunds: z.number(),
  fees: z.number(),
  grossFees: z.number(),
  paidOut: z.number(),
  notPaidOut: z.number(),
  receivable: z.number(),
  payments: z.number(),
  failed: z.number(),
  waitingForPayout: z.number(),
  timedPayouts: z.number(),
  secondsToPayout: z.number(),
})

const summarySchema = figuresSchema.extend({ merchantId: z.string() })

const statisticsSchema = z.object({
  merchantId: z.string(),
  unit: z.enum(['DAY', 'WEEK', 'MONTH']),
  timeZone: z.string(),
  buckets: z.array(figuresSchema.extend({ start: z.string() })),
  total: figuresSchema,
})

const receivedSchema = z.object({
  payments: z.array(
    z.object({
      paymentId: z.number(),
      publicId: z.string().nullish(),
      orderId: z.string().nullable(),
      amount: z.number(),
      fee: z.number(),
      payout: z.number(),
      paymentStatus: z.string(),
      payoutReturned: z.boolean().optional(),
      unpaidReason: z.string().nullable(),
      requestedAt: z.string(),
      refundedAmount: z.number(),
      refundableAmount: z.number(),
    }),
  ),
  nextBefore: z.number().nullable(),
})

const payoutsSchema = z.object({
  payouts: z.array(
    z.object({
      payoutId: z.number().nullable(),
      publicId: z.string().nullish(),
      requestId: z.string().optional(),
      amount: z.number(),
      bankName: z.string().nullable(),
      bankAccountNumber: z.string().nullable(),
      payoutStatus: z.string(),
      notPaidReason: z.string().nullable(),
      returned: z.boolean().optional(),
      refusalCode: z.string().nullable(),
      requestedAt: z.string(),
      answeredAt: z.string().nullable(),
      paymentCount: z.number().optional(),
      payments: z.array(z.object({ paymentId: z.number(), publicId: z.string().nullish(), attempt: z.number().nullable() })),
    }),
  ),
  nextBefore: z
    .union([z.number(), z.string()])
    .transform((mark) => String(mark))
    .nullable(),
})

const reconciliationSchema = z.object({
  status: z.string(),
  checkedAt: z.string().nullable(),
  since: z.string().nullable(),
})

const statementSchema = z.object({
  merchantId: z.string(),
  from: z.string(),
  to: z.string(),
  lines: z.array(
    z.object({
      kind: z.enum(['SALE', 'REFUND']),
      paymentId: z.number(),
      refundId: z.number().nullable(),
      at: z.string(),
      amount: z.number(),
      fee: z.number().nullable(),
      feeBack: z.number().nullable(),
      net: z.number(),
      orderId: z.string().nullish(),
    }),
  ),
  sales: z.number(),
  fees: z.number(),
  refunds: z.number(),
  feesBack: z.number(),
  net: z.number(),
})

const refundSchema = z.object({
  refundId: z.number(),
  publicId: z.string().nullish(),
  paymentId: z.number(),
  paymentPublicId: z.string().nullish(),
  orderId: z.string().nullish(),
  amount: z.number(),
  reason: z.string(),
  memo: z.string().nullable(),
  requesterKind: z.string(),
  refundStatus: z.string(),
  refusalReason: z.string().nullable(),
  approvalReason: z.string().nullable(),
  requestedAt: z.string(),
  concludedAt: z.string().nullable(),
})

const refundsSchema = z.object({ refunds: z.array(refundSchema), nextBefore: z.number().nullable() })

const refundControlsSchema = z.object({
  refundsEnabled: z.boolean(),
  dailyAmountLimit: z.number().nullable(),
  dailyCountLimit: z.number().nullable(),
})

const endpointSchema = z.object({
  endpointId: z.number(),
  url: z.string(),
  endpointStatus: z.string(),
  createdAt: z.string(),
  disabledAt: z.string().nullable(),
  previousSigningSecretValidUntil: z.string().nullable(),
})

const shownSecretSchema = endpointSchema.extend({ signingSecret: z.string() })

const deliveriesSchema = z.object({
  deliveries: z.array(
    z.object({
      deliveryId: z.number(),
      eventType: z.string(),
      refundId: z.number(),
      url: z.string(),
      deliveryStatus: z.string(),
      attempts: z.number(),
      lastStatusCode: z.number().nullable(),
      lastError: z.string().nullable(),
      createdAt: z.string(),
    }),
  ),
  nextBefore: z.number().nullable(),
})

const keySchema = z.object({
  keyId: z.number(),
  prefix: z.string(),
  scopes: z.array(z.string()),
  createdAt: z.string(),
  revokedAt: z.string().nullable(),
})

const shownKeySchema = keySchema.omit({ revokedAt: true }).extend({ key: z.string() })

export type PaidOut = z.output<typeof payoutsSchema>['payouts'][number]
export type Figures = z.output<typeof figuresSchema>
export type Statistics = z.output<typeof statisticsSchema>
export type Statement = z.output<typeof statementSchema>
export type Unit = Statistics['unit']
export type Period = { from: string; to: string }
export type PageAsked = { before?: number | null }
export type NewRefund = { paymentId: number; amount: number; reason: string; memo: string }
export type Change = { reasonCode: string; reason: string }
export const keyScopes = ['CHECKOUT', 'READ', 'REFUND', 'WEBHOOK'] as const

function merchantPath(merchantId: string) {
  return `/merchants/${encodeURIComponent(merchantId)}`
}

function query(values: Record<string, string | number | null | undefined>) {
  const search = new URLSearchParams()
  for (const [name, value] of Object.entries(values)) if (value !== null && value !== undefined) search.set(name, String(value))
  const text = search.toString()
  return text === '' ? '' : `?${text}`
}

export async function findMerchantOf(merchantId: string) {
  try {
    return parse(await request('payment', merchantPath(merchantId)), merchantSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

export function applyAsMerchant({ merchantId, ...application }: MerchantApplication) {
  return call('payment', `${merchantPath(merchantId)}/admission`, merchantSchema, { ...postJson(application), method: 'PUT' })
}

export function findSummary(merchantId: string, period: Period) {
  return call('payment', `${merchantPath(merchantId)}/payments/summary${query(period)}`, summarySchema)
}

export function findStatistics(merchantId: string, period: Period, unit: Unit, timeZone: string) {
  return call('payment', `${merchantPath(merchantId)}/statistics${query({ ...period, unit, timeZone })}`, statisticsSchema)
}

export type Received = z.output<typeof receivedSchema>['payments'][number]

export function findReceived(merchantId: string, period: Period | null, page: PageAsked & { orderId?: string | null }) {
  return call('payment', `${merchantPath(merchantId)}/payments${query({ ...period, before: page.before, orderId: page.orderId })}`, receivedSchema)
}

export async function findPaymentByPublicId(merchantId: string, publicId: string): Promise<Received | null> {
  const found = await call('payment', `${merchantPath(merchantId)}/payments${query({ publicId })}`, receivedSchema)
  return found.payments[0] ?? null
}

export async function findPaymentById(merchantId: string, paymentId: number): Promise<Received | null> {
  const found = await call('payment', `${merchantPath(merchantId)}/payments${query({ before: paymentId + 1, size: 1 })}`, receivedSchema)
  const payment = found.payments[0] ?? null
  return payment?.paymentId === paymentId ? payment : null
}

export function findPayouts(merchantId: string, period: Period, page: { before?: string | null }) {
  return call('payment', `${merchantPath(merchantId)}/payouts${query({ ...period, before: page.before })}`, payoutsSchema)
}

export function findReconciliation(merchantId: string) {
  return call('payment', `${merchantPath(merchantId)}/reconciliation`, reconciliationSchema)
}

export function findStatement(merchantId: string, period: Period) {
  return call('payment', `${merchantPath(merchantId)}/statement${query(period)}`, statementSchema)
}

export function findRefunds(merchantId: string, page: PageAsked) {
  return call('payment', `${merchantPath(merchantId)}/refunds${query({ before: page.before })}`, refundsSchema)
}

export function findRefundsOfPayment(paymentId: number) {
  return call('payment', `/payments/${String(paymentId)}/refunds`, refundsSchema)
}

export function findRefundControls(merchantId: string) {
  return call('payment', `${merchantPath(merchantId)}/refund-controls`, refundControlsSchema)
}

export function askRefund({ paymentId, amount, reason, memo }: NewRefund, idempotencyKey: string) {
  const sent = postJson(memo === '' ? { amount, reason } : { amount, reason, memo })
  return call('payment', `/payments/${String(paymentId)}/refunds`, refundSchema, {
    ...sent,
    headers: { ...(sent.headers as Record<string, string>), 'Idempotency-Key': idempotencyKey },
  })
}

export function findEndpoints(merchantId: string) {
  return call('payment', `${merchantPath(merchantId)}/webhook-endpoints`, z.object({ endpoints: z.array(endpointSchema) }))
}

export function addEndpoint(merchantId: string, url: string, change: Change) {
  return call('payment', `${merchantPath(merchantId)}/webhook-endpoints`, shownSecretSchema, postJson({ url, ...change }))
}

export function disableEndpoint(merchantId: string, endpointId: number, change: Change) {
  return call('payment', `${merchantPath(merchantId)}/webhook-endpoints/${String(endpointId)}/disable`, endpointSchema, postJson(change))
}

export function rotateSigningSecret(merchantId: string, endpointId: number, change: Change) {
  return call(
    'payment',
    `${merchantPath(merchantId)}/webhook-endpoints/${String(endpointId)}/rotate-signing-secret`,
    shownSecretSchema,
    postJson(change),
  )
}

export function findDeliveries(merchantId: string, page: PageAsked) {
  return call('payment', `${merchantPath(merchantId)}/webhook-deliveries${query({ before: page.before })}`, deliveriesSchema)
}

export function resendDelivery(merchantId: string, deliveryId: number, change: Change) {
  return call('payment', `${merchantPath(merchantId)}/webhook-deliveries/${String(deliveryId)}/resend`, z.unknown(), postJson(change))
}

export function findKeys(merchantId: string, page: PageAsked) {
  return call(
    'payment',
    `${merchantPath(merchantId)}/api-keys${query({ size: 50, before: page.before })}`,
    z.object({ keys: z.array(keySchema), nextBefore: z.number().nullable() }),
  )
}

export function issueKey(merchantId: string, scopes: readonly string[]) {
  return call('payment', `${merchantPath(merchantId)}/api-keys`, shownKeySchema, postJson({ scopes }))
}

export function revokeKey(merchantId: string, keyId: number) {
  return call('payment', `${merchantPath(merchantId)}/api-keys/${String(keyId)}`, keySchema, { method: 'DELETE' })
}

export function findKeyChanges(merchantId: string, page: PageAsked) {
  return call(
    'payment',
    `${merchantPath(merchantId)}/api-key-changes${query({ before: page.before })}`,
    z.object({
      changes: z.array(z.object({ changeId: z.number(), prefix: z.string(), action: z.string(), changedBy: z.string(), changedAt: z.string() })),
      nextBefore: z.number().nullable(),
    }),
  )
}
