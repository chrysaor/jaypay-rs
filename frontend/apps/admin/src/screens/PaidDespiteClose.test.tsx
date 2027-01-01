import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

const nothing = { body: { reviews: [], nextAfter: null, total: 0 } }
const others = {
  'GET /api/wallet/wallet/reviews?size=50': nothing,
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': nothing,
  'GET /api/payment/payment/reviews?size=50': nothing,
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}
const listRoute = 'GET /api/payment/payment/reviews/paid-despite-close?size=50'
const acknowledgeRoute = 'POST /api/payment/payment/reviews/41/acknowledge-paid-despite-close'
const title = 'Payments paid despite a close'

const payment = {
  paymentId: 41,
  publicId: null,
  requestId: 'pay-1',
  requestMembershipId: '7',
  franchiseId: '9',
  amount: 3000,
  state: 'PAID',
  closeRequestedAt: '2027-01-02T01:00:00.000Z',
  paidAt: '2027-01-02T01:00:01.000Z',
  refundedAmount: 1000,
  refundOpen: true,
  closedBy: 'operator-kim',
  closeReason: 'The customer asked to cancel',
  closeReference: 'CASE-9',
}
const queued = (payments: object[]) => ({ body: { payments, nextAfter: null, total: payments.length } })

describe('payments paid despite a close', () => {
  test('shows a viewer why each was to be closed and what was refunded, without an action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: queued([payment]) })
    renderApp('/reviews')

    const row = within(await (await region(title)).findByRole('row', { name: /pay-1/ }))
    expect(row.getByText('₩3,000')).toBeInTheDocument()
    expect(row.getByText(/The customer asked to cancel/)).toBeInTheDocument()
    expect(row.getByText('CASE-9')).toBeInTheDocument()
    expect(row.getByText(/by operator-kim/)).toBeInTheDocument()
    expect(row.getByText('₩1,000, and a refund is not finished')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Keep the payment as paid' })).not.toBeInTheDocument()
  })

  test('keeping one as paid waits for a reason and a reference, sends both and reads the list again', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: queued([payment]),
      [acknowledgeRoute]: { body: { paymentId: 41, paymentStatus: 'PAID' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const keep = await screen.findByRole('button', { name: 'Keep the payment as paid' })
    await user.type(screen.getByLabelText('Reason for pay-1'), ' The customer keeps the goods ')
    expect(keep).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for pay-1'), ' CASE-12 ')
    const asked = (route: string) => received.filter((request) => `${request.method} ${request.url}` === route)
    const readBefore = asked(listRoute).length
    await user.click(keep)

    await waitFor(() => {
      expect(asked(listRoute).length).toBeGreaterThan(readBefore)
    })
    expect(jsonBody(asked(acknowledgeRoute)[0])).toEqual({
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'The customer keeps the goods',
      reference: 'CASE-12',
    })
  })

  test('says when there is none', async () => {
    fakeRoutes({ ...signedInAs(), ...others, [listRoute]: queued([]) })
    renderApp('/reviews')

    expect(await screen.findByText('No payment was paid despite a close.')).toBeInTheDocument()
  })

  test('is in the waiting work with a link to its section', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: queued([payment]) })
    renderApp('/reviews')

    const waiting = within(await (await region('Waiting work')).findByRole('row', { name: /Refund it or keep it as paid/ }))
    expect(waiting.getByRole('link', { name: 'Open payment paid despite a close 41' })).toHaveAttribute(
      'href',
      '#waiting-payments-paid-despite-close',
    )
    expect(document.getElementById('waiting-payments-paid-despite-close')).toHaveTextContent(title)
  })
})
