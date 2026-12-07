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
})
