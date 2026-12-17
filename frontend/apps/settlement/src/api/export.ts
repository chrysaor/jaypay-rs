import { call, download } from '@jaypay/api/client'
import { z } from 'zod'

export const exportRowLimit = 50000

const exportSchema = z.object({
  exportId: z.number(),
  staff: z.string(),
  role: z.string(),
  groups: z.string(),
  view: z.string(),
  list: z.string(),
  filter: z.string(),
  format: z.string(),
  memberIds: z.string(),
  outcome: z.string(),
  rows: z.number(),
  fileName: z.string().nullable(),
  exportedAt: z.string(),
})

export type Export = z.output<typeof exportSchema>

export const exportPaths = {
  payouts: '/settlement/payouts/export',
  unpaidPayments: '/settlement/unpaid-payments/export',
  merchantReconciliation: '/settlement/merchant-reconciliation/export',
  scheduleChanges: '/settlement/merchant-reconciliation/schedule/changes/export',
  merchantPayoutStops: '/settlement/payout-stop/merchants/export',
  approvals: '/settlement/approvals/export',
  refunds: '/settlement/refunds/export',
  negativeBalances: '/settlement/negative-balances/export',
  webhookDeliveries: '/settlement/webhook-deliveries/export',
  exports: '/settlement/exports/export',
} as const

export function withFilter(path: string, filter: Record<string, string>) {
  const chosen = Object.entries(filter).filter(([, value]) => value !== '')
  return chosen.length === 0 ? path : `${path}?${new URLSearchParams(chosen).toString()}`
}

export function exportCsv(path: string) {
  return download('payment', path)
}

export function findExports(before: number | null) {
  const page = before === null ? '' : `&before=${String(before)}`
  return call(
    'payment',
    `/settlement/exports?size=50${page}`,
    z.object({ exports: z.array(exportSchema), nextBefore: z.number().nullable() }),
  )
}
