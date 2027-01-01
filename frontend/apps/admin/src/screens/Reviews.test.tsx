import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

function queued<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const directRoute = 'GET /api/money/ledger/clearing/direct-top-ups?size=50'
const settleRoute = 'POST /api/money/ledger/clearing/direct-top-ups/t-9/settle'

const directTopUp = {
  requestId: 't-9',
  membershipId: '7',
  amount: 900,
  openedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 7200,
}

const nothingWaits = {
  'GET /api/wallet/wallet/reviews?size=50': { body: { reviews: [], nextAfter: null, total: 0 } },
  [directRoute]: { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: queued([]) },
  'GET /api/payment/payment/reviews?size=50': { body: queued([]) },
  'GET /api/payment/payment/reviews/paid-despite-close?size=50': { body: { payments: [], nextAfter: null, total: 0 } },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}

describe('reviews', () => {
  test('lists a direct top-up that is open and settles it with evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...nothingWaits,
      [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: null, total: 1 } },
      [settleRoute]: { body: { requestId: 't-9', outcome: 'RECEIVED_BY_THE_BANK', amount: 900 } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const row = within(await (await region('Direct top-ups')).findByRole('row', { name: /t-9/ }))
    expect(row.getByText('₩900')).toBeInTheDocument()
    expect(row.getByText('Late')).toBeInTheDocument()
    const settle = screen.getByRole('button', { name: 'Settle as received by the bank' })
    await user.type(screen.getByLabelText('Reason for t-9'), 'The statement shows the deposit')
    expect(settle).toBeDisabled()
    await user.type(screen.getByLabelText('Evidence for t-9'), ' statement line 4 ')
    await user.click(settle)

    expect(await screen.findByRole('status')).toHaveTextContent('The ledger counts the amount in the bank account')
    const sent = received.find((request) => `${request.method} ${request.url}` === settleRoute)
    expect(jsonBody(sent)).toEqual({
      outcome: 'RECEIVED_BY_THE_BANK',
      reason: 'The statement shows the deposit',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reference: 'statement line 4',
    })
  })

  test('a viewer sees an open direct top-up without an action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...nothingWaits, [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: null, total: 1 } } })
    renderApp('/reviews')

    await (await region('Direct top-ups')).findByRole('row', { name: /t-9/ })
    expect(screen.queryByRole('button', { name: 'Write off' })).not.toBeInTheDocument()
  })

  test('the open direct top-ups page oldest first with a mark and say how many are open', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [directRoute]: { body: { directTopUps: [directTopUp], nextAfter: 'mark-1', total: 2 } },
      [`${directRoute}&after=mark-1`]: {
        body: { directTopUps: [{ ...directTopUp, requestId: 't-10' }], nextAfter: null, total: 2 },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const direct = await region('Direct top-ups')
    expect(await direct.findByText('2 open direct top-ups, the oldest first.')).toBeInTheDocument()
    await user.click(
      within(direct.getByRole('navigation', { name: 'Pages of the direct top-ups' })).getByRole('button', { name: 'Next' }),
    )
    expect(await direct.findByRole('row', { name: /t-10/ })).toBeInTheDocument()
    expect(direct.queryByRole('row', { name: /t-9/ })).not.toBeInTheDocument()
  })
})
