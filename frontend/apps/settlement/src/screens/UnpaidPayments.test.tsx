import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const unpaidRoute = 'GET /api/payment/settlement/unpaid-payments'
const settleAgainRoute = 'POST /api/payment/settlement/unpaid-payments/44/settle-again'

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

function many(count: number) {
  return Array.from({ length: count }, (_, index) => ({ ...unpaid, paymentId: 100 + index }))
}

describe('unpaid payments', () => {
  test('lists the paid payments that are not paid out with the reason and how long they wait', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator'), [unpaidRoute]: { body: [unpaid, unconfirmedPayment, notValidPayment] } })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#41/ }))
    expect(row.getByText('••••')).toBeInTheDocument()
    expect(row.getByText('₩9,700')).toBeInTheDocument()
    expect(row.getByText('2 h 5 min')).toBeInTheDocument()
    expect(row.getByText('The merchant has no registered bank account')).toBeInTheDocument()
    expect(row.getByText('None')).toBeInTheDocument()
    const other = within(screen.getByRole('row', { name: /#42/ }))
    expect(other.getByText('The bank has not answered the payout')).toBeInTheDocument()
    expect(other.getByText('Payout 5, UNCONFIRMED')).toBeInTheDocument()
    const notValid = within(screen.getByRole('row', { name: /#43/ }))
    expect(notValid.getByText('The bank account of the merchant is not valid')).toBeInTheDocument()
  })
  test('says when every paid payment is paid out', async () => {
    fakeRoutes({ ...signedInAs(), [unpaidRoute]: { body: [] } })
    renderApp('/unpaid-payments')

    expect(await screen.findByText('Every paid payment is paid out.')).toBeInTheDocument()
  })
  test('shows the payments of one reason and pages of 20', async () => {
    fakeRoutes({ ...signedInAs(), [unpaidRoute]: { body: [...many(21), unconfirmedPayment] } })
    renderApp('/unpaid-payments')
    const user = userEvent.setup()

    expect(await screen.findByText('Page 1 of 2')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Next' }))
    expect(screen.getByRole('row', { name: /#42/ })).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Reason'), 'PAYOUT_UNCONFIRMED')
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
    expect(screen.getByRole('row', { name: /#42/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /#100/ })).not.toBeInTheDocument()
  })
  test('a settlement manager settles again a payment the ledger refused', async () => {
    const ledger = { ...unpaid, paymentId: 44, reason: 'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT' }
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unpaidRoute]: { body: [ledger, unpaid] },
      [settleAgainRoute]: { body: { paymentId: 44, paymentStatus: 'SETTLED' } },
    })
    renderApp('/unpaid-payments')
    const user = userEvent.setup()

    const row = within(await screen.findByRole('row', { name: /#44/ }))
    expect(row.getByText('The ledger holds the debit of the payment with another amount')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /#41/ })).queryByRole('button')).not.toBeInTheDocument()
    await user.type(row.getByLabelText('Reason for payment 44'), 'The ledger entry was corrected')
    await user.click(row.getByRole('button', { name: 'Settle again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The payment is SETTLED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === settleAgainRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The ledger entry was corrected' })
  })
  test('offers to settle again a payout the ledger cannot post', async () => {
    const defect = { ...unpaid, paymentId: 45, reason: 'ENTRY_NOT_POSTABLE' }
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unpaidRoute]: { body: [defect] },
    })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#45/ }))
    expect(row.getByText('The ledger cannot post the entry of the payout until its defect is fixed')).toBeInTheDocument()
    expect(row.getByRole('button', { name: 'Settle again' })).toBeInTheDocument()
  })
  test('names a payout the bank paid after a close without the bank', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unpaidRoute]: { body: [{ ...unpaid, paymentId: 42, reason: 'PAYOUT_CLOSED_BUT_PAID', payoutId: 10, payoutStatus: 'CLOSED_BUT_PAID' }] },
    })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#42/ }))
    expect(row.getByText('The bank paid a payout a person had closed as not paid without the bank')).toBeInTheDocument()
    expect(row.queryByRole('button')).not.toBeInTheDocument()
  })
})
