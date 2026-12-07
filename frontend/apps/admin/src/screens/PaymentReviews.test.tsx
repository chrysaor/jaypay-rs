import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const others = {
  'GET /api/money/money/reviews': { body: [] },
  'GET /api/remittance/remittance/reviews': { body: [] },
  'GET /api/membership/memberships/pending-accounts': { body: [] },
}
const listRoute = 'GET /api/payment/payment/reviews'
const retryRoute = 'POST /api/payment/payment/reviews/41/retry'

const review = {
  paymentId: 41,
  requestId: 'pay-1',
  requestMembershipId: '7',
  franchiseId: '9',
  amount: 3000,
  state: 'REQUESTED',
  requestedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
  attempts: 3,
  lastError: 'The debit of the payer is not confirmed',
}

describe('payment reviews', () => {
  test('lists the payments the sweep gave up on without an action for a viewer', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: { body: [review] } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /pay-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩3,000')).toBeInTheDocument()
    expect(row.getByText(review.lastError)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Try the payment again' })).not.toBeInTheDocument()
  })

  test('says when no payment needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...others, [listRoute]: { body: [] } })
    renderApp('/reviews')

    expect(await screen.findByText('No payment needs review.')).toBeInTheDocument()
  })

  test('a retry waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: { body: [review] },
      [retryRoute]: { body: { paymentId: 41, paymentStatus: 'PAID' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const retry = await screen.findByRole('button', { name: 'Try the payment again' })
    expect(retry).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for pay-1'), ' money-service is back ')
    await user.type(screen.getByLabelText('Reference for pay-1'), 'CASE-2')
    await user.click(retry)

    expect(await screen.findByRole('status')).toHaveTextContent('The payment is now PAID.')
    const sent = received.find((request) => `${request.method} ${request.url}` === retryRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'money-service is back', reference: 'CASE-2' })
  })
})
