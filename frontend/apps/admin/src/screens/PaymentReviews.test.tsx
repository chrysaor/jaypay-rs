import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

function queued<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const others = {
  'GET /api/wallet/wallet/reviews?size=50': { body: { reviews: [], nextAfter: null, total: 0 } },
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: queued([]) },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
  'GET /api/payment/payment/reviews/paid-despite-close?size=50': { body: { payments: [], nextAfter: null, total: 0 } },
}
const listRoute = 'GET /api/payment/payment/reviews?size=50'
const retryRoute = 'POST /api/payment/payment/reviews/41/retry'
const closeRoute = 'POST /api/payment/payment/reviews/41/close'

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
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: { body: queued([review]) } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /pay-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩3,000')).toBeInTheDocument()
    expect(row.getByText(review.lastError)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Try the payment again' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Void the debit and close' })).not.toBeInTheDocument()
  })

  test('shows the public id of a payment first and its internal id next to it', async () => {
    const publicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'
    fakeRoutes({ ...signedInAs('VIEWER'), ...others, [listRoute]: { body: queued([{ ...review, publicId }]) } })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /pay-1/ }))
    expect(row.getByRole('button', { name: publicId })).toHaveTextContent('pay_019b…3f9c2e1b')
    expect(row.getByText('#41')).toBeInTheDocument()
  })

  test('says when no payment needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...others, [listRoute]: { body: queued([]) } })
    renderApp('/reviews')

    expect(await screen.findByText('No payment needs review.')).toBeInTheDocument()
  })

  test('a retry waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: { body: queued([review]) },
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

  test('closing waits for a reason, sends it and says what money-service answered for the debit', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: { body: queued([review]) },
      [closeRoute]: { body: { paymentId: 41, paymentStatus: 'FAILED', debit: 'VOIDED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const close = await screen.findByRole('button', { name: 'Void the debit and close' })
    expect(close).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for pay-1'), ' The payer paid another way ')
    await user.click(close)

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The debit was voided before it applied, so the payment is now FAILED and the payer was not debited.',
    )
    const sent = received.find((request) => `${request.method} ${request.url}` === closeRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The payer paid another way' })
  })

  test('closing a payment whose debit was applied says that it finished as paid and reads what was paid despite a close again', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...others,
      [listRoute]: { body: queued([review]) },
      [closeRoute]: { body: { paymentId: 41, paymentStatus: 'PAID', debit: 'APPLIED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for pay-1'), 'Checked')
    const reads = () =>
      received.filter((request) => request.url.startsWith('/api/payment/payment/reviews/paid-despite-close')).length
    await waitFor(() => {
      expect(reads()).toBeGreaterThan(0)
    })
    const readBefore = reads()
    await user.click(screen.getByRole('button', { name: 'Void the debit and close' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The debit had been applied, so the payment is now PAID and the payer stays debited.',
    )
    await waitFor(() => {
      expect(reads()).toBeGreaterThan(readBefore)
    })
  })

  test('pages the payments oldest first after the mark of the page before and back to the oldest', async () => {
    const mark = '1764982800000000.41'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...others,
      [listRoute]: { body: { reviews: [review], nextAfter: mark, total: 2 } },
      [`${listRoute}&after=${mark}`]: { body: { reviews: [{ ...review, paymentId: 42, requestId: 'pay-2' }], nextAfter: null, total: 2 } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /pay-1/ })).toBeInTheDocument()
    expect(screen.getByText('2 payments wait for review, the oldest first.')).toBeInTheDocument()
    const pages = screen.getByRole('navigation', { name: 'Pages of the payments to review' })
    await user.click(within(pages).getByRole('button', { name: 'Next' }))
    expect(await screen.findByRole('row', { name: /pay-2/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /pay-1/ })).not.toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Oldest' }))
    expect(await screen.findByRole('row', { name: /pay-1/ })).toBeInTheDocument()
  })
})
