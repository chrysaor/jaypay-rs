import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import { approvalSchema } from './approval'
import type { ReasonCode } from './remittanceReview'

export type Evidence = { reasonCode: ReasonCode; reason: string; reference: string }

function evidenceOf({ reasonCode, reason, reference }: Evidence) {
  return reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
}

const holdSchema = z.object({
  holdKey: z.string(),
  accountType: z.string(),
  accountOwner: z.string(),
  currency: z.string(),
  authorized: z.number(),
  captured: z.number(),
  released: z.number(),
  remaining: z.number(),
  status: z.string(),
  expiresAt: z.string(),
  openedAt: z.string(),
  openedBy: z.string(),
  pastItsTime: z.boolean(),
})

export type OpenHold = z.infer<typeof holdSchema>

export const holdAccountTypes = {
  WALLET: 'Wallets',
  MERCHANT_PAYABLES: 'Merchant payables',
} as const

export type HoldAccountType = keyof typeof holdAccountTypes

export function findOpenHolds(accountType: HoldAccountType | null, accountOwner: string) {
  const query = new URLSearchParams({
    ...(accountType ? { accountType } : {}),
    ...(accountOwner ? { accountOwner } : {}),
  }).toString()
  return call(
    'money',
    `/ledger/open-holds${query ? `?${query}` : ''}`,
    z.object({ holds: z.array(holdSchema), more: z.boolean() }),
  )
}

export function releaseHold({ holdKey, ...evidence }: Evidence & { holdKey: string }) {
  return call(
    'money',
    `/ledger/open-holds/${encodeURIComponent(holdKey)}/release`,
    z.object({ holdKey: z.string(), status: z.string(), released: z.number() }),
    postJson(evidenceOf(evidence)),
  )
}

export function recountWalletReserved({ membershipId, ...evidence }: Evidence & { membershipId: string }) {
  return call(
    'money',
    '/ledger/wallets/reserved/recount',
    z.object({ membershipId: z.string(), reservedBefore: z.number(), reservedAfter: z.number() }),
    postJson({ membershipId, ...evidenceOf(evidence) }),
  )
}

const entryNotPostedSchema = z.object({
  defectId: z.number(),
  entryKey: z.string(),
  reason: z.string(),
  metAt: z.string(),
  times: z.number(),
  firstAt: z.string(),
  lastAt: z.string(),
})

export type EntryNotPosted = z.infer<typeof entryNotPostedSchema>

export function findEntriesNotPosted() {
  return call(
    'money',
    '/ledger/entries-not-posted',
    z.object({ entries: z.array(entryNotPostedSchema), more: z.boolean() }),
  )
}

export function closeEntryNotPosted({ defectId, ...evidence }: Evidence & { defectId: number }) {
  return call(
    'money',
    `/ledger/entries-not-posted/${String(defectId)}/close`,
    z.object({ defectId: z.number() }),
    postJson(evidenceOf(evidence)),
  )
}

export const openItemAccounts = {
  BANK_TRANSFER_CLEARING: 'Bank transfers on their way',
  DIRECT_TOP_UP_CLEARING: 'Direct top-ups not yet seen at the bank',
  RECHARGE_SUSPENSE: 'Top-ups in suspense',
} as const

export type OpenItemAccount = keyof typeof openItemAccounts

const openItemSchema = z.object({
  accountType: z.string(),
  accountOwner: z.string(),
  currency: z.string(),
  amount: z.number(),
  openedAt: z.string(),
  ageSeconds: z.number(),
})

export type OpenItem = z.infer<typeof openItemSchema>

const openItemPageSchema = z.object({
  openItems: z.array(openItemSchema),
  nextAfter: z.string().nullable(),
  total: z.number(),
})

export function findOpenItems(account: OpenItemAccount, after: string | null) {
  const path = `/ledger/open-items?account=${account}&size=50${after ? `&after=${encodeURIComponent(after)}` : ''}`
  return call('money', path, openItemPageSchema)
}

const clearingSchema = z.object({
  balance: z.number(),
  items: z.number(),
  oldestItemAgeSeconds: z.number().nullable(),
})

const reconciliationSchema = z.object({
  difference: z.number(),
  unbalancedEntries: z.number(),
  directTopUpClearing: clearingSchema,
  bankTransferClearing: clearingSchema,
  mismatchedWalletCount: z.number(),
  mismatchedWallets: z.array(
    z.object({ membershipId: z.string(), walletBalance: z.number(), ledgerBalance: z.number() }),
  ),
  mismatchedReservedCount: z.number(),
  mismatchedReserved: z.array(z.object({ membershipId: z.string(), reserved: z.number(), openHolds: z.number() })),
  mismatchedAccountBalanceCount: z.number(),
  mismatchedAccountBalances: z.array(
    z.object({
      accountType: z.string(),
      accountOwner: z.string(),
      currency: z.string(),
      booked: z.number(),
      ledgerBalance: z.number(),
      reserved: z.number(),
      openHolds: z.number(),
    }),
  ),
})

export type Reconciliation = z.infer<typeof reconciliationSchema>

export function findReconciliation() {
  return call('money', '/ledger/reconciliation?freshness=strict', reconciliationSchema)
}

export function recountAccountBalance({
  accountType,
  accountOwner,
  currency,
  ...evidence
}: Evidence & { accountType: string; accountOwner: string; currency: string }) {
  return call(
    'money',
    '/ledger/account-balances/recount',
    z.object({ accountOwner: z.string(), bookedAfter: z.number(), reservedAfter: z.number() }),
    postJson({ accountType, accountOwner, currency, ...evidenceOf(evidence) }),
  )
}

export const ledgerAccounts = {
  WALLET: { label: 'Wallet', owner: 'Member number' },
  MERCHANT_PAYABLES: { label: 'Merchant payables', owner: 'Merchant number' },
  MERCHANT_RECEIVABLES: { label: 'Merchant receivables', owner: 'Merchant number' },
  MERCHANT_WRITE_OFF_EXPENSE: { label: 'Merchant write-off expense', owner: 'Merchant number' },
  FEE_REVENUE: { label: 'Fee revenue', owner: null },
  BANK: { label: 'Bank', owner: null },
  DIRECT_TOP_UP_CLEARING: { label: 'Direct top-ups not yet seen at the bank', owner: 'Entry key' },
  BANK_TRANSFER_CLEARING: { label: 'Bank transfers on their way', owner: 'Entry key' },
  RECHARGE_SUSPENSE: { label: 'Top-ups in suspense', owner: 'Request id' },
  PAID_AHEAD_OF_BANK: { label: 'Paid ahead of the bank', owner: 'Request id' },
  ADJUSTMENTS: { label: 'Adjustments', owner: null },
} as const

export const adjustmentAccounts = Object.entries(ledgerAccounts).filter(
  ([type]) => type !== 'MERCHANT_RECEIVABLES' && type !== 'MERCHANT_WRITE_OFF_EXPENSE',
)

export type LedgerAccount = keyof typeof ledgerAccounts

export type AdjustmentLine = { accountType: LedgerAccount; accountOwner: string; amount: number }

const adjustedSchema = z.union([
  z.object({ adjustmentId: z.number(), entryKey: z.string(), amount: z.number() }),
  approvalSchema,
])

export function recordAdjustment({
  requestId,
  incident,
  lines,
  ...evidence
}: Evidence & { requestId: string; incident: string; lines: AdjustmentLine[] }) {
  return call('money', '/ledger/adjustment-requests', adjustedSchema, postJson({ requestId, incident, lines, ...evidence }))
}
