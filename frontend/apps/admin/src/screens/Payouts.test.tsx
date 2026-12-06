import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const unpaidRoute = 'GET /api/payment/settlement/unpaid-payments'
const unconfirmedRoute = 'GET /api/payment/settlement/payouts?status=UNCONFIRMED'
const refusedRoute = 'GET /api/payment/settlement/payouts?status=REFUSED'
const askRoute = 'POST /api/payment/settlement/payouts/5/ask-again'
const reviewRoute = 'GET /api/payment/settlement/payouts?status=NEEDS_REVIEW'
const closeRoute = 'POST /api/payment/settlement/payouts/5/close-as-not-paid'
const newAttemptRoute = 'POST /api/payment/settlement/payouts/6/new-attempt'
const despiteRoute = 'GET /api/payment/settlement/payouts?status=PAID_DESPITE_REFUSAL'
const acknowledgeRoute = 'POST /api/payment/settlement/payouts/7/acknowledge'
const closedButPaidRoute = 'GET /api/payment/settlement/payouts?status=CLOSED_BUT_PAID'
const closedAsNotPaidRoute = 'GET /api/payment/settlement/payouts?status=CLOSED_AS_NOT_PAID'
const acknowledgeClosedButPaidRoute = 'POST /api/payment/settlement/payouts/10/acknowledge-closed-but-paid'
const settleAgainRoute = 'POST /api/payment/settlement/unpaid-payments/44/settle-again'
const scheduleRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule'
const changeScheduleRoute = 'PUT /api/payment/settlement/merchant-reconciliation/schedule'
const scheduleChangesRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule/changes'

const schedule = {
  everySeconds: 3600,
  changedAt: null,
  checkedAt: '2026-12-07T01:00:00.000Z',
  dueAt: '2026-12-07T02:00:00.000Z',
}
const scheduleChange = {
  everySecondsBefore: 300,
  everySecondsAfter: 3600,
  reasonCode: 'OTHER',
  reason: 'The owner set an hour',
  reference: 'TICKET-283',
  staff: 'operator-kim',
  changedAt: '2026-12-07T00:30:00.000Z',
}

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
  refusalCode: null,
  refusalMessage: null,
  paymentStatus: 'PAID',
  lastAttempt: true,
  requestedAt: '2026-12-06T01:00:00.000Z',
  answeredAt: null,
  acknowledgedAt: null,
  outcome: null,
  waitingSeconds: 120,
}
const refused = {
  ...payout,
  payoutId: 6,
  requestId: 'settlement-43',
  payoutStatus: 'REFUSED',
  refusalCode: 'NO_SUCH_ACCOUNT',
  refusalMessage: 'No such account',
  answeredAt: '2026-12-06T01:00:05.000Z',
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
    const refusal = within(await screen.findByRole('row', { name: /settlement-43/ }))
    expect(refusal.getByText('NO_SUCH_ACCOUNT: No such account')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send a new attempt' })).not.toBeInTheDocument()
  })

  test('offers every payout status of the settlement', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [unpaidRoute]: { body: [] }, [unconfirmedRoute]: { body: [] } })
    renderApp('/payouts')

    const options = within(await screen.findByLabelText('Payout status')).getAllByRole('option')
    expect(options.map((option) => option.getAttribute('value'))).toEqual([
      'CLOSED_BUT_PAID',
      'UNCONFIRMED',
      'PROCESSING',
      'NEEDS_REVIEW',
      'REFUSED',
      'PAID_DESPITE_REFUSAL',
      'NOT_SENT',
      'PAID',
      'CLOSED_AS_PAID',
      'CLOSED_AS_NOT_PAID',
    ])
  })

  test('an operator sends a new attempt after a refusal with the reason', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [] },
      [unconfirmedRoute]: { body: [] },
      [refusedRoute]: { body: [refused] },
      [newAttemptRoute]: { body: { ...refused, payoutId: 8, attempt: 2, payoutStatus: 'PAID', paymentStatus: 'SETTLED', refusalCode: null, refusalMessage: null } },
    })
    renderApp('/payouts?status=REFUSED')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for settlement-43'), 'The merchant fixed the account')
    await user.click(screen.getByRole('button', { name: 'Send a new attempt' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The bank paid the payout. The payment is SETTLED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === newAttemptRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The merchant fixed the account' })
  })

  test('a payout that needs review is closed as paid or as not paid with the evidence', async () => {
    const review = { ...payout, payoutStatus: 'NEEDS_REVIEW' }
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [] },
      [reviewRoute]: { body: [review] },
      [closeRoute]: { body: { ...review, payoutStatus: 'CLOSED_AS_NOT_PAID' } },
    })
    renderApp('/payouts?status=NEEDS_REVIEW')
    const user = userEvent.setup()

    expect(await screen.findByRole('button', { name: 'Close as paid' })).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Ask the bank again' })).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for settlement-42'), 'The statement shows no transfer')
    await user.type(screen.getByLabelText('Reference for settlement-42'), 'STATEMENT-12')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The payout is closed as not paid')
    const sent = received.find((request) => `${request.method} ${request.url}` === closeRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The statement shows no transfer', reference: 'STATEMENT-12' })
  })

  test('a refusal whose money moved is acknowledged once', async () => {
    const despite = { ...refused, payoutId: 7, requestId: 'settlement-44', payoutStatus: 'PAID_DESPITE_REFUSAL', paymentStatus: 'SETTLED' }
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [] },
      [despiteRoute]: { body: [despite, { ...despite, payoutId: 9, requestId: 'settlement-45', acknowledgedAt: '2026-12-06T02:00:00.000Z' }] },
      [acknowledgeRoute]: { body: { ...despite, acknowledgedAt: '2026-12-06T03:00:00.000Z' } },
    })
    renderApp('/payouts?status=PAID_DESPITE_REFUSAL')
    const user = userEvent.setup()

    const acknowledged = within(await screen.findByRole('row', { name: /settlement-45/ }))
    expect(acknowledged.queryByRole('button')).not.toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for settlement-44'), 'The bank confirmed the transfer')
    await user.click(screen.getByRole('button', { name: 'Acknowledge' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The bank refused the payout, and its money moved.')
    expect(received.some((request) => `${request.method} ${request.url}` === acknowledgeRoute)).toBe(true)
  })

  test('a payout the bank paid after a close without the bank is acknowledged with the reference of the evidence', async () => {
    const closedButPaid = {
      ...payout,
      payoutId: 10,
      requestId: 'settlement-46',
      payoutStatus: 'CLOSED_BUT_PAID',
      outcome: 'CLOSED_WITHOUT_THE_BANK',
      answeredAt: '2026-12-06T02:00:00.000Z',
    }
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [{ ...unpaid, paymentId: 42, reason: 'PAYOUT_CLOSED_BUT_PAID', payoutId: 10, payoutStatus: 'CLOSED_BUT_PAID' }] },
      [closedButPaidRoute]: { body: [closedButPaid] },
      [acknowledgeClosedButPaidRoute]: { body: { ...closedButPaid, paymentStatus: 'SETTLED', acknowledgedAt: '2026-12-06T03:00:00.000Z' } },
    })
    renderApp('/payouts?status=CLOSED_BUT_PAID')
    const user = userEvent.setup()

    expect(await screen.findByText('The bank paid a payout a person had closed as not paid without the bank')).toBeInTheDocument()
    const row = within(await screen.findByRole('row', { name: /settlement-46/ }))
    expect(row.getByText('Closed without the bank')).toBeInTheDocument()
    const acknowledge = row.getByRole('button', { name: 'Acknowledge the late payment' })
    await user.type(row.getByLabelText('Reason for settlement-46'), 'The bank paid the closed payout')
    expect(acknowledge).toBeDisabled()
    await user.type(row.getByLabelText('Reference for settlement-46'), 'STATEMENT-13')
    await user.click(acknowledge)

    expect(await screen.findByRole('status')).toHaveTextContent('The bank paid the payout after it was closed as not paid.')
    const sent = received.find((request) => `${request.method} ${request.url}` === acknowledgeClosedButPaidRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The bank paid the closed payout', reference: 'STATEMENT-13' })
  })

  test('a payout closed as not paid shows how it was closed', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [unpaidRoute]: { body: [] },
      [closedAsNotPaidRoute]: {
        body: [
          { ...payout, payoutStatus: 'CLOSED_AS_NOT_PAID', outcome: 'BANK_VOIDED' },
          { ...payout, payoutId: 11, requestId: 'settlement-47', payoutStatus: 'CLOSED_AS_NOT_PAID', outcome: 'BANK_SAID_NOT_PAID' },
        ],
      },
    })
    renderApp('/payouts?status=CLOSED_AS_NOT_PAID')

    expect(within(await screen.findByRole('row', { name: /settlement-42/ })).getByText('The bank voided it')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /settlement-47/ })).getByText('The bank said it was not paid')).toBeInTheDocument()
  })

  test('an operator settles again a payment the ledger refused', async () => {
    const ledger = { ...unpaid, paymentId: 44, reason: 'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT' }
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [ledger, unpaid] },
      [unconfirmedRoute]: { body: [] },
      [settleAgainRoute]: { body: { paymentId: 44, paymentStatus: 'SETTLED' } },
    })
    renderApp('/payouts')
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

  test('shows the schedule of the reconciliation of each merchant and its changes without a change for a viewer', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [unpaidRoute]: { body: [] },
      [unconfirmedRoute]: { body: [] },
      [scheduleRoute]: { body: schedule },
      [scheduleChangesRoute]: { body: [scheduleChange] },
    })
    renderApp('/payouts')

    const section = within(await screen.findByRole('region', { name: 'Reconciliation of each merchant' }))
    const row = within(await section.findByRole('row', { name: /operator-kim/ }))
    expect(section.getAllByText('1 h')).toHaveLength(2)
    expect(row.getByText('5 min')).toBeInTheDocument()
    expect(row.getByText('Other')).toBeInTheDocument()
    expect(row.getByText('The owner set an hour')).toBeInTheDocument()
    expect(row.getByText('TICKET-283')).toBeInTheDocument()
    expect(section.queryByRole('button', { name: 'Change the schedule' })).not.toBeInTheDocument()
  })

  test('a change of the schedule waits for a new value in range and a reason and sends them with the reason code and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [unpaidRoute]: { body: [] },
      [unconfirmedRoute]: { body: [] },
      [scheduleRoute]: { body: schedule },
      [scheduleChangesRoute]: { body: [] },
      [changeScheduleRoute]: { body: { ...schedule, everySeconds: 600, changedAt: '2026-12-07T01:30:00.000Z' } },
    })
    renderApp('/payouts')
    const user = userEvent.setup()

    const change = await screen.findByRole('button', { name: 'Change the schedule' })
    expect(screen.getByText('The schedule has not been changed.')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for the schedule'), ' Mismatches must show sooner ')
    expect(change).toBeDisabled()
    const seconds = screen.getByLabelText('Seconds between reconciliations')
    await user.clear(seconds)
    await user.type(seconds, '59')
    expect(change).toBeDisabled()
    await user.clear(seconds)
    await user.type(seconds, '600')
    await user.selectOptions(screen.getByLabelText('Reason code for the schedule'), 'CUSTOMER_REQUEST')
    await user.type(screen.getByLabelText('Reference for the schedule'), 'CASE-9')
    await user.click(change)

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The payments of each merchant are now reconciled every 10 min.',
    )
    const sent = received.find((request) => `${request.method} ${request.url}` === changeScheduleRoute)
    expect(jsonBody(sent)).toEqual({
      everySeconds: 600,
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'Mismatches must show sooner',
      reference: 'CASE-9',
    })
  })
})
