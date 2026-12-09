import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const others = {
  'GET /api/money/money/reviews': { body: [] },
  'GET /api/money/ledger/clearing/direct-top-ups': { body: [] },
  'GET /api/remittance/remittance/reviews': { body: [] },
  'GET /api/payment/payment/reviews': { body: [] },
  'GET /api/money/money/late-work': { body: { deadlines: [], messages: [], setAside: [] } },
}
const listRoute = 'GET /api/membership/memberships/pending-accounts'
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
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: { body: [pending] } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /Park/ }))
    expect(row.getByRole('link', { name: '12' })).toHaveAttribute('href', '/members/12')
    expect(row.getByText('5, given up')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the sign-in service again' })).not.toBeInTheDocument()
  })

  test('says when no sign-up waits for its account', async () => {
    fakeRoutes({ ...signedInAs(), ...others, [listRoute]: { body: [] } })
    renderApp('/reviews')

    expect(await screen.findByText('No sign-up waits for its account.')).toBeInTheDocument()
  })

  test('asking again waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: { body: [pending] },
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
})
