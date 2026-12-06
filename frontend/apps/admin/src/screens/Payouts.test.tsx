import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const unpaidRoute = 'GET /api/payment/settlement/unpaid-payments'
const unconfirmedRoute = 'GET /api/payment/settlement/payouts?status=UNCONFIRMED'
const refusedRoute = 'GET /api/payment/settlement/payouts?status=REFUSED'
const askRoute = 'POST /api/payment/settlement/payouts/5/ask-again'

const unpaid = {
  paymentId: 41,
  requestId: 'pay-41',
  franchiseId: '9',
  amount: 9700,
  reason: 'NO_BANK_ACCOUNT',
  paidAt: '2026-12-06T01:00:00.000Z',
  waitingSeconds: 7500,
  payoutId: null,
  payoutStatus: null,
}
const unconfirmedPayment = { ...unpaid, paymentId: 42, reason: 'PAYOUT_UNCONFIRMED', payoutId: 5, payoutStatus: 'UNCONFIRMED' }
const notValidPayment = { ...unpaid, paymentId: 43, reason: 'BANK_ACCOUNT_NOT_VALID' }

const payout = {
  payoutId: 5,
  requestId: 'settlement-42',
  paymentId: 42,
  attempt: 1,
  merchantId: '9',
  amount: 9700,
  bankName: 'jaybank',
  bankAccountNumber: '100-1',
  payoutStatus: 'UNCONFIRMED',
  paymentStatus: 'PAID',
  lastAttempt: true,
  requestedAt: '2026-12-06T01:00:00.000Z',
  answeredAt: null,
  waitingSeconds: 120,
}

function many(count: number) {
  return Array.from({ length: count }, (_, index) => ({ ...unpaid, paymentId: 100 + index }))
}

describe('payouts', () => {
  test('lists the paid payments that are not paid out with the reason and how long they wait', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [unpaidRoute]: { body: [unpaid, unconfirmedPayment, notValidPayment] }, [unconfirmedRoute]: { body: [] } })
    renderApp('/payouts')

    const row = within(await screen.findByRole('row', { name: /#41/ }))
    expect(row.getByRole('link', { name: '9' })).toHaveAttribute('href', '/members/9')
    expect(row.getByText('₩9,700')).toBeInTheDocument()
    expect(row.getByText('2 h 5 min')).toBeInTheDocument()
    expect(row.getByText('The merchant has no registered bank account')).toBeInTheDocument()
    expect(row.getByText('None')).toBeInTheDocument()
    const other = within(screen.getByRole('row', { name: /#42/ }))
    expect(other.getByText('The bank has not answered the payout')).toBeInTheDocument()
    expect(other.getByText('Payout 5, UNCONFIRMED')).toBeInTheDocument()
    const notValid = within(screen.getByRole('row', { name: /#43/ }))
    expect(notValid.getByText('The bank account of the merchant is not valid')).toBeInTheDocument()
    expect(await screen.findByText('No payout has this status.')).toBeInTheDocument()
  })

  test('says when every paid payment is paid out', async () => {
    fakeRoutes({ ...signedInAs(), [unpaidRoute]: { body: [] }, [unconfirmedRoute]: { body: [] } })
    renderApp('/payouts')

    expect(await screen.findByText('Every paid payment is paid out.')).toBeInTheDocument()
  })

  test('shows the payments of one reason and pages of 20', async () => {
    fakeRoutes({ ...signedInAs(), [unpaidRoute]: { body: [...many(21), unconfirmedPayment] }, [unconfirmedRoute]: { body: [] } })
    renderApp('/payouts')
    const user = userEvent.setup()

    expect(await screen.findByText('Page 1 of 2')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Next' }))
    expect(screen.getByRole('row', { name: /#42/ })).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Reason'), 'PAYOUT_UNCONFIRMED')
    expect(screen.getByText('Page 1 of 1')).toBeInTheDocument()
    expect(screen.getByRole('row', { name: /#42/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /#100/ })).not.toBeInTheDocument()
  })

  test('lists the payouts of the chosen status without an action for a viewer', async () => {
    const refused = { ...payout, payoutId: 6, requestId: 'settlement-43', payoutStatus: 'REFUSED', answeredAt: '2026-12-06T01:00:05.000Z' }
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [unpaidRoute]: { body: [] },
      [unconfirmedRoute]: { body: [payout] },
      [refusedRoute]: { body: [refused] },
    })
    renderApp('/payouts')
    const user = userEvent.setup()

    const row = within(await screen.findByRole('row', { name: /settlement-42/ }))
    expect(row.getByText('#42, attempt 1')).toBeInTheDocument()
    expect(row.getByText('jaybank 100-1')).toBeInTheDocument()
    expect(row.getByText('Not yet, 2 min')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Payout status'), 'REFUSED')
    expect(await screen.findByRole('row', { name: /settlement-43/ })).toBeInTheDocument()
  })

  test('an ask waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [unconfirmedPayment] },
      [unconfirmedRoute]: { body: [payout] },
      [askRoute]: { body: { ...payout, payoutStatus: 'PAID', paymentStatus: 'SETTLED', answeredAt: '2026-12-06T01:05:00.000Z' } },
    })
    renderApp('/payouts')
    const user = userEvent.setup()

    const ask = await screen.findByRole('button', { name: 'Ask the bank again' })
    expect(ask).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for settlement-42'), ' The bank answers again ')
    await user.type(screen.getByLabelText('Reference for settlement-42'), 'CASE-7')
    await user.click(ask)

    expect(await screen.findByRole('status')).toHaveTextContent('The bank paid the payout. The payment is SETTLED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === askRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The bank answers again', reference: 'CASE-7' })
  })

  test('a payout that a later attempt followed or whose payment is settled has no ask', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [] },
      [unconfirmedRoute]: { body: [{ ...payout, lastAttempt: false }] },
    })
    renderApp('/payouts')

    const row = within(await screen.findByRole('row', { name: /settlement-42/ }))
    expect(row.getByText('PAID, a later attempt followed')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
  })
})
