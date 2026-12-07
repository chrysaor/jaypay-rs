import * as membershipShared from '@jaypay/api/membership'
import { fakeServer, type ReceivedRequest } from '@jaypay/api/testing'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import * as bankBalance from './bankBalance'
import * as bankStatement from './bankStatement'
import * as eventFlow from './eventFlow'
import * as lateWork from './lateWork'
import * as member from './member'
import * as membership from './membership'
import * as merchant from './merchant'
import * as money from './money'
import * as paymentReview from './paymentReview'
import * as payout from './payout'
import * as remittanceReview from './remittanceReview'
import * as review from './review'
import * as settlement from './settlement'

const screenCalls: Record<string, () => Promise<unknown>> = {
  findMembership: () => membershipShared.findMembership('12'),
  findMemberships: () => membership.findMemberships('Kim', 1),
  modifyMembership: () =>
    membership.modifyMembership({
      membershipId: '12',
      name: 'Kim',
      email: 'kim@example.com',
      address: 'Seoul',
      valid: true,
      corp: false,
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: '',
    }),
  findMembershipChanges: () => membership.findMembershipChanges('12'),
  findWallet: () => member.findWallet('12'),
  findBankAccount: () => member.findBankAccount('12'),
  findBankAccountChanges: () => member.findBankAccountChanges('12'),
  findTopUps: () => member.findTopUps('12'),
  findRemittances: () => member.findRemittances('12'),
  findPayments: () => member.findPayments('12'),
  findMerchant: () => merchant.findMerchant('12'),
  findMerchantChanges: () => merchant.findMerchantChanges('12'),
  findApiKeyChanges: () => merchant.findApiKeyChanges('12'),
  changeMerchant: () =>
    merchant.changeMerchant({
      merchantId: '12',
      feeRateBasisPoints: 300,
      merchantStatus: 'SUSPENDED',
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: '',
    }),
  aggregateMoneySum: () => money.aggregateMoneySum('Seoul'),
  queryMoneySum: () => money.queryMoneySum('Seoul'),
  findAwaitingSettlement: () => settlement.findAwaitingSettlement(),
  findReviews: () => review.findReviews(),
  findLateWork: () => lateWork.findLateWork(),
  findStatementRuns: () => bankStatement.findStatementRuns(),
  findStatementDifferences: () => bankStatement.findStatementDifferences(),
  findStatementRevisions: () => bankStatement.findStatementRevisions('2026-12-05'),
  findBalanceComparisons: () => bankBalance.findBalanceComparisons(),
  findBalanceDifferences: () => bankBalance.findBalanceDifferences(),
  findBalanceDifferenceChanges: () => bankBalance.findBalanceDifferenceChanges(4),
  actOnBalanceDifference: async () => {
    const evidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: 'FEE-1' }
    await bankBalance.actOnBalanceDifference({ ...evidence, differenceId: 4, action: 'investigate' }).catch(() => undefined)
    await bankBalance.actOnBalanceDifference({ ...evidence, differenceId: 4, action: 'resolve' })
  },
  findDifferenceChanges: () => bankStatement.findDifferenceChanges(7),
  actOnDifference: async () => {
    const evidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: 'BANK-1' }
    await bankStatement.actOnDifference({ ...evidence, differenceId: 7, action: 'investigate' }).catch(() => undefined)
    await bankStatement.actOnDifference({ ...evidence, differenceId: 7, action: 'resolve' })
  },
  actOnLateWork: async () => {
    const evidence = { reasonCode: 'SYSTEM_FAULT' as const, reason: 'Checked', reference: '' }
    await lateWork.actOnLateWork({ ...evidence, work: { deadlineId: 'd-1' } }).catch(() => undefined)
    await lateWork.actOnLateWork({ ...evidence, work: { messageId: 'm-1' } })
  },
  actOnReview: async () => {
    const evidence = { requestId: 'r-1', reasonCode: 'SYSTEM_FAULT' as const, reason: 'Checked', reference: '' }
    await review.actOnReview({ ...evidence, action: 'ask-again' }).catch(() => undefined)
    await review.actOnReview({ ...evidence, action: 'REFUNDED' })
  },
  findRemittanceReviews: () => remittanceReview.findRemittanceReviews(),
  actOnRemittanceReview: async () => {
    const reason = { remittanceId: 'id-1', reasonCode: 'OTHER' as const, reason: 'Checked', reference: '' }
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'retry' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'refund' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'confirm-bank-mismatch' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'close-as-paid' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'close-as-not-paid' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'acknowledge-refunded-but-paid' })
  },
  findPaymentReviews: () => paymentReview.findPaymentReviews(),
  retryPaymentReview: () =>
    paymentReview.retryPaymentReview({ paymentId: 41, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findUnpaidPayments: () => payout.findUnpaidPayments(),
  findPayouts: () => payout.findPayouts('UNCONFIRMED'),
  actOnPayout: async () => {
    for (const action of payout.payoutActions) {
      await payout.actOnPayout({ payoutId: 5, action, reasonCode: 'OTHER', reason: 'Checked', reference: '' }).catch(() => undefined)
    }
  },
  settleAgain: () => payout.settleAgain({ paymentId: 41, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findReconcileSchedule: () => payout.findReconcileSchedule(),
  findReconcileScheduleChanges: () => payout.findReconcileScheduleChanges(),
  changeReconcileSchedule: () =>
    payout.changeReconcileSchedule({ everySeconds: 600, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findFlows: () => eventFlow.findFlows('FAILED', 'PAYMENT'),
  findFlow: () => eventFlow.findFlow('PAYMENT', 'r-1'),
}

const labels = ['flowTypeLabel', 'formatGap', 'stepLabel']

const routesWithoutAScreenYet = [
  'GET /merchants/[0-9]+/payments',
  'GET /merchants/[0-9]+/payments/summary',
  'GET /merchants/[0-9]+/payouts',
  'GET /merchants/[0-9]+/reconciliation',
  'GET /settlement/payout-stop',
  'GET /settlement/merchant-reconciliation',
  'POST /settlement/merchant-reconciliation/[0-9]+/reconcile-again',
  'POST /settlement/payout-stop/lift',
]

type Route = { key: string; role: string; pattern: RegExp }

function routes(): Route[] {
  const values = readFileSync(resolve(import.meta.dirname, '../../../../../deploy/charts/gateway/values.yaml'), 'utf8')
  const admin = /^adminConsole:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
  return [...admin.matchAll(/^ {4}- \{ role: ([a-z]+), service: ([a-z-]+), method: ([A-Z]+), path: "?([^",}]+)"? \}/gm)].map(
    ([, role = '', service = '', method = '', path = '']) => ({
      key: `${method} ${path}`,
      role,
      pattern: new RegExp(`^${method} /api/${service}${path}$`),
    }),
  )
}

function functionsOf(...modules: object[]) {
  return modules.flatMap((module) => Object.entries(module).filter(([, value]) => typeof value === 'function').map(([name]) => name))
}

async function screenRequests() {
  const received: ReceivedRequest[] = fakeServer({ body: {} })
  for (const call of Object.values(screenCalls)) await call().catch(() => undefined)
  return received.map((request) => `${request.method} ${request.url.split('?')[0] ?? ''}`)
}

describe('the admin console routes of the gateway', () => {
  it('lists every API call the screens make', () => {
    const apiCalls = functionsOf(bankBalance, bankStatement, eventFlow, lateWork, member, membership, membershipShared, merchant, money, paymentReview, payout, remittanceReview, review, settlement).filter(
      (name) => !labels.includes(name),
    )
    expect(Object.keys(screenCalls).sort()).toEqual(apiCalls.sort())
  })

  it('has exactly one route for each screen request', async () => {
    const table = routes()
    for (const request of await screenRequests()) {
      const matched = table.filter((route) => route.pattern.test(request))
      expect(matched.length, request).toBe(1)
    }
  })

  it('has no route the screens do not request', async () => {
    const requests = await screenRequests()
    const unused = routes().filter((route) => !requests.some((request) => route.pattern.test(request)))
    expect(unused.map((route) => route.key)).toEqual(routesWithoutAScreenYet)
  })

  it('lets every staff role read, only an operator or an admin change a member, a merchant or the reconciliation schedule, act on a review or reconcile a merchant again, and only an admin lift the payout stop', () => {
    const table = routes()
    expect(table.length).toBeGreaterThan(0)
    expect(table.filter((route) => route.role !== 'viewer').map((route) => `${route.role} ${route.key}`)).toEqual([
      'operator PUT /memberships/[^/]+',
      'operator POST /banking/statement-reconciliation/differences/[0-9]+/investigate',
      'operator POST /banking/statement-reconciliation/differences/[0-9]+/resolve',
      'operator POST /money/reviews/[^/]+/ask-again',
      'operator POST /money/reviews/[^/]+/resolve',
      'operator POST /money/late-work/deadlines/[^/]+/run-again',
      'operator POST /money/late-work/messages/[^/]+/cancel',
      'operator POST /ledger/bank-balance/differences/[0-9]+/investigate',
      'operator POST /ledger/bank-balance/differences/[0-9]+/resolve',
      'operator POST /remittance/reviews/[^/]+/retry',
      'operator POST /remittance/reviews/[^/]+/refund',
      'operator POST /remittance/reviews/[^/]+/confirm-bank-mismatch',
      'operator POST /remittance/reviews/[^/]+/close-as-paid',
      'operator POST /remittance/reviews/[^/]+/close-as-not-paid',
      'operator POST /remittance/reviews/[^/]+/acknowledge-refunded-but-paid',
      'operator POST /payment/reviews/[0-9]+/retry',
      'operator PUT /merchants/[0-9]+',
      'operator POST /settlement/payouts/[0-9]+/ask-again',
      'operator POST /settlement/payouts/[0-9]+/new-attempt',
      'operator POST /settlement/payouts/[0-9]+/acknowledge',
      'operator POST /settlement/payouts/[0-9]+/acknowledge-closed-but-paid',
      'operator POST /settlement/payouts/[0-9]+/close-as-paid',
      'operator POST /settlement/payouts/[0-9]+/close-as-not-paid',
      'operator POST /settlement/unpaid-payments/[0-9]+/settle-again',
      'operator POST /settlement/merchant-reconciliation/[0-9]+/reconcile-again',
      'operator PUT /settlement/merchant-reconciliation/schedule',
      'admin POST /settlement/payout-stop/lift',
    ])
  })
})
