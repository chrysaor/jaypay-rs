import { call } from '@jaypay/api/client'
import { z } from 'zod'

const copySchema = z.object({
  copy: z.string(),
  state: z.string(),
  copiedAt: z.string().nullable(),
  ageSeconds: z.number(),
  lastTriedAt: z.string().nullable(),
  nextTryAt: z.string().nullable(),
  failure: z.string().nullable(),
  tookMilliseconds: z.number().nullable(),
})

function reportOf<Row extends z.ZodType>(row: Row) {
  return z.object({
    copiedAt: z.string(),
    ageSeconds: z.number(),
    state: z.string(),
    copies: z.array(copySchema),
    from: z.string(),
    to: z.string(),
    truncated: z.boolean(),
    rows: z.array(row),
  })
}

const salesSchema = reportOf(
  z.object({
    merchantId: z.string(),
    day: z.string(),
    payments: z.number(),
    sales: z.number(),
    fees: z.number(),
    refunded: z.number(),
    feesGivenBack: z.number(),
    payouts: z.number(),
    paidOut: z.number(),
  }),
)

const settlementTimesSchema = reportOf(
  z.object({
    day: z.string(),
    payments: z.number(),
    totalSeconds: z.number(),
    medianSeconds: z.number(),
    p95Seconds: z.number(),
    longestSeconds: z.number(),
  }),
)

const payablesSchema = reportOf(z.object({ day: z.string(), change: z.number(), balance: z.number() }))

const failedPaymentsSchema = reportOf(
  z.object({
    merchantId: z.string(),
    day: z.string(),
    payments: z.number(),
    failed: z.number(),
    failedAmount: z.number(),
  }),
)

const byDomainSchema = reportOf(
  z.object({
    day: z.string(),
    domain: z.string(),
    entries: z.number(),
    amount: z.number(),
  }),
)

export type Copy = z.output<typeof copySchema>
export type Asked = { from: string; to: string; merchantId: string; domain: string }
export type AsOf = {
  copiedAt: string
  ageSeconds: number
  state: string
  copies: Copy[]
  truncated: boolean
}

function asked({ from, to, merchantId, domain }: Asked, withMerchant: boolean, withDomain = false) {
  const query = new URLSearchParams()
  if (from !== '') query.set('from', from)
  if (to !== '') query.set('to', to)
  if (withMerchant && merchantId !== '') query.set('merchantId', merchantId)
  if (withDomain && domain !== '') query.set('domain', domain)
  const text = query.toString()
  return text === '' ? '' : `?${text}`
}

export function findCopies() {
  return call(
    'payment',
    '/settlement/reports/copies',
    z.object({
      copiedEverySeconds: z.number(),
      behindAfterSeconds: z.number(),
      copies: z.array(copySchema),
    }),
  )
}

export function findSales(days: Asked) {
  return call('payment', `/settlement/reports/sales${asked(days, true)}`, salesSchema)
}

export function findSettlementTimes(days: Asked) {
  return call('payment', `/settlement/reports/settlement-times${asked(days, false)}`, settlementTimesSchema)
}

export function findPayables(days: Asked) {
  return call('payment', `/settlement/reports/payables${asked(days, true)}`, payablesSchema)
}

export function findFailedPayments(days: Asked) {
  return call('payment', `/settlement/reports/failed-payments${asked(days, true)}`, failedPaymentsSchema)
}

export function findByDomain(days: Asked) {
  return call('payment', `/settlement/reports/by-domain${asked(days, false, true)}`, byDomainSchema)
}
