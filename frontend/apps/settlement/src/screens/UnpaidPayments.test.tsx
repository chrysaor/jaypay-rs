import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const unpaidRoute = 'GET /api/payment/settlement/unpaid-payments?size=50'
const settleAgainRoute = 'POST /api/payment/settlement/unpaid-payments/44/settle-again'

const unpaid = {
  paymentId: 41,
  requestId: 'pay-41',
  franchiseId: '9',
  amount: 9700,
  reason: 'NOT_TRIED',
  paidAt: '2026-12-06T01:00:00.000Z',
  waitingSeconds: 7500,
  payoutPrepared: false,
}
const unconfirmedPayment = { ...unpaid, paymentId: 42, reason: 'PAYOUT_UNCONFIRMED' }
const refusedByTheLedger = { ...unpaid, paymentId: 43, reason: 'LEDGER_REFUSED' }

function queue<T extends { reason: string }>(payments: T[], nextAfter: string | null = null) {
  const byReason = [...new Set(payments.map((payment) => payment.reason))].map((reason) => ({
    reason,
    payments: payments.filter((payment) => payment.reason === reason).length,
  }))
  return { body: { payments, nextAfter, total: payments.length, byReason } }
}

describe('unpaid payments', () => {
  test('shows the public id of a payment first and its internal id next to it', async () => {
    const publicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'
    fakeRoutes({ ...signedInAs('settlement-operator'), [unpaidRoute]: queue([{ ...unpaid, publicId }]) })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#41/ }))
    expect(row.getByRole('button', { name: publicId })).toHaveTextContent('pay_019b…3f9c2e1b')
    expect(row.getByText('#41')).toBeInTheDocument()
  })

  test('lists the paid payments that are not paid out with the reason and how long they wait', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator'), [unpaidRoute]: queue([unpaid, unconfirmedPayment]) })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#41/ }))
    expect(row.getByText('••••')).toBeInTheDocument()
    expect(row.getByText('₩9,700')).toBeInTheDocument()
    expect(row.getByText('2 h 5 min')).toBeInTheDocument()
    expect(row.getByText('No settlement run has tried it')).toBeInTheDocument()
    expect(row.getByText('None')).toBeInTheDocument()
    const other = within(screen.getByRole('row', { name: /#42/ }))
    expect(other.getByText('Payout confirmation pending')).toBeInTheDocument()
    expect(other.getByText('None')).toBeInTheDocument()
  })
  test('a payment in a batch without an outcome says so, and when a payment is late', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unpaidRoute]: queue([
        { ...unpaid, paymentId: 45, reason: 'PAYOUT_UNCONFIRMED', payoutPrepared: true },
        unconfirmedPayment,
      ]),
    })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#45/ }))
    expect(row.getByText('Payout confirmation pending')).toBeInTheDocument()
    expect(row.getByText('In a batch without an outcome yet')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /#42/ })).getByText('None')).toBeInTheDocument()
    expect(
      screen.getByText(/The alert PaidPaymentNotPaidOut fires when a payout is an hour past due.* due at 09:00 of the banking day after the payment.*A batch without an outcome waits for the ledger to let it go/),
    ).toBeInTheDocument()
  })

  test('says when every paid payment is paid out', async () => {
    fakeRoutes({ ...signedInAs(), [unpaidRoute]: queue([]) })
    renderApp('/unpaid-payments')

    expect(await screen.findByText('Every paid payment is paid out.')).toBeInTheDocument()
  })
  test('counts the payments of each reason on the server and asks for the payments of the reason chosen', async () => {
    const counted = queue([unpaid, unconfirmedPayment])
    counted.body.total = 130
    counted.body.byReason = [
      { reason: 'NOT_TRIED', payments: 120 },
      { reason: 'PAYOUT_UNCONFIRMED', payments: 10 },
    ]
    fakeRoutes({
      ...signedInAs(),
      [unpaidRoute]: counted,
      [`${unpaidRoute}&reason=PAYOUT_UNCONFIRMED`]: queue([unconfirmedPayment]),
    })
    renderApp('/unpaid-payments')
    const user = userEvent.setup()

    expect(await screen.findByText('130 payments wait, the oldest first.')).toBeInTheDocument()
    expect(screen.getByRole('option', { name: 'Every reason (130)' })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: 'No settlement run has tried it (120)' })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: 'The bank refused the payout (0)' })).toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('Reason'), 'PAYOUT_UNCONFIRMED')

    expect(await screen.findByText('1 payment waits for this reason, the oldest first.')).toBeInTheDocument()
    expect(screen.getByRole('row', { name: /#42/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /#41/ })).not.toBeInTheDocument()
  })
  test('the next page starts after the mark of the page before and a new reason starts from the oldest', async () => {
    const mark = '1764982800000000.41'
    fakeRoutes({
      ...signedInAs(),
      [unpaidRoute]: queue([unpaid], mark),
      [`${unpaidRoute}&after=${encodeURIComponent(mark)}`]: queue([refusedByTheLedger]),
      [`${unpaidRoute}&reason=NOT_TRIED`]: queue([unpaid]),
    })
    renderApp('/unpaid-payments')
    const user = userEvent.setup()

    const pages = within(await screen.findByRole('navigation', { name: 'Pages of the unpaid payments' }))
    await user.click(pages.getByRole('button', { name: 'Next' }))

    expect(await screen.findByRole('row', { name: /#43/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /#41/ })).not.toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('Reason'), 'NOT_TRIED')

    expect(await screen.findByRole('row', { name: /#41/ })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages of the unpaid payments' })).not.toBeInTheDocument()
  })
  test('a settlement manager settles again a payment the ledger refused, which moves no money', async () => {
    const ledger = { ...unpaid, paymentId: 44, reason: 'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT' }
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unpaidRoute]: queue([ledger, unpaid]),
      [settleAgainRoute]: { body: { paymentId: 44, paymentStatus: 'PAID' } },
    })
    renderApp('/unpaid-payments')
    const user = userEvent.setup()

    const row = within(await screen.findByRole('row', { name: /#44/ }))
    expect(row.getByText('The ledger holds the debit of the payment with another amount')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /#41/ })).queryByRole('button')).not.toBeInTheDocument()
    await user.type(row.getByLabelText('Reason for payment 44'), 'The ledger entry was corrected')
    await user.click(row.getByRole('button', { name: 'Settle again' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The hold of the ledger is gone. The next payout run takes the payment.',
    )
    const sent = received.find((request) => `${request.method} ${request.url}` === settleAgainRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The ledger entry was corrected' })
  })
  test('offers to settle again a payout the ledger cannot post', async () => {
    const defect = { ...unpaid, paymentId: 45, reason: 'ENTRY_NOT_POSTABLE' }
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unpaidRoute]: queue([defect]),
    })
    renderApp('/unpaid-payments')

    const row = within(await screen.findByRole('row', { name: /#45/ }))
    expect(row.getByText('The ledger cannot post the entry of the payout until its defect is fixed')).toBeInTheDocument()
    expect(row.getByRole('button', { name: 'Settle again' })).toBeInTheDocument()
  })
  test('an operator reads the payments the ledger refused and has no action on them', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unpaidRoute]: queue([{ ...unpaid, paymentId: 45, reason: 'ENTRY_NOT_POSTABLE' }]),
    })
    renderApp('/unpaid-payments')

    await screen.findByRole('row', { name: /#45/ })
    const table = within(screen.getByRole('table'))
    expect(table.queryByRole('button', { name: 'Settle again' })).not.toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: 'Payment action' })).not.toBeInTheDocument()
    expect(received.filter((request) => request.url.startsWith('/api/payment/')).map((request) => request.method)).toEqual(['GET'])
  })
})
