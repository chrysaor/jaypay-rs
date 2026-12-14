import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

type LateRows = { deadlines: object[]; messages: object[]; setAside: object[] }

function lateRoutes({ deadlines, messages, setAside }: LateRows) {
  const queue = (field: string, rows: object[]) => ({ body: { [field]: rows, nextAfter: null, total: rows.length } })
  return {
    'GET /api/money/money/late-work/deadlines?size=50': queue('deadlines', deadlines),
    'GET /api/money/money/late-work/messages?size=50': queue('messages', messages),
    'GET /api/money/money/late-work/set-aside?size=50': queue('setAside', setAside),
  }
}

function reviewQueue<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const others = {
  'GET /api/money/money/reviews?size=50': { body: reviewQueue([]) },
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: reviewQueue([]) },
  'GET /api/payment/payment/reviews?size=50': { body: reviewQueue([]) },
  ...lateRoutes({ deadlines: [], messages: [], setAside: [] }),
}
const listRoute = 'GET /api/membership/memberships/pending-accounts?size=50'
const queued = (rows: object[], nextAfter: string | null = null) => ({ body: { pendingAccounts: rows, nextAfter, total: rows.length } })
const checkRoute = 'POST /api/membership/memberships/pending-accounts/12/check-again'

const pending = {
  membershipId: '12',
  name: 'Park',
  pendingSince: '2026-12-06T01:00:00.000Z',
  checks: 5,
  givenUp: true,
}

describe('pending accounts', () => {
  test('lists the members whose account is not confirmed without an action for a viewer', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: queued([pending]) })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /Park/ }))
    expect(row.getByRole('link', { name: '12' })).toHaveAttribute('href', '/members/12')
    expect(row.getByText('5, given up')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the sign-in service again' })).not.toBeInTheDocument()
  })

  test('says when no sign-up waits for its account', async () => {
    fakeRoutes({ ...signedInAs(), ...others, [listRoute]: queued([]) })
    renderApp('/reviews')

    expect(await screen.findByText('No sign-up waits for its account.')).toBeInTheDocument()
  })

  test('asking again waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: queued([pending]),
      [checkRoute]: { body: { membershipId: '12', outcome: 'SIGN_UP_UNDONE' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const check = await screen.findByRole('button', { name: 'Ask the sign-in service again' })
    expect(check).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for member 12'), ' Keycloak is back ')
    await user.type(screen.getByLabelText('Reference for member 12'), 'CASE-3')
    await user.click(check)

    expect(await screen.findByRole('status')).toHaveTextContent('The account does not exist, so the sign-up was undone.')
    const sent = received.find((request) => `${request.method} ${request.url}` === checkRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'Keycloak is back', reference: 'CASE-3' })
  })
  test('pages the queue oldest first after the mark of the page before and back to the oldest', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...others,
      [listRoute]: { body: { pendingAccounts: [pending], nextAfter: '1765000000000000.12', total: 2 } },
      [`${listRoute}&after=1765000000000000.12`]: {
        body: { pendingAccounts: [{ ...pending, membershipId: '13', name: 'Lee' }], nextAfter: null, total: 2 },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /Park/ })).toBeInTheDocument()
    expect(screen.getByText('2 sign-ups wait for their account, the oldest first.')).toBeInTheDocument()
    const pages = screen.getByRole('navigation', { name: 'Pages of the pending accounts' })
    await user.click(within(pages).getByRole('button', { name: 'Next' }))
    expect(await screen.findByRole('row', { name: /Lee/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /Park/ })).not.toBeInTheDocument()
    expect(within(pages).getByRole('button', { name: 'Next' })).toBeDisabled()
    await user.click(within(pages).getByRole('button', { name: 'Oldest' }))
    expect(await screen.findByRole('row', { name: /Park/ })).toBeInTheDocument()
  })
})
