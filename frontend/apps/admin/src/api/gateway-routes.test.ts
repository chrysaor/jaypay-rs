import * as membershipShared from '@jaypay/api/membership'
import { fakeServer, type ReceivedRequest } from '@jaypay/api/testing'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import * as approval from './approval'
import * as bankBalance from './bankBalance'
import * as bankStatement from './bankStatement'
import * as checkpoint from './checkpoint'
import * as directTopUp from './directTopUp'
import * as eventFlow from './eventFlow'
import * as ledger from './ledger'
import * as ledgerCheck from './ledgerCheck'
import * as member from './member'
import * as membership from './membership'
import * as merchant from './merchant'
import * as money from './money'
import * as parked from './parked'
import * as paymentLedgerCheck from './paymentLedgerCheck'
import * as paymentReview from './paymentReview'
import * as payoutBatches from './payoutBatches'
import * as remittanceLedgerCheck from './remittanceLedgerCheck'
import * as remittanceReview from './remittanceReview'
import * as scheduledJobs from './scheduledJobs'
import * as settlement from './settlement'
import * as topUpReview from './topUpReview'

const ledgerFinding: ledgerCheck.LedgerFinding = {
  findingId: 7,
  requestId: 'r-1',
  kind: 'MISSING',
  state: 'OPEN',
  passesSeen: 1,
  firstPassId: 1,
  lastPassId: 1,
  firstSeenAt: '2026-12-22T01:00:00.000Z',
  lastSeenAt: '2026-12-22T01:00:00.000Z',
  walletService: 'Credited',
  ledger: 'NOTHING',
  lastAction: null,
}

const remittanceLedgerFinding: remittanceLedgerCheck.RemittanceLedgerFinding = {
  findingId: 11,
  namedId: 'r-1',
  kind: 'MISSING',
  state: 'OPEN',
  passesSeen: 1,
  firstPassId: 1,
  lastPassId: 1,
  firstSeenAt: '2026-12-22T01:00:00.000Z',
  lastSeenAt: '2026-12-22T01:00:00.000Z',
  remittanceService: 'COMPLETED',
  ledger: 'NOTHING',
  lastAction: null,
}

const paymentLedgerFinding: paymentLedgerCheck.PaymentLedgerFinding = {
  findingId: 9,
  paymentId: 41,
  refundId: null,
  entryKey: null,
  postingXid: null,
  kind: 'DEBIT_DIFFERS',
  state: 'OPEN',
  passesSeen: 1,
  firstPassId: 1,
  lastPassId: 1,
  firstSeenAt: '2026-12-22T01:00:00.000Z',
  lastSeenAt: '2026-12-22T01:00:00.000Z',
  paymentService: 'PAID, price 600',
  ledger: 'DEBITED, price 500',
  lastAction: null,
}

const jobName = 'check-of-something'
const jobEvidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: '', requestKey: crypto.randomUUID() }

const screenCalls: Record<string, () => Promise<unknown>> = {
  findApprovals: async () => {
    for (const place of ['money', 'remittance', 'wallet'] as const) await approval.findApprovals(place, null).catch(() => undefined)
  },
  decideApproval: async () => {
    const evidence = { approvalId: 3, reasonCode: 'OTHER' as const, reason: 'Checked', reference: '' }
    for (const place of ['money', 'remittance', 'wallet'] as const) {
      for (const decision of ['approve', 'approve-as-admin', 'refuse', 'cancel'] as const) {
        await approval.decideApproval({ ...evidence, place, decision }).catch(() => undefined)
      }
    }
  },
  findBatches: () => payoutBatches.findBatches(true, null),
  findBatch: () => payoutBatches.findBatch('01934c4e-0000-7000-8000-000000000001'),
  findRechecks: () => payoutBatches.findRechecks('01934c4e-0000-7000-8000-000000000001', null),
  recheckBatch: () => payoutBatches.recheckBatch('01934c4e-0000-7000-8000-000000000001', jobEvidence),
  askHoldRelease: () => payoutBatches.askHoldRelease('01934c4e-0000-7000-8000-000000000001', jobEvidence),
  findHolds: () => payoutBatches.findHolds('01934c4e-0000-7000-8000-000000000001', null),
  findCancelRequests: () => payoutBatches.findCancelRequests('01934c4e-0000-7000-8000-000000000001'),
  askToCancel: () => payoutBatches.askToCancel('01934c4e-0000-7000-8000-000000000001', { reasonCode: 'OTHER', reason: 'r', reference: '' }),
  findBatchPayments: () => payoutBatches.findBatchPayments('01934c4e-0000-7000-8000-000000000001', null),
  findMerchantWaits: () => payoutBatches.findMerchantWaits(true, null),
  findSettlements: () => payoutBatches.findSettlements(['01934c4e-0000-7000-8000-000000000001']),
  findTopUpReviews: () => topUpReview.findTopUpReviews(null),
  investigateTopUp: () => topUpReview.investigateTopUp('w-1'),
  actOnTopUp: async () => {
    for (const action of ['ASK_AGAIN', 'CHARGED', 'REFUNDED'] as const) {
      await topUpReview
        .actOnTopUp({ requestId: 'w-1', action, reasonCode: 'OTHER', reason: 'Checked', reference: 'BANK-1' })
        .catch(() => undefined)
    }
  },
  findMembership: () => membershipShared.findMembership('12'),
  findMemberships: () => membership.findMemberships('Kim', 1),
  modifyMembership: () =>
    membership.modifyMembership({
      membershipId: '12',
      name: 'Kim',
      email: 'kim@example.com',
      address: 'Seoul',
      corp: false,
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: '',
    }),
  findMembershipChanges: () => membership.findMembershipChanges('12', null),
  findPendingAccounts: () => membership.findPendingAccounts(null),
  checkPendingAccountAgain: () =>
    membership.checkPendingAccountAgain({ membershipId: '12', reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findWallet: () => member.findWallet('12'),
  findBankAccount: () => member.findBankAccount('12'),
  findBankAccountChanges: () => member.findBankAccountChanges('12', null),
  findTopUps: () => member.findTopUps('12', null),
  findRemittances: () => member.findRemittances('12', null),
  findPayments: () => member.findPayments('12', null),
  findMerchant: () => merchant.findMerchant('12'),
  findMerchantChanges: () => merchant.findMerchantChanges('12', null),
  findApiKeyChanges: () => merchant.findApiKeyChanges('12', null),
  changeMerchant: () =>
    merchant.changeMerchant({
      merchantId: '12',
      feeRateBasisPoints: 300,
      merchantStatus: 'SUSPENDED',
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: '',
    }),
  findApiKeys: () => merchant.findApiKeys('12', null),
  revokeApiKey: () => merchant.revokeApiKey({ merchantId: '12', keyId: 3, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  aggregateMoneySum: () => money.aggregateMoneySum('Seoul'),
  queryMoneySum: () => money.queryMoneySum('Seoul'),
  findWaitingRecharges: () => money.findWaitingRecharges(null),
  closeWaitingRecharge: () =>
    money.closeWaitingRecharge({ messageId: '0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11', reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findAwaitingSettlement: () => settlement.findAwaitingSettlement(null),
  findStatementRuns: () => bankStatement.findStatementRuns(null),
  findStatementDifferences: () => bankStatement.findStatementDifferences(null),
  findStatementRevisions: () => bankStatement.findStatementRevisions('2026-12-05'),
  findBalanceComparisons: () => bankBalance.findBalanceComparisons(null),
  findBalanceDifferences: () => bankBalance.findBalanceDifferences(null),
  findBalanceDifferenceChanges: () => bankBalance.findBalanceDifferenceChanges(4),
  actOnBalanceDifference: async () => {
    const evidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: 'FEE-1' }
    await bankBalance.actOnBalanceDifference({ ...evidence, differenceId: 4, action: 'investigate' }).catch(() => undefined)
    await bankBalance.actOnBalanceDifference({ ...evidence, differenceId: 4, action: 'resolve' })
  },
  findCheckpoint: () => checkpoint.findCheckpoint(null),
  findOwedWorks: () => checkpoint.findOwedWorks(null),
  takeCheckpointStep: async () => {
    const asked = { requestId: crypto.randomUUID(), revision: 1, reason: 'Checked' }
    const steps: checkpoint.CheckpointStep[] = [
      { step: 'approve', candidateId: 3 },
      { step: 'record', findingIds: [1], event: 'REPORTED', trackedAt: 'INC-1' },
      { step: 'dispose', repairId: 2, disposition: 'Read again' },
      { step: 'restart' },
      { step: 'end', obligationId: 4 },
    ]
    for (const step of steps) await checkpoint.takeCheckpointStep(step, asked).catch(() => undefined)
  },
  findDifferenceChanges: () => bankStatement.findDifferenceChanges(7),
  actOnDifference: async () => {
    const evidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: 'BANK-1' }
    await bankStatement.actOnDifference({ ...evidence, differenceId: 7, action: 'investigate' }).catch(() => undefined)
    await bankStatement.actOnDifference({ ...evidence, differenceId: 7, action: 'resolve' })
  },
  findOpenDirectTopUps: () => directTopUp.findOpenDirectTopUps(null),
  settleDirectTopUp: () =>
    directTopUp.settleDirectTopUp({
      requestId: 'r-1',
      outcome: 'WRITTEN_OFF',
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: 'statement line 4',
    }),
  findRemittanceReviews: () => remittanceReview.findRemittanceReviews(null),
  actOnRemittanceReview: async () => {
    const reason = { remittanceId: 'id-1', reasonCode: 'OTHER' as const, reason: 'Checked', reference: '' }
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'retry' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'refund' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'confirm-bank-mismatch' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'close-as-paid' }).catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'close-as-not-paid' }).catch(() => undefined)
    await remittanceReview
      .actOnRemittanceReview({ ...reason, action: 'acknowledge-refunded-but-paid' })
      .catch(() => undefined)
    await remittanceReview.actOnRemittanceReview({ ...reason, action: 'close-refused-refund' })
  },
  findPaymentReviews: () => paymentReview.findPaymentReviews(null),
  retryPaymentReview: () =>
    paymentReview.retryPaymentReview({ paymentId: 41, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  closePaymentReview: () =>
    paymentReview.closePaymentReview({ paymentId: 41, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findParkedRecords: async () => {
    for (const place of ['money-query', 'event-flow'] as const) await parked.findParkedRecords(place, null).catch(() => undefined)
  },
  endParkedRecord: async () => {
    const record = { topic: 'jaypay.wallet.recharged', partition: 2, offset: 41, reasonCode: 'OTHER' as const, reason: 'Checked', reference: '' }
    for (const place of ['money-query', 'event-flow'] as const) {
      for (const ending of ['process-again', 'close'] as const) await parked.endParkedRecord({ ...record, place, ending }).catch(() => undefined)
    }
  },
  findFlows: () => eventFlow.findFlows({ status: 'FAILED', flowType: 'PAYMENT', q: '', before: null }),
  findOpenHolds: () => ledger.findOpenHolds('WALLET', '12'),
  releaseHold: () => ledger.releaseHold({ holdKey: 'payment:r-1', reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  recountWalletReserved: () =>
    ledger.recountWalletReserved({ membershipId: '12', reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findEntriesNotPosted: () => ledger.findEntriesNotPosted(),
  closeEntryNotPosted: () => ledger.closeEntryNotPosted({ defectId: 9, reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findOpenItems: () => ledger.findOpenItems('RECHARGE_SUSPENSE', null),
  findReconciliation: () => ledger.findReconciliation(),
  recountAccountBalance: () =>
    ledger.recountAccountBalance({
      accountType: 'MERCHANT_PAYABLES',
      accountOwner: '71',
      currency: 'KRW',
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: '',
    }),
  recordAdjustment: () =>
    ledger.recordAdjustment({
      requestId: '0194f5a0-0000-7000-8000-000000000001',
      incident: 'INC-1',
      lines: [
        { accountType: 'BANK', accountOwner: '', amount: 1 },
        { accountType: 'ADJUSTMENTS', accountOwner: '', amount: -1 },
      ],
      reasonCode: 'OTHER',
      reason: 'Checked',
      reference: 'INC-1',
    }),
  findLedgerPasses: () => ledgerCheck.findLedgerPasses(null),
  findLedgerFindings: () => ledgerCheck.findLedgerFindings('open', null),
  findFindingActions: () => ledgerCheck.findFindingActions(7, null),
  acceptFinding: () => ledgerCheck.acceptFinding(ledgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: 'INC-1' }),
  withdrawAcceptance: () => ledgerCheck.withdrawAcceptance(ledgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findPaymentLedgerPasses: () => paymentLedgerCheck.findPaymentLedgerPasses(null),
  findPaymentLedgerFindings: () => paymentLedgerCheck.findPaymentLedgerFindings('open', null),
  findPaymentFindingActions: () => paymentLedgerCheck.findPaymentFindingActions(9, null),
  acceptPaymentFinding: () =>
    paymentLedgerCheck.acceptPaymentFinding(paymentLedgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: 'INC-1' }),
  withdrawPaymentAcceptance: () =>
    paymentLedgerCheck.withdrawPaymentAcceptance(paymentLedgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findRemittanceLedgerPasses: () => remittanceLedgerCheck.findRemittanceLedgerPasses(null),
  findRemittanceLedgerFindings: () => remittanceLedgerCheck.findRemittanceLedgerFindings('open', null),
  findRemittanceFindingActions: () => remittanceLedgerCheck.findRemittanceFindingActions(11, null),
  acceptRemittanceFinding: () =>
    remittanceLedgerCheck.acceptRemittanceFinding(remittanceLedgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: 'INC-1' }),
  withdrawRemittanceAcceptance: () =>
    remittanceLedgerCheck.withdrawRemittanceAcceptance(remittanceLedgerFinding, { reasonCode: 'OTHER', reason: 'Checked', reference: '' }),
  findFlow: () => eventFlow.findFlow('PAYMENT', 'r-1'),
  findJobs: async () => {
    for (const place of scheduledJobs.jobPlaces) await scheduledJobs.findJobs(place).catch(() => undefined)
  },
  findJobChanges: async () => {
    for (const place of scheduledJobs.jobPlaces) await scheduledJobs.findJobChanges(place, jobName, null).catch(() => undefined)
  },
  pauseJob: async () => {
    for (const place of scheduledJobs.jobPlaces) {
      await scheduledJobs.pauseJob(place, jobName, { ...jobEvidence, until: '2026-12-27T00:00:00Z' }).catch(() => undefined)
    }
  },
  resumeJob: async () => {
    for (const place of scheduledJobs.jobPlaces) await scheduledJobs.resumeJob(place, jobName, jobEvidence).catch(() => undefined)
  },
  runJobNow: async () => {
    for (const place of scheduledJobs.jobPlaces) await scheduledJobs.runJobNow(place, jobName, jobEvidence).catch(() => undefined)
  },
}

const labels = ['actionsOn', 'allowedByRefund', 'chargeConfirmed', 'flowTypeLabel', 'formatGap', 'isApproval', 'stepLabel', 'waitingFor', 'whyTopUpWaits']

const routesWithoutAScreenYet = [
  'GET /memberships/members-of-before/bank-account-checks',
  'POST /memberships/members-of-before/bank-account-checks',
  'GET /banking/jobs/[a-z-]+',
  'GET /banking/old-payout-sender/transfers',
  'GET /money/jobs/[a-z-]+',
  'GET /ledger/cash-reconciliation/days',
  'GET /ledger/cash-reconciliation/items',
  'GET /wallet/jobs/[a-z-]+',
  'GET /remittance/jobs/[a-z-]+',
  'GET /money/query/jobs/[a-z-]+',
  'GET /payment/jobs/[a-z-]+',
  'GET /payment/payout-accounts/preview',
  'POST /payment/payout-accounts/seed',
  'GET /payment/old-payouts/preview',
  'GET /payment/old-payouts/forecast',
  'GET /payment/old-payouts/closure',
  'POST /payment/old-payouts/closure',
  'POST /payment/old-payouts/[0-9]+/handover',
  'PUT /merchants/[0-9]+/admission',
  'GET /merchants/[0-9]+/payments',
  'GET /merchants/[0-9]+/payments/summary',
  'GET /merchants/[0-9]+/payouts',
  'GET /merchants/[0-9]+/reconciliation',
  'GET /payments/[0-9]+/refunds',
  'POST /payments/[0-9]+/refunds',
  'GET /merchants/[0-9]+/refunds',
  'GET /merchants/[0-9]+/refund-controls',
  'PUT /merchants/[0-9]+/refund-controls',
  'GET /merchants/[0-9]+/refund-controls/changes',
  'GET /merchants/[0-9]+/webhook-endpoints',
  'POST /merchants/[0-9]+/webhook-endpoints/[0-9]+/disable',
  'GET /merchants/[0-9]+/webhook-endpoints/[0-9]+/changes',
  'GET /merchants/[0-9]+/webhook-deliveries',
  'GET /merchants/[0-9]+/statement',
]

type Route = { key: string; role: string; roles: boolean; pattern: RegExp }

function routes(): Route[] {
  const values = readFileSync(resolve(import.meta.dirname, '../../../../../deploy/charts/gateway/values.yaml'), 'utf8')
  const admin = /^adminConsole:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
  return [...admin.matchAll(/^ {4}- \{ role: ([a-z]+), service: ([a-z-]+), (?:moved: [a-z-]+, )?method: ([A-Z]+), path: "?([^",}]+)"?(, roles: true)? \}/gm)].map(
    ([, role = '', service = '', method = '', path = '', roles]) => ({
      key: `${method} ${path}`,
      role,
      roles: roles !== undefined,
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
    const apiCalls = functionsOf(approval, bankBalance, bankStatement, checkpoint, directTopUp, eventFlow, ledger, ledgerCheck, member, membership, membershipShared, merchant, money, parked, paymentLedgerCheck, paymentReview, payoutBatches, remittanceLedgerCheck, remittanceReview, scheduledJobs, settlement, topUpReview).filter(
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

  it('lets every staff role read, only an admin count or turn off the members of before without a confirmed bank account, only an operator or an admin change a member or a merchant, act on a review, control the refunds of a merchant, refund a payment, disable the webhook endpoint of a merchant, revoke an API key of a merchant, adjust the ledger, have a stopped payout batch checked again, ask for the release of the holds of a payout batch, ask the bank to cancel the transfer of a payout batch, accept a finding of the check of the top-ups, of the remittances or of the payments against the ledger or withdraw that, or approve, refuse or cancel an action on money, only an admin approve as admin, only an operator or an admin resume a scheduled job or ask for a run of it, only an admin pause one, only an operator or an admin approve a candidate of the checkpoint of the bank balance, only an admin take the other steps on it, only an admin read or take a step of the cutover of the payouts, and nothing of the settlement site', () => {
    const table = routes()
    expect(table.length).toBeGreaterThan(0)
    expect(table.filter((route) => route.key.includes(' /settlement/'))).toEqual([])
    expect(table.filter((route) => route.role !== 'viewer').map((route) => `${route.role} ${route.key}`)).toEqual([
      'operator PUT /memberships/[^/]+',
      'operator POST /memberships/pending-accounts/[0-9]+/check-again',
      'admin GET /memberships/members-of-before/bank-account-checks',
      'admin POST /memberships/members-of-before/bank-account-checks',
      'operator POST /banking/statement-reconciliation/differences/[0-9]+/investigate',
      'operator POST /banking/statement-reconciliation/differences/[0-9]+/resolve',
      'admin POST /banking/jobs/[a-z-]+/pause',
      'operator POST /banking/jobs/[a-z-]+/resume',
      'operator POST /banking/jobs/[a-z-]+/run-now',
      'operator POST /banking/payout-batches/[0-9a-f-]+/cancel-requests',
      'admin GET /banking/old-payout-sender/transfers',
      'operator POST /ledger/adjustment-requests',
      'operator POST /ledger/clearing/direct-top-ups/[^/]+/settle',
      'operator POST /ledger/payout-progress/batches/[0-9a-f-]+/recheck',
      'operator POST /ledger/payout-progress/batches/[0-9a-f-]+/hold-release',
      'operator POST /ledger/entries-not-posted/[0-9]+/close',
      'operator POST /ledger/open-holds/[^/]+/release',
      'operator POST /ledger/wallets/reserved/recount',
      'operator POST /ledger/account-balances/recount',
      'operator POST /money/approvals/[0-9]+/approve',
      'admin POST /money/approvals/[0-9]+/approve-as-admin',
      'operator POST /money/approvals/[0-9]+/refuse',
      'operator POST /money/approvals/[0-9]+/cancel',
      'admin POST /money/jobs/[a-z-]+/pause',
      'operator POST /money/jobs/[a-z-]+/resume',
      'operator POST /money/jobs/[a-z-]+/run-now',
      'operator POST /ledger/bank-balance/differences/[0-9]+/investigate',
      'operator POST /ledger/bank-balance/differences/[0-9]+/resolve',
      'operator POST /ledger/bank-balance/checkpoints/candidates/[0-9]+/approval',
      'admin POST /ledger/bank-balance/integrity-findings/events',
      'admin POST /ledger/bank-balance/checkpoints/repairs/[0-9]+/disposition',
      'admin POST /ledger/bank-balance/checkpoints/restart',
      'admin POST /ledger/bank-balance/coverage-obligations/[0-9]+/end',
      'operator POST /wallet/reviews/[^/]+/ask-again',
      'operator POST /wallet/reviews/[^/]+/resolve',
      'operator POST /wallet/ledger-findings/[0-9]+/accept',
      'operator POST /wallet/ledger-findings/[0-9]+/withdraw',
      'admin POST /wallet/jobs/[a-z-]+/pause',
      'operator POST /wallet/jobs/[a-z-]+/resume',
      'operator POST /wallet/jobs/[a-z-]+/run-now',
      'operator POST /wallet/approvals/[0-9]+/approve',
      'admin POST /wallet/approvals/[0-9]+/approve-as-admin',
      'operator POST /wallet/approvals/[0-9]+/refuse',
      'operator POST /wallet/approvals/[0-9]+/cancel',
      'operator POST /remittance/reviews/[^/]+/retry',
      'operator POST /remittance/reviews/[^/]+/refund',
      'operator POST /remittance/reviews/[^/]+/confirm-bank-mismatch',
      'operator POST /remittance/reviews/[^/]+/close-as-paid',
      'operator POST /remittance/reviews/[^/]+/close-as-not-paid',
      'operator POST /remittance/reviews/[^/]+/acknowledge-refunded-but-paid',
      'operator POST /remittance/reviews/[^/]+/close-refused-refund',
      'operator POST /remittance/ledger-findings/[0-9]+/accept',
      'operator POST /remittance/ledger-findings/[0-9]+/withdraw',
      'admin POST /remittance/jobs/[a-z-]+/pause',
      'operator POST /remittance/jobs/[a-z-]+/resume',
      'operator POST /remittance/jobs/[a-z-]+/run-now',
      'operator POST /remittance/approvals/[0-9]+/approve',
      'admin POST /remittance/approvals/[0-9]+/approve-as-admin',
      'operator POST /remittance/approvals/[0-9]+/refuse',
      'operator POST /remittance/approvals/[0-9]+/cancel',
      'operator POST /money/query/recharges-waiting-for-address/[0-9a-f-]+/close',
      'operator POST /money/query/parked-records/[a-z.-]+/[0-9]+/[0-9]+/process-again',
      'operator POST /money/query/parked-records/[a-z.-]+/[0-9]+/[0-9]+/close',
      'admin POST /money/query/jobs/[a-z-]+/pause',
      'operator POST /money/query/jobs/[a-z-]+/resume',
      'operator POST /money/query/jobs/[a-z-]+/run-now',
      'operator POST /payment/reviews/[0-9]+/retry',
      'operator POST /payment/reviews/[0-9]+/close',
      'operator POST /payment/ledger-findings/[0-9]+/accept',
      'operator POST /payment/ledger-findings/[0-9]+/withdraw',
      'admin POST /payment/jobs/[a-z-]+/pause',
      'operator POST /payment/jobs/[a-z-]+/resume',
      'operator POST /payment/jobs/[a-z-]+/run-now',
      'admin GET /payment/payout-accounts/preview',
      'admin POST /payment/payout-accounts/seed',
      'admin GET /payment/old-payouts/preview',
      'admin GET /payment/old-payouts/forecast',
      'admin GET /payment/old-payouts/closure',
      'admin POST /payment/old-payouts/closure',
      'admin POST /payment/old-payouts/[0-9]+/handover',
      'operator PUT /merchants/[0-9]+',
      'operator PUT /merchants/[0-9]+/admission',
      'operator DELETE /merchants/[0-9]+/api-keys/[0-9]+',
      'operator POST /payments/[0-9]+/refunds',
      'operator PUT /merchants/[0-9]+/refund-controls',
      'operator POST /merchants/[0-9]+/webhook-endpoints/[0-9]+/disable',
      'operator POST /flows/parked-records/[a-z.-]+/[0-9]+/[0-9]+/process-again',
      'operator POST /flows/parked-records/[a-z.-]+/[0-9]+/[0-9]+/close',
    ])
  })

  it('passes the roles of the staff member only on the steps on the checkpoint of the bank balance, whose role money-service checks again, and on the steps of the cutover of the payouts, for which payment-service asks for settlement-admin', () => {
    expect(routes().filter((route) => route.roles).map((route) => `${route.role} ${route.key}`)).toEqual([
      'operator POST /ledger/bank-balance/checkpoints/candidates/[0-9]+/approval',
      'admin POST /ledger/bank-balance/integrity-findings/events',
      'admin POST /ledger/bank-balance/checkpoints/repairs/[0-9]+/disposition',
      'admin POST /ledger/bank-balance/checkpoints/restart',
      'admin POST /ledger/bank-balance/coverage-obligations/[0-9]+/end',
      'admin POST /payment/payout-accounts/seed',
      'admin POST /payment/old-payouts/closure',
      'admin POST /payment/old-payouts/[0-9]+/handover',
    ])
  })
})
