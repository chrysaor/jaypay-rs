import { fakeRoutes, heldReply, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const unconfirmedRoute = 'GET /api/payment/settlement/payouts?status=UNCONFIRMED&size=50'
const paidRoute = 'GET /api/payment/settlement/payouts?status=PAID&size=50'
const refusedRoute = 'GET /api/payment/settlement/payouts?status=REFUSED&size=50'
const askRoute = 'POST /api/payment/settlement/payouts/5/ask-again'
const reviewRoute = 'GET /api/payment/settlement/payouts?status=NEEDS_REVIEW&size=50'
const closeRoute = 'POST /api/payment/settlement/payouts/5/close-as-not-paid'
const newAttemptRoute = 'POST /api/payment/settlement/payouts/6/new-attempt'
const despiteRoute = 'GET /api/payment/settlement/payouts?status=PAID_DESPITE_REFUSAL&size=50'
const acknowledgeRoute = 'POST /api/payment/settlement/payouts/7/acknowledge'
const closedButPaidRoute = 'GET /api/payment/settlement/payouts?status=CLOSED_BUT_PAID&size=50'
const closedAsNotPaidRoute = 'GET /api/payment/settlement/payouts?status=CLOSED_AS_NOT_PAID&size=50'
const acknowledgeClosedButPaidRoute = 'POST /api/payment/settlement/payouts/10/acknowledge-closed-but-paid'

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
const newerBatch = '019f0000-0000-7000-8000-000000000041'
const olderBatch = '019f0000-0000-7000-8000-000000000040'
const batchPayout = {
  ...payout,
  payoutId: null,
  publicId: null,
  requestId: `payout-batch-${newerBatch}`,
  paymentId: null,
  attempt: null,
  paymentStatus: null,
  bankName: null,
  bankAccountNumber: null,
  batchId: newerBatch,
  payoutDay: '2026-12-07',
  paymentCount: 3,
  transactionNumber: null,
  returnNumber: null,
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

describe('payouts', () => {
  test.each([
    ['settlement-operator', '10••••42'],
    ['settlement-manager', '1000000042'],
  ] as const)('a %s sees the member id of the merchant as %s', async (role, shown) => {
    fakeRoutes({
      ...signedInAs(role, ['merchant-operations']),
      [unconfirmedRoute]: { body: { payouts: [{ ...payout, merchantId: '1000000042' }], nextBefore: null } },
    })
    renderApp('/payouts')

    expect(within(await screen.findByRole('row', { name: /settlement-42/ })).getByText(shown)).toBeInTheDocument()
  })

  test('shows the public id of a payout first and its internal id next to it', async () => {
    const publicId = 'po_019b2f6c7d8e7a1b9c3d4e5f0a0b0c0d'
    fakeRoutes({ ...signedInAs('settlement-operator'), [unconfirmedRoute]: { body: { payouts: [{ ...payout, publicId }], nextBefore: null } } })
    renderApp('/payouts')

    const row = within(await screen.findByRole('row', { name: /settlement-42/ }))
    expect(row.getByRole('button', { name: publicId })).toHaveTextContent('po_019b…0a0b0c0d')
    expect(row.getByText('#5')).toBeInTheDocument()
  })

  test('lists the payouts of the chosen status without an action for a settlement operator', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: null } },
      [refusedRoute]: { body: { payouts: [refused], nextBefore: null } },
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
    expect(refusal.getByText('No such account')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send a new attempt' })).not.toBeInTheDocument()
  })
  test('offers every payout status of the settlement', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator'), [unconfirmedRoute]: { body: { payouts: [], nextBefore: null } } })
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
  test('a settlement manager sends a new attempt after a refusal with the reason', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unconfirmedRoute]: { body: { payouts: [], nextBefore: null } },
      [refusedRoute]: { body: { payouts: [refused], nextBefore: null } },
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
      ...signedInAs('settlement-manager'),
      [reviewRoute]: { body: { payouts: [review], nextBefore: null } },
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
  test('a payout closed as not paid without the bank says that no new attempt is sent until the bank answers', async () => {
    const review = { ...payout, payoutStatus: 'NEEDS_REVIEW' }
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [reviewRoute]: { body: { payouts: [review], nextBefore: null } },
      [closeRoute]: { body: { ...review, payoutStatus: 'CLOSED_AS_NOT_PAID', outcome: 'CLOSED_WITHOUT_THE_BANK' } },
    })
    renderApp('/payouts?status=NEEDS_REVIEW')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for settlement-42'), 'The statement shows no transfer')
    await user.type(screen.getByLabelText('Reference for settlement-42'), 'STATEMENT-12')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The payout is closed as not paid without the bank, so no new attempt is sent until the bank answers that it did not pay.',
    )
    expect(screen.getByRole('status')).not.toHaveTextContent('the next run sends a new attempt')
  })
  test('a close whose amount needs more people says which approval it waits for', async () => {
    const review = { ...payout, payoutStatus: 'NEEDS_REVIEW' }
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [reviewRoute]: { body: { payouts: [review], nextBefore: null } },
      [closeRoute]: {
        status: 202,
        body: {
          approvalId: 12,
          action: 'CLOSE_AS_NOT_PAID',
          subject: 'payment:payout:5',
          amount: 9700,
          needed: 'SECOND_PERSON',
          why: 'AMOUNT',
          requestedBy: 'jay',
          reasonCode: 'SYSTEM_FAULT',
          reason: 'The statement shows no transfer',
          reference: 'STATEMENT-12',
          status: 'WAITING',
          outcome: null,
          requestedAt: '2026-12-07T01:00:00.000Z',
          decisions: [],
        },
      },
    })
    renderApp('/payouts?status=NEEDS_REVIEW')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for settlement-42'), 'The statement shows no transfer')
    await user.type(screen.getByLabelText('Reference for settlement-42'), 'STATEMENT-12')
    await user.click(screen.getByRole('button', { name: 'Close as not paid' }))

    expect(await screen.findByRole('status')).toHaveTextContent(
      'The action waits for approval 12: A second settlement manager must approve it before it runs.',
    )
  })
  test('a refusal whose money moved is acknowledged once', async () => {
    const despite = { ...refused, payoutId: 7, requestId: 'settlement-44', payoutStatus: 'PAID_DESPITE_REFUSAL', paymentStatus: 'SETTLED' }
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [despiteRoute]: { body: { payouts: [despite, { ...despite, payoutId: 9, requestId: 'settlement-45', acknowledgedAt: '2026-12-06T02:00:00.000Z' }], nextBefore: null } },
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
      ...signedInAs('settlement-manager'),
      [closedButPaidRoute]: { body: { payouts: [closedButPaid], nextBefore: null } },
      [acknowledgeClosedButPaidRoute]: { body: { ...closedButPaid, paymentStatus: 'SETTLED', acknowledgedAt: '2026-12-06T03:00:00.000Z' } },
    })
    renderApp('/payouts?status=CLOSED_BUT_PAID')
    const user = userEvent.setup()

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
      ...signedInAs('settlement-operator'),
      [closedAsNotPaidRoute]: {
        body: {
          payouts: [
            { ...payout, payoutStatus: 'CLOSED_AS_NOT_PAID', outcome: 'BANK_VOIDED' },
            { ...payout, payoutId: 11, requestId: 'settlement-47', payoutStatus: 'CLOSED_AS_NOT_PAID', outcome: 'BANK_SAID_NOT_PAID' },
          ],
          nextBefore: null,
        },
      },
    })
    renderApp('/payouts?status=CLOSED_AS_NOT_PAID')

    expect(within(await screen.findByRole('row', { name: /settlement-42/ })).getByText('The bank voided it')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /settlement-47/ })).getByText('The bank said it was not paid')).toBeInTheDocument()
  })
  test('an ask waits for a reason and sends the reason code, the reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: null } },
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
      ...signedInAs('settlement-manager'),
      [unconfirmedRoute]: { body: { payouts: [{ ...payout, lastAttempt: false }], nextBefore: null } },
    })
    renderApp('/payouts')

    const row = within(await screen.findByRole('row', { name: /settlement-42/ }))
    expect(row.getByText('PAID, a later attempt followed')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
  })

  test('pages the payouts of a status from a cursor kept in the address and starts again on another status', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: 5 } },
      [`${unconfirmedRoute}&before=5`]: { body: { payouts: [{ ...payout, payoutId: 4, requestId: 'settlement-41' }], nextBefore: 4 } },
      [`${unconfirmedRoute}&before=4`]: {
        body: { payouts: [{ ...payout, payoutId: 3, requestId: 'settlement-40' }], nextBefore: null },
      },
      [refusedRoute]: { body: { payouts: [refused], nextBefore: null } },
    })
    renderApp('/payouts?status=UNCONFIRMED&trail=5')
    const user = userEvent.setup()

    const pages = () => within(screen.getByRole('navigation', { name: 'Pages' }))
    expect(await screen.findByRole('row', { name: /settlement-41/ })).toBeInTheDocument()
    expect(pages().getByText('Page 2')).toBeInTheDocument()
    await user.click(pages().getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /settlement-40/ })).toBeInTheDocument()
    expect(pages().getByText('Page 3')).toBeInTheDocument()
    expect(pages().getByRole('button', { name: 'Older' })).toBeDisabled()
    await user.click(pages().getByRole('button', { name: 'Newer' }))
    expect(await screen.findByRole('row', { name: /settlement-41/ })).toBeInTheDocument()
    await user.click(pages().getByRole('button', { name: 'Newest' }))
    expect(await screen.findByRole('row', { name: /settlement-42/ })).toBeInTheDocument()
    expect(pages().getByRole('button', { name: 'Newer' })).toBeDisabled()

    await user.click(pages().getByRole('button', { name: 'Older' }))
    await screen.findByRole('row', { name: /settlement-41/ })
    await user.selectOptions(screen.getByLabelText('Payout status'), 'REFUSED')
    expect(await screen.findByRole('row', { name: /settlement-43/ })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
    expect(new Set(received.map((request) => request.url).filter((url) => url.includes('/payouts?')))).toEqual(new Set([
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=5',
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=4',
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50',
      '/api/payment/settlement/payouts?status=REFUSED&size=50',
    ]))
  })

  test('pages from the mark of a batch to the payouts of the old sender, whose mark is a number', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: `batch-${newerBatch}` } },
      [`${unconfirmedRoute}&before=batch-${newerBatch}`]: { body: { payouts: [{ ...payout, payoutId: 4, requestId: 'settlement-41' }], nextBefore: 4 } },
      [`${unconfirmedRoute}&before=4`]: {
        body: { payouts: [{ ...payout, payoutId: 3, requestId: 'settlement-40' }], nextBefore: null },
      },
      [refusedRoute]: { body: { payouts: [refused], nextBefore: null } },
    })
    renderApp(`/payouts?status=UNCONFIRMED&trail=batch-${newerBatch}`)
    const user = userEvent.setup()

    const pages = () => within(screen.getByRole('navigation', { name: 'Pages' }))
    expect(await screen.findByRole('row', { name: /settlement-41/ })).toBeInTheDocument()
    expect(pages().getByText('Page 2')).toBeInTheDocument()
    await user.click(pages().getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /settlement-40/ })).toBeInTheDocument()
    expect(pages().getByText('Page 3')).toBeInTheDocument()
    expect(pages().getByRole('button', { name: 'Older' })).toBeDisabled()
    await user.click(pages().getByRole('button', { name: 'Newer' }))
    expect(await screen.findByRole('row', { name: /settlement-41/ })).toBeInTheDocument()
    await user.click(pages().getByRole('button', { name: 'Newest' }))
    expect(await screen.findByRole('row', { name: /settlement-42/ })).toBeInTheDocument()
    expect(pages().getByRole('button', { name: 'Newer' })).toBeDisabled()

    await user.click(pages().getByRole('button', { name: 'Older' }))
    await screen.findByRole('row', { name: /settlement-41/ })
    await user.selectOptions(screen.getByLabelText('Payout status'), 'REFUSED')
    expect(await screen.findByRole('row', { name: /settlement-43/ })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
    expect(new Set(received.map((request) => request.url).filter((url) => url.includes('/payouts?')))).toEqual(new Set([
      `/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=batch-${newerBatch}`,
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=4',
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50',
      '/api/payment/settlement/payouts?status=REFUSED&size=50',
    ]))
  })

  test.each([
    ['5,4', '4'],
    [`batch-${newerBatch},batch-${olderBatch},5`, '5'],
    [`batch-${newerBatch},batch-${olderBatch}`, `batch-${olderBatch}`],
  ])('a link with the trail %s opens its third page or later', async (trail, before) => {
    const received = fakeRoutes({
      ...signedInAs('settlement-operator'),
      [`${unconfirmedRoute}&before=${before}`]: { body: { payouts: [payout], nextBefore: 3 } },
      [`${unconfirmedRoute}&before=3`]: { body: { payouts: [{ ...payout, payoutId: 2, requestId: 'settlement-39' }], nextBefore: null } },
    })
    const user = renderApp(`/payouts?status=UNCONFIRMED&trail=${trail}`)

    expect(await screen.findByRole('row', { name: /settlement-42/ })).toBeInTheDocument()
    expect(screen.getByText(`Page ${String(trail.split(',').length + 1)}`)).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /settlement-39/ })).toBeInTheDocument()
    expect(received.map((request) => request.url).filter((url) => url.includes('/payouts?'))).toEqual([
      `/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=${before}`,
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50&before=3',
    ])
    await user.click(screen.getByRole('button', { name: 'Newer' }))
    expect(await screen.findByRole('row', { name: /settlement-42/ })).toBeInTheDocument()
  })

  test.each(['5,x', 'batch-', 'batch-0', 'prepared-1', newerBatch, '05', 'x'])('a trail with %s, which is no mark of a payout, opens the newest page', async (mark) => {
    const received = fakeRoutes({ ...signedInAs('settlement-operator'), [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: null } } })
    renderApp(`/payouts?status=UNCONFIRMED&trail=4,${mark}`)

    expect(await screen.findByRole('row', { name: /settlement-42/ })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
    expect(received.map((request) => request.url).filter((url) => url.includes('/payouts?'))).toEqual([
      '/api/payment/settlement/payouts?status=UNCONFIRMED&size=50',
    ])
  })

  test('a batch stands beside a payout of the old sender with its payout day, how many payments it pays and no action', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unconfirmedRoute]: { body: { payouts: [batchPayout, payout], nextBefore: null } },
    })
    renderApp('/payouts')

    const row = within(await screen.findByRole('row', { name: new RegExp(newerBatch) }))
    expect(row.getByText('Batch of 2026-12-07')).toBeInTheDocument()
    expect(row.getByText('3 payments')).toBeInTheDocument()
    expect(row.getByText('₩9,700')).toBeInTheDocument()
    expect(row.getByText('Registered payout account')).toBeInTheDocument()
    expect(row.getByText('Not yet, 2 min')).toBeInTheDocument()
    expect(row.getByText('None')).toBeInTheDocument()
    expect(row.queryByText(/null/)).not.toBeInTheDocument()
    expect(row.queryByRole('button', { name: 'Ask the bank again' })).not.toBeInTheDocument()
    expect(row.queryByRole('textbox')).not.toBeInTheDocument()
    const old = within(screen.getByRole('row', { name: /settlement-42/ }))
    expect(old.getByText('jaybank 100-1')).toBeInTheDocument()
    expect(old.getByText('#42, attempt 1')).toBeInTheDocument()
    expect(old.queryByText(/^Batch of/)).not.toBeInTheDocument()
    expect(old.getByRole('button', { name: 'Ask the bank again' })).toBeInTheDocument()
    expect(screen.getByText(/A batch pays the payments of one merchant for one payout day in one transfer/)).toBeInTheDocument()
  })

  test('a batch the ledger confirmed names the transaction of the bank and the return that followed', async () => {
    const paid = { ...batchPayout, paymentCount: 1, payoutStatus: 'PAID', answeredAt: '2026-12-06T01:00:05.000Z', transactionNumber: 101 }
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [unconfirmedRoute]: { body: { payouts: [], nextBefore: null } },
      [paidRoute]: {
        body: {
          payouts: [paid, { ...paid, batchId: olderBatch, requestId: `payout-batch-${olderBatch}`, returnNumber: 102 }],
          nextBefore: null,
        },
      },
    })
    renderApp('/payouts?status=PAID')

    const row = within(await screen.findByRole('row', { name: new RegExp(newerBatch) }))
    expect(row.getByText(/bank transaction 101$/)).toBeInTheDocument()
    expect(row.getByText('1 payment')).toBeInTheDocument()
    const returned = within(screen.getByRole('row', { name: new RegExp(olderBatch) }))
    expect(returned.getByText(/bank transaction 101, returned as 102$/)).toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: 'Payout action' })).not.toBeInTheDocument()
  })

  test('another status shows none of the payouts of the status before while its own load', async () => {
    const refusals = heldReply()
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [unconfirmedRoute]: { body: { payouts: [payout], nextBefore: null } },
      [refusedRoute]: refusals.reply,
    })
    renderApp('/payouts')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /settlement-42/ })
    await user.selectOptions(screen.getByLabelText('Payout status'), 'REFUSED')

    expect(screen.queryByRole('row', { name: /settlement-42/ })).not.toBeInTheDocument()
    refusals.release({ body: { payouts: [refused], nextBefore: null } })
    expect(await screen.findByRole('row', { name: /settlement-43/ })).toBeInTheDocument()
  })
})
