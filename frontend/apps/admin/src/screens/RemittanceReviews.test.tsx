import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

function queued<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const topUps = {
  'GET /api/wallet/wallet/reviews?size=50': { body: { reviews: [], nextAfter: null, total: 0 } },
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/payment/payment/reviews?size=50': { body: queued([]) },
  'GET /api/payment/payment/reviews/paid-despite-close?size=50': { body: { payments: [], nextAfter: null, total: 0 } },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}
const listRoute = 'GET /api/remittance/remittance/reviews?size=50'
const refundRoute = 'POST /api/remittance/remittance/reviews/id-1/refund'
const retryRoute = 'POST /api/remittance/remittance/reviews/id-1/retry'
const confirmRoute = 'POST /api/remittance/remittance/reviews/id-1/confirm-bank-mismatch'
const paidRoute = 'POST /api/remittance/remittance/reviews/id-1/close-as-paid'
const notPaidRoute = 'POST /api/remittance/remittance/reviews/id-1/close-as-not-paid'
const acknowledgeRoute = 'POST /api/remittance/remittance/reviews/id-1/acknowledge-refunded-but-paid'
const closeRefusedRefundRoute = 'POST /api/remittance/remittance/reviews/id-1/close-refused-refund'

const review = {
  remittanceId: 'id-1',
  requestId: 'rm-1',
  fromMembershipId: '7',
  amount: 2500,
  state: 'DEBITED',
  requestedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
  attempts: 3,
  lastError: 'The sender is debited and the credit of the receiver is not confirmed',
  reviewReason: 'SWEEP_GAVE_UP',
  bankAnswer: null,
  bankAnsweredAt: null,
  bankProcessingSince: null,
  bankUnreachedSince: null,
  refusalCode: null,
  refusalMessage: null,
  bankAnswerMismatch: false,
  refundRefusal: null,
  refundRefusedAt: null,
}

const notReached = {
  ...review,
  state: 'TRANSFERRING',
  lastError:
    'The sender is debited and the inquiry about the transfer has not reached the bank, which the sweep keeps asking. Close it as paid or as not paid with the evidence from the bank',
  reviewReason: 'BANK_NOT_REACHED',
  bankAnswer: 'BANK_DID_NOT_ANSWER',
  bankAnsweredAt: '2026-12-06T02:00:00.000Z',
  bankUnreachedSince: '2026-12-06T01:00:00.000Z',
}

const mismatch = {
  ...review,
  state: 'COMPLETED',
  lastError:
    'The bank refused the transfer although its money moved, so the remittance completed. Confirm it with the evidence from the bank',
  reviewReason: 'BANK_ANSWER_MISMATCH',
  bankAnswer: 'REFUSED_BUT_MOVED',
  bankAnsweredAt: '2026-12-06T02:00:00.000Z',
  refusalCode: 'ACCOUNT_CLOSED',
  refusalMessage: 'The account is closed',
  bankAnswerMismatch: true,
}

const refundedButPaid = {
  ...review,
  state: 'REFUNDED',
  lastError:
    'A person closed the transfer as not paid without an answer of the bank and the sender was refunded, and the bank then answered that it paid the receiver, so the money went out twice. Claim it back, then acknowledge it with the evidence',
  reviewReason: 'REFUNDED_BUT_PAID',
  bankAnswer: 'APPLIED',
  bankAnsweredAt: '2026-12-06T03:00:00.000Z',
}

const refundRefused = {
  ...review,
  state: 'REFUNDING',
  lastError:
    'money-service refuses the refund of the sender: the ledger holds no debit of this remittance. Close the refused refund with the evidence of what was done for the sender, which asks the ledger once more',
  reviewReason: 'REFUND_REFUSED',
  refundRefusal: 'NO_DECREASE',
  refundRefusedAt: '2026-12-06T02:00:00.000Z',
}

describe('remittance reviews', () => {
  test('lists the remittances the sweep gave up on with what they wait for', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...topUps,
      [listRoute]: { body: queued([review]) },
    })
    renderApp('/reviews')

    const row = within(await screen.findByRole('row', { name: /rm-1/ }))
    expect(row.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(row.getByText('₩2,500')).toBeInTheDocument()
    expect(row.getByText('DEBITED')).toBeInTheDocument()
    expect(row.getByText(review.lastError)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Refund the sender' })).not.toBeInTheDocument()
  })

  test('says when no remittance needs review', async () => {
    fakeRoutes({ ...signedInAs(), ...topUps, [listRoute]: { body: queued([]) } })
    renderApp('/reviews')

    expect(await screen.findByText('No remittance needs review.')).toBeInTheDocument()
  })

  test('a refund waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([review]) },
      [refundRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'REFUNDED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const refund = await screen.findByRole('button', {
      name: 'Refund the sender',
    })
    expect(refund).toBeDisabled()
    await user.selectOptions(screen.getByLabelText('Reason code for rm-1'), 'CUSTOMER_REQUEST')
    await user.type(screen.getByLabelText('Reason for rm-1'), ' The receiver never got it ')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CASE-1')
    await user.click(refund)

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now REFUNDED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === refundRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'The receiver never got it',
      reference: 'CASE-1',
    })
  })

  test('a remittance whose debit is not confirmed is tried again and not refunded', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...topUps,
      [listRoute]: { body: queued([{ ...review, state: 'REQUESTED' }]) },
      [retryRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'money-service is back')
    expect(screen.getByRole('button', { name: 'Refund the sender' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Try again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now COMPLETED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === retryRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'money-service is back',
    })
  })

  test('shows why a remittance is listed, what the bank answered and why it refused', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...topUps,
      [listRoute]: {
        body: queued([
          { ...mismatch, remittanceId: 'id-2', requestId: 'rm-2' },
          {
            ...review,
            state: 'TRANSFERRING',
            reviewReason: 'BANK_STILL_PROCESSING',
            bankAnswer: 'STILL_PROCESSING',
            bankProcessingSince: '2026-12-06T01:00:00.000Z',
          },
        ]),
      },
    })
    renderApp('/reviews')

    const refused = within(await screen.findByRole('row', { name: /rm-2/ }))
    expect(refused.getByText('The bank refused the transfer although its money moved')).toBeInTheDocument()
    expect(refused.getByText(/Bank answer: The bank refused, but the money moved/)).toBeInTheDocument()
    expect(refused.getByText(/Refusal: ACCOUNT_CLOSED\. The bank said: The account is closed/)).toBeInTheDocument()
    const processing = within(screen.getByRole('row', { name: /rm-1/ }))
    expect(processing.getByText('The bank still processes the transfer')).toBeInTheDocument()
    expect(processing.getByText(/Bank answer: The bank is still processing the transfer/)).toBeInTheDocument()
    expect(processing.queryByText(/Refusal:/)).not.toBeInTheDocument()
  })

  test('a mismatch with the bank is only confirmed, and only with the reference of the evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([mismatch]) },
      [confirmRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const confirm = await screen.findByRole('button', { name: 'Confirm the bank mismatch' })
    expect(screen.queryByRole('button', { name: 'Refund the sender' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Try again' })).not.toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Reason code for rm-1'), 'CONFIRMED_WITH_THE_OTHER_SIDE')
    await user.type(screen.getByLabelText('Reason for rm-1'), 'The bank statement shows the money left')
    expect(confirm).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for rm-1'), 'STATEMENT-7')
    await user.click(confirm)

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now COMPLETED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === confirmRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank statement shows the money left',
      reference: 'STATEMENT-7',
    })
  })

  test('only a transfer the bank still processes or that the inquiry does not reach is closed, and only with a reference', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: {
        body: queued([
          { ...notReached, remittanceId: 'id-2', requestId: 'rm-2' },
          { ...notReached, remittanceId: 'id-3', requestId: 'rm-3', reviewReason: 'BANK_STILL_PROCESSING' },
          review,
          { ...mismatch, remittanceId: 'id-4', requestId: 'rm-4' },
        ]),
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const unreached = within(await screen.findByRole('row', { name: /rm-2/ }))
    expect(unreached.getByText('The inquiry does not reach the bank')).toBeInTheDocument()
    const processing = within(screen.getByRole('row', { name: /rm-3/ }))
    for (const row of [unreached, processing]) {
      expect(row.getByRole('button', { name: 'Close as paid' })).toBeDisabled()
      expect(row.getByRole('button', { name: 'Close as not paid' })).toBeDisabled()
    }
    for (const name of [/rm-1/, /rm-4/]) {
      const other = within(screen.getByRole('row', { name }))
      expect(other.queryByRole('button', { name: 'Close as paid' })).not.toBeInTheDocument()
      expect(other.queryByRole('button', { name: 'Close as not paid' })).not.toBeInTheDocument()
    }
    await user.type(screen.getByLabelText('Reason for rm-2'), 'The bank statement shows it')
    expect(unreached.getByRole('button', { name: 'Close as paid' })).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for rm-2'), 'STATEMENT-7')
    expect(unreached.getByRole('button', { name: 'Close as paid' })).toBeEnabled()
    expect(unreached.getByRole('button', { name: 'Close as not paid' })).toBeEnabled()
  })

  test('closing as paid sends the evidence and says when the person decided', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([notReached]) },
      [paidRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED', decidedBy: 'STAFF', bankAnswer: 'BANK_DID_NOT_ANSWER' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.selectOptions(await screen.findByLabelText('Reason code for rm-1'), 'CONFIRMED_WITH_THE_OTHER_SIDE')
    await user.type(screen.getByLabelText('Reason for rm-1'), 'The bank statement shows the money left')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'STATEMENT-7')
    await user.click(screen.getByRole('button', { name: 'Close as paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now COMPLETED.')
    expect(screen.getByRole('status')).not.toHaveTextContent('The bank answered')
    const sent = received.find((request) => `${request.method} ${request.url}` === paidRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank statement shows the money left',
      reference: 'STATEMENT-7',
    })
  })

  test('closing as not paid says when the answer of the bank decided instead of the person', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...topUps,
      [listRoute]: { body: queued([{ ...notReached, reviewReason: 'BANK_STILL_PROCESSING' }]) },
      [notPaidRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'COMPLETED', decidedBy: 'BANK', bankAnswer: 'APPLIED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'The receiver says nothing came')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CASE-9')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The bank answered: The bank moved the money. Its answer decided instead of yours. The remittance is now COMPLETED.',
    )
    expect(received.some((request) => `${request.method} ${request.url}` === notPaidRoute)).toBe(true)
  })

  test('a closing above the amount one person may move says that it waits for approval', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([notReached]) },
      [notPaidRoute]: {
        status: 202,
        body: {
          approvalId: 7,
          action: 'CLOSE_AS_NOT_PAID',
          subject: 'remittance:review:id-1',
          amount: 250000,
          needed: 'SECOND_PERSON',
          why: 'AMOUNT',
          requestedBy: 'jay',
          reasonCode: 'SYSTEM_FAULT',
          reason: 'The receiver says nothing came',
          reference: 'CASE-9',
          status: 'WAITING',
          outcome: null,
          requestedAt: '2026-12-07T01:00:00.000Z',
          decisions: [],
        },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'The receiver says nothing came')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CASE-9')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The action waits for approval 7: A second person must approve it before it runs.',
    )
  })

  test.each([
    ['BANK_VOIDED', 'The bank cancelled the transfer, so the sender was refunded.'],
    [
      'CLOSED_WITHOUT_THE_BANK',
      'The bank did not answer the cancel, so you closed the transfer as not paid and the sender was refunded. The sweep keeps asking the bank.',
    ],
  ])('closing as not paid with the outcome %s says who ended the transfer', async (outcome, said) => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([notReached]) },
      [notPaidRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'REFUNDED', decidedBy: 'STAFF', outcome, bankAnswer: null },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'The receiver says nothing came')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CASE-9')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent(`${said} The remittance is now REFUNDED.`)
  })

  test('a refunded remittance the bank paid is only acknowledged, and only with the reference of the evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([refundedButPaid]) },
      [acknowledgeRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'REFUNDED' },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const row = within(await screen.findByRole('row', { name: /rm-1/ }))
    expect(row.getByText('The bank paid a transfer a person closed as not paid')).toBeInTheDocument()
    const acknowledge = row.getByRole('button', { name: 'Acknowledge the money claimed back' })
    for (const other of ['Try again', 'Refund the sender', 'Close as paid', 'Close as not paid', 'Confirm the bank mismatch']) {
      expect(row.queryByRole('button', { name: other })).not.toBeInTheDocument()
    }
    await user.type(screen.getByLabelText('Reason for rm-1'), 'The receiver returned the money')
    expect(acknowledge).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for rm-1'), 'CLAIM-3')
    await user.click(acknowledge)

    expect(await screen.findByRole('status')).toHaveTextContent('The remittance is now REFUNDED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === acknowledgeRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The receiver returned the money',
      reference: 'CLAIM-3',
    })
  })

  test('a refund the ledger refuses says why, and is tried again or closed with the reference of the evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([refundRefused]) },
      [closeRefusedRefundRoute]: {
        body: {
          remittanceId: 'id-1',
          remittanceStatus: 'REFUND_CLOSED',
          decidedBy: 'STAFF',
          outcome: 'REFUND_CLOSED',
          bankAnswer: null,
          refundRefusal: 'NO_DECREASE',
        },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const row = within(await screen.findByRole('row', { name: /rm-1/ }))
    expect(row.getByText('The ledger refuses the refund of the sender')).toBeInTheDocument()
    expect(row.getByText(refundRefused.lastError)).toBeInTheDocument()
    expect(row.getByText('Refund refusal: The ledger has no debit under this request id')).toBeInTheDocument()
    expect(row.getByRole('button', { name: 'Try again' })).toBeInTheDocument()
    const close = row.getByRole('button', { name: 'Close the refused refund' })
    for (const other of ['Refund the sender', 'Close as paid', 'Close as not paid', 'Confirm the bank mismatch']) {
      expect(row.queryByRole('button', { name: other })).not.toBeInTheDocument()
    }
    await user.type(screen.getByLabelText('Reason for rm-1'), 'The sender was paid back by an adjustment')
    expect(close).toBeDisabled()
    await user.type(screen.getByLabelText('Reference for rm-1'), 'ADJ-7')
    await user.click(close)

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The ledger still refuses the refund, so you closed it and the sender stays debited. The remittance is now REFUND_CLOSED.',
    )
    const sent = received.find((request) => `${request.method} ${request.url}` === closeRefusedRefundRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The sender was paid back by an adjustment',
      reference: 'ADJ-7',
    })
  })

  test('closing a refused refund says when the ledger decided instead of the person', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...topUps,
      [listRoute]: { body: queued([refundRefused]) },
      [closeRefusedRefundRoute]: {
        body: { remittanceId: 'id-1', remittanceStatus: 'REFUNDED', decidedBy: 'LEDGER', outcome: 'LEDGER_REFUNDED', bankAnswer: null },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for rm-1'), 'Checked')
    await user.type(screen.getByLabelText('Reference for rm-1'), 'ADJ-7')
    await user.click(screen.getByRole('button', { name: 'Close the refused refund' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The ledger took the refund now, so the sender has the money back and nothing was closed by hand. The remittance is now REFUNDED.',
    )
  })

  test('pages the remittances oldest first after the mark of the page before and back to the oldest', async () => {
    const mark = '1764982800000000.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...topUps,
      [listRoute]: { body: { reviews: [review], nextAfter: mark, total: 2 } },
      [`${listRoute}&after=${encodeURIComponent(mark)}`]: {
        body: { reviews: [{ ...review, remittanceId: 'id-2', requestId: 'rm-2' }], nextAfter: null, total: 2 },
      },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /rm-1/ })).toBeInTheDocument()
    expect(screen.getByText('2 remittances wait for review, the oldest first.')).toBeInTheDocument()
    const pages = screen.getByRole('navigation', { name: 'Pages of the remittances to review' })
    await user.click(within(pages).getByRole('button', { name: 'Next' }))
    expect(await screen.findByRole('row', { name: /rm-2/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /rm-1/ })).not.toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Oldest' }))
    expect(await screen.findByRole('row', { name: /rm-1/ })).toBeInTheDocument()
  })
})
