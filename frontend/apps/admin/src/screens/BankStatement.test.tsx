import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const differencesRoute = 'GET /api/banking/banking/statement-reconciliation/differences'
const runsRoute = 'GET /api/banking/banking/statement-reconciliation/runs'
const investigateRoute = 'POST /api/banking/banking/statement-reconciliation/differences/7/investigate'
const resolveRoute = 'POST /api/banking/banking/statement-reconciliation/differences/7/resolve'
const changesRoute = 'GET /api/banking/banking/statement-reconciliation/differences/7/changes'

const difference = {
  differenceId: 7,
  requestId: 'r-7',
  kind: 'ONLY_AT_THE_BANK',
  state: 'OPEN',
  day: '2026-12-05',
  ourStatus: 'FAILED',
  ourAmount: -600,
  bankAmount: -600,
  bankLines: 1,
  revision: 1,
  followsDifferenceId: null,
  foundAt: '2026-12-06T21:00:00.000Z',
  resolution: null,
  resolvedAt: null,
}

const run = {
  runId: 3,
  day: '2026-12-05',
  outcome: 'DIFFERENCES_FOUND',
  attempts: 1,
  matched: 12,
  differences: 1,
  firstTriedAt: '2026-12-06T21:00:00.000Z',
  lastTriedAt: '2026-12-06T21:00:00.000Z',
  reconciledAt: '2026-12-06T21:00:00.000Z',
  revision: 1,
  rechecks: 0,
  lastRecheckedAt: null,
}

describe('the bank statement', () => {
  test('lists the unresolved differences and the reconciled days, and a viewer has no action', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [differencesRoute]: { body: { differences: [difference], nextBefore: null } },
      [runsRoute]: {
        body: { runs: [run, { ...run, runId: 4, day: '2026-12-06', outcome: 'STATEMENT_NOT_ISSUED', reconciledAt: null }], nextBefore: null },
      },
    })
    renderApp('/bank-statement')

    const row = within(await screen.findByRole('row', { name: /r-7/ }))
    expect(row.getByText('Only at the bank')).toBeInTheDocument()
    expect(row.getByText('Open')).toBeInTheDocument()
    expect(row.getByText('-₩600, Failed')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /2026-12-06/ })).getByText('Statement not issued yet')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /Differences found/ })).getByText('12')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Investigate' })).not.toBeInTheDocument()
  })

  test('says when the statements and the transfers agree', async () => {
    fakeRoutes({
      ...signedInAs(),
      [differencesRoute]: { body: { differences: [], nextBefore: null } },
      [runsRoute]: { body: { runs: [], nextBefore: null } },
    })
    renderApp('/bank-statement')

    expect(await screen.findByText('The statements and the transfers agree.')).toBeInTheDocument()
    expect(screen.getByText('No day has been reconciled yet.')).toBeInTheDocument()
  })

  test('an operator investigates a difference with a reason and resolves it only with evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [differencesRoute]: { body: { differences: [difference], nextBefore: null } },
      [runsRoute]: { body: { runs: [run], nextBefore: null } },
      [investigateRoute]: { body: { ...difference, state: 'INVESTIGATING' } },
      [resolveRoute]: { body: { ...difference, state: 'RESOLVED', resolution: 'RESOLVED_BY_STAFF' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    const investigate = await screen.findByRole('button', { name: 'Investigate' })
    await user.type(screen.getByLabelText('Reason for difference 7'), ' Asked the bank ')
    await user.click(investigate)
    expect(await screen.findByRole('status')).toHaveTextContent('The difference of r-7 is investigating.')
    expect(jsonBody(received.find((request) => `${request.method} ${request.url}` === investigateRoute))).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'Asked the bank',
    })

    const resolve = screen.getByRole('button', { name: 'Resolve' })
    await user.type(screen.getByLabelText('Reason for difference 7'), 'The bank confirmed it')
    expect(resolve).toBeDisabled()
    await user.type(screen.getByLabelText('Evidence for difference 7'), 'BANK-CASE-12')
    await user.click(resolve)

    expect(await screen.findByRole('status')).toHaveTextContent('The difference of r-7 is resolved.')
    expect(jsonBody(received.find((request) => `${request.method} ${request.url}` === resolveRoute))).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank confirmed it',
      reference: 'BANK-CASE-12',
    })
  })

  test('shows the history of a difference with who changed it', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [differencesRoute]: { body: { differences: [difference], nextBefore: null } },
      [runsRoute]: { body: { runs: [], nextBefore: null } },
      [changesRoute]: {
        body: {
          changes: [
            {
              changeId: 2,
              differenceId: 7,
              action: 'INVESTIGATE',
              stateBefore: 'OPEN',
              stateAfter: 'INVESTIGATING',
              changedBy: 'STAFF',
              staff: 'operator-kim',
              reasonCode: 'OTHER',
              reason: 'Asked the bank',
              reference: null,
              service: null,
              changedAt: '2026-12-06T22:00:00.000Z',
            },
            {
              changeId: 1,
              differenceId: 7,
              action: 'FOUND',
              stateBefore: null,
              stateAfter: 'OPEN',
              changedBy: 'SYSTEM',
              staff: null,
              reasonCode: 'BANK_STATEMENT',
              reason: 'The reconciliation of 2026-12-05 found ONLY_AT_THE_BANK',
              reference: null,
              service: 'banking-service',
              changedAt: '2026-12-06T21:00:00.000Z',
            },
          ],
          nextBefore: null,
        },
      },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    await user.click(await screen.findByRole('button', { name: 'Show history' }))

    expect(await screen.findByText(/INVESTIGATE by operator-kim: Asked the bank/)).toBeInTheDocument()
    expect(screen.getByText(/FOUND by System \(banking-service\)/)).toBeInTheDocument()
  })

  test('shows the revisions of a corrected statement and what each changed', async () => {
    const line = (transactionNumber: number, requestId: string, amount: number) => ({
      transactionNumber,
      requestId,
      amount,
      bookedAt: '2026-12-05T03:00:00.000Z',
    })
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [differencesRoute]: {
        body: { differences: [{ ...difference, revision: 2, followsDifferenceId: 5 }], nextBefore: null },
      },
      [runsRoute]: { body: { runs: [{ ...run, revision: 2, rechecks: 2, lastRecheckedAt: '2026-12-08T21:00:00.000Z' }], nextBefore: null } },
      ['GET /api/banking/banking/statement-reconciliation/statements/2026-12-05']: {
        body: {
          day: '2026-12-05',
          revisions: [
            {
              revision: 2,
              receivedAt: '2026-12-07T21:00:00.000Z',
              inForce: true,
              openingBalance: 1000,
              closingBalance: 690,
              lines: [line(3, 'r-3', -310)],
              changes: {
                openingBalance: null,
                closingBalance: { before: 1300, after: 690 },
                linesAdded: [],
                linesRemoved: [line(2, 'r-2', 400)],
                amountsChanged: [{ transactionNumber: 3, requestId: 'r-3', before: -300, after: -310 }],
              },
            },
            {
              revision: 1,
              receivedAt: '2026-12-06T21:00:00.000Z',
              inForce: false,
              openingBalance: 1000,
              closingBalance: 1300,
              lines: [line(2, 'r-2', 400), line(3, 'r-3', -300)],
              changes: null,
            },
          ],
        },
      },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    expect(within(await screen.findByRole('row', { name: /r-7/ })).getByText('Revision 2, after difference 5')).toBeInTheDocument()
    const day = within(screen.getByRole('row', { name: /Differences found/ }))
    expect(day.getByText('2, checked again 2 times')).toBeInTheDocument()
    await user.click(day.getByRole('button', { name: 'Show revisions' }))

    const corrected = within(await screen.findByRole('row', { name: /In force/ }))
    expect(corrected.getByText('Closing balance ₩1,300 to ₩690')).toBeInTheDocument()
    expect(corrected.getByText('Removed r-2 ₩400')).toBeInTheDocument()
    expect(corrected.getByText('r-3 -₩300 to -₩310')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /Replaced/ })).getByText('First revision')).toBeInTheDocument()
  })
})

const comparisonsRoute = 'GET /api/money/ledger/bank-balance/comparisons'
const balanceDifferencesRoute = 'GET /api/money/ledger/bank-balance/differences'
const balanceResolveRoute = 'POST /api/money/ledger/bank-balance/differences/4/resolve'

const comparison = {
  comparisonId: 9,
  day: '2026-12-05',
  outcome: 'EXPLAINED',
  attempts: 1,
  cutOff: '2026-12-05T15:00:00Z',
  ledgerBalance: 1300,
  bankBalance: 1000,
  openingBalances: 0,
  statementDifferences: 0,
  bookedAfterTheCutOff: 0,
  payoutsInFlight: 300,
  remittancesInFlight: 0,
  topUpsInFlight: 0,
  unexplained: 0,
  firstTriedAt: '2026-12-06T21:00:00.000Z',
  lastTriedAt: '2026-12-06T21:00:00.000Z',
  comparedAt: '2026-12-06T21:00:00.000Z',
}

const balanceDifference = {
  differenceId: 4,
  day: '2026-12-04',
  amount: 100,
  state: 'OPEN',
  resolution: null,
  closedByDay: null,
  foundAt: '2026-12-05T21:00:00.000Z',
  resolvedAt: null,
}

describe('the bank balance', () => {
  test('shows how the BANK account of the ledger compares with the balance of the bank, and what explains the gap', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [differencesRoute]: { body: { differences: [], nextBefore: null } },
      [runsRoute]: { body: { runs: [], nextBefore: null } },
      [comparisonsRoute]: {
        body: {
          comparisons: [
            comparison,
            { ...comparison, comparisonId: 10, day: '2026-12-06', outcome: 'STATEMENT_NOT_RECONCILED', ledgerBalance: null, bankBalance: null, payoutsInFlight: null, unexplained: null, comparedAt: null },
          ],
          nextBefore: null,
        },
      },
      [balanceDifferencesRoute]: { body: { differences: [balanceDifference], nextBefore: null } },
    })
    renderApp('/bank-statement')

    const explained = within(await screen.findByRole('row', { name: /Explained by work in flight/ }))
    expect(explained.getByText('Payouts in flight ₩300')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /2026-12-06/ })).getByText('Statement not reconciled yet')).toBeInTheDocument()
    const open = within(screen.getByRole('row', { name: /2026-12-04/ }))
    expect(open.getByText('Open')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Investigate' })).not.toBeInTheDocument()
  })

  test('an operator resolves a balance difference only with evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [differencesRoute]: { body: { differences: [], nextBefore: null } },
      [runsRoute]: { body: { runs: [], nextBefore: null } },
      [comparisonsRoute]: { body: { comparisons: [], nextBefore: null } },
      [balanceDifferencesRoute]: { body: { differences: [balanceDifference], nextBefore: null } },
      [balanceResolveRoute]: { body: { ...balanceDifference, state: 'RESOLVED', resolution: 'RESOLVED_BY_STAFF' } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()

    const resolve = await screen.findByRole('button', { name: 'Resolve' })
    await user.type(screen.getByLabelText('Reason for balance difference 4'), 'A bank fee we did not book')
    expect(resolve).toBeDisabled()
    await user.type(screen.getByLabelText('Evidence for balance difference 4'), 'FEE-ADVICE-1')
    await user.click(resolve)

    expect(await screen.findByRole('status')).toHaveTextContent('The balance difference of 2026-12-04 is resolved.')
    expect(jsonBody(received.find((request) => `${request.method} ${request.url}` === balanceResolveRoute))).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'A bank fee we did not book',
      reference: 'FEE-ADVICE-1',
    })
  })
})

describe('the lists of the bank statement', () => {
  test('an older page left without a difference does not say that everything agrees', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [`${differencesRoute}?before=8`]: { body: { differences: [], nextBefore: null } },
      [runsRoute]: { body: { runs: [run], nextBefore: null } },
      [`${balanceDifferencesRoute}?before=6`]: { body: { differences: [], nextBefore: null } },
      [comparisonsRoute]: { body: { comparisons: [comparison], nextBefore: null } },
    })
    renderApp('/bank-statement?differencesTrail=8&balanceTrail=6')

    expect(await screen.findByText('No unresolved difference is left on this page. Newer pages may still hold some.')).toBeInTheDocument()
    expect(await screen.findByText('No unresolved balance difference is left on this page. Newer pages may still hold some.')).toBeInTheDocument()
    expect(screen.queryByText('The statements and the transfers agree.')).not.toBeInTheDocument()
    expect(screen.queryByText('The ledger and the balance of the bank agree.')).not.toBeInTheDocument()
  })

  test('each pages on its own from a cursor kept in the address', async () => {
    const received = fakeRoutes({
      ...signedInAs('VIEWER'),
      [differencesRoute]: { body: { differences: [{ ...difference, differenceId: 8, requestId: 'r-new' }], nextBefore: 8 } },
      [`${differencesRoute}?before=8`]: { body: { differences: [{ ...difference, requestId: 'r-old' }], nextBefore: null } },
      [runsRoute]: { body: { runs: [{ ...run, runId: 5, day: '2026-11-21' }], nextBefore: 5 } },
      [`${runsRoute}?before=5`]: { body: { runs: [{ ...run, day: '2026-11-20' }], nextBefore: null } },
      [balanceDifferencesRoute]: { body: { differences: [{ ...balanceDifference, differenceId: 6, day: '2026-11-11' }], nextBefore: 6 } },
      [`${balanceDifferencesRoute}?before=6`]: { body: { differences: [{ ...balanceDifference, day: '2026-11-10' }], nextBefore: null } },
      [comparisonsRoute]: { body: { comparisons: [{ ...comparison, comparisonId: 12, day: '2026-11-01' }], nextBefore: 12 } },
      [`${comparisonsRoute}?before=12`]: { body: { comparisons: [{ ...comparison, day: '2026-10-31' }], nextBefore: null } },
    })
    renderApp('/bank-statement')
    const user = userEvent.setup()
    const older = async (name: string) => {
      await user.click(within(await screen.findByRole('navigation', { name })).getByRole('button', { name: 'Older' }))
    }

    expect(await screen.findByRole('row', { name: /r-new/ })).toBeInTheDocument()
    await older('Pages of the unresolved differences')
    expect(await screen.findByRole('row', { name: /r-old/ })).toBeInTheDocument()
    await older('Pages of the days')
    expect(await screen.findByRole('row', { name: /2026-11-20/ })).toBeInTheDocument()
    await older('Pages of the unresolved balance differences')
    expect(await screen.findByRole('row', { name: /2026-11-10/ })).toBeInTheDocument()
    await older('Pages of the compared days')
    expect(await screen.findByRole('row', { name: /2026-10-31/ })).toBeInTheDocument()
    expect(screen.getByRole('row', { name: /r-old/ })).toBeInTheDocument()
    expect(received.filter((request) => request.url.includes('?before='))).toHaveLength(4)
  })
})
