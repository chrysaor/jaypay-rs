import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

const listRoute = 'GET /api/wallet/wallet/reviews?size=50'
const oneRoute = 'GET /api/wallet/wallet/reviews/w-1'
const askRoute = 'POST /api/wallet/wallet/reviews/w-1/ask-again'
const resolveRoute = 'POST /api/wallet/wallet/reviews/w-1/resolve'

const others = {
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: { reviews: [], nextAfter: null, total: 0 } },
  'GET /api/payment/payment/reviews?size=50': { body: { reviews: [], nextAfter: null, total: 0 } },
  'GET /api/payment/payment/reviews/paid-despite-close?size=50': { body: { payments: [], nextAfter: null, total: 0 } },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}

const asked = {
  action: 'ASK_AGAIN',
  outcome: 'UNCONFIRMED',
  observed: 'UNCONFIRMED',
  staff: 'kim',
  reasonCode: 'SYSTEM_FAULT',
  reason: 'The bank was down',
  reference: null,
  approvalId: null,
  actedAt: '2026-12-25T03:00:00.000Z',
}

const review = {
  requestId: 'w-1',
  membershipId: '7',
  amount: 5000,
  status: 'REVIEW_NEEDED',
  reason: 'REFUND_UNCONFIRMED',
  attempts: 1,
  step: null,
  error: null,
  requestedAt: '2026-12-25T01:00:00.000Z',
  waitingSince: '2026-12-25T02:00:00.000Z',
  refundSafety: 'UNKNOWN',
  approvalId: null,
  pending: null,
  actions: [asked],
}

const holdings = {
  ledger: { ownedByWalletService: true, status: 'ROLLBACK_UNCONFIRMED', amount: 5000 },
  moneyService: { started: false, status: null, amount: null },
  bank: { charge: 'MOVED', amount: 5000 },
  movedWithoutAnOwner: false,
}

function queue(reviews: object[], nextAfter: string | null = null, total = reviews.length) {
  return { body: { reviews, nextAfter, total } }
}

function waits(change: object = {}, held: object = {}) {
  const row = { ...review, ...change }
  return { ...others, [listRoute]: queue([row]), [oneRoute]: { body: { ...row, ...holdings, ...held } } }
}

const actionNames = ['Ask the bank again', 'Resolve as charged', 'Resolve as refunded']

async function opened() {
  const user = userEvent.setup()
  const list = await region('Top-ups')
  await user.click(await list.findByRole('button', { name: 'Look into top-up w-1' }))
  const one = await region('Top-up w-1')
  await one.findByText('What each side holds')
  return { user, one, list }
}

function offered(one: Awaited<ReturnType<typeof region>>) {
  return actionNames.filter((name) => one.queryByRole('button', { name }) !== null)
}

describe('top-ups that wait for a person', () => {
  test('lists each with why it waits and what the bank said about its refund, and pages to the end', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...others,
      [listRoute]: queue([review], '5.w-1', 2),
      'GET /api/wallet/wallet/reviews?size=50&after=5.w-1': queue(
        [{ ...review, requestId: 'w-2', status: 'LEDGER_REFUSED', reason: null, attempts: null, step: 'Credit', error: 'TOP_UP_OPENED_ELSEWHERE', refundSafety: null, actions: [] }],
        null,
        2,
      ),
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const list = await region('Top-ups')
    const row = within(await list.findByRole('row', { name: /w-1/ }))
    expect(row.getByText('The refund of the charge is not confirmed')).toBeInTheDocument()
    expect(row.getByText(/The bank has not said how the refund ended/)).toBeInTheDocument()
    expect(row.getByText(/Last answer: The bank did not confirm it/)).toBeInTheDocument()
    expect(list.getByText('2 top-ups wait for a person, the oldest first.')).toBeInTheDocument()
    await user.click(within(list.getByRole('navigation', { name: 'Pages of the top-ups to review' })).getByRole('button', { name: 'Next' }))
    const refused = within(await list.findByRole('row', { name: /w-2/ }))
    expect(refused.getByText(/The ledger refused the step Credit: TOP_UP_OPENED_ELSEWHERE/)).toBeInTheDocument()
  })

  test('a viewer reads what the ledger and the bank hold and what was done, and gets no action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...waits({ refundSafety: 'NEVER_REQUESTED' }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(one.getByText('ROLLBACK_UNCONFIRMED, ₩5,000')).toBeInTheDocument()
    expect(one.getByText('The charge moved ₩5,000')).toBeInTheDocument()
    expect(one.getByText(/The bank was down/)).toBeInTheDocument()
    expect(offered(one)).toEqual([])
    expect(one.queryByLabelText('Reason for w-1')).not.toBeInTheDocument()
  })

  test.each([
    ['UNKNOWN', ['Ask the bank again']],
    ['NEVER_REQUESTED', actionNames],
    ['TERMINAL_NO_REFUND', ['Resolve as charged', 'Resolve as refunded']],
    ['ROLLBACK_COMPLETED', ['Ask the bank again', 'Resolve as refunded']],
    ['CONFLICT', []],
  ])('with the refund at %s it offers %j and nothing else', async (refundSafety, names) => {
    fakeRoutes({ ...signedInAs('OPERATOR'), ...waits({ refundSafety }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(offered(one)).toEqual(names)
  })

  test.each([
    ['did not move', { bank: { charge: 'NOT_MOVED', amount: null } }],
    ['is not known', { bank: { charge: 'UNKNOWN', amount: null } }],
    ['moved another amount', { bank: { charge: 'MOVED', amount: 4000 } }],
    ['got no answer', { bank: null }],
  ])('a charge that %s is not resolved as charged', async (_, held) => {
    fakeRoutes({ ...signedInAs('OPERATOR'), ...waits({ refundSafety: 'TERMINAL_NO_REFUND' }, held) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(offered(one)).toEqual(['Resolve as refunded'])
    expect(one.getByText(/The bank does not confirm that the charge moved this amount/)).toBeInTheDocument()
  })

  test('an action that began and did not end is the only one offered', async () => {
    const pending = { action: 'REFUNDED', staff: 'lee', startedAt: '2026-12-25T04:00:00.000Z', leasedUntil: '2026-12-25T04:05:00.000Z' }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...waits({ refundSafety: 'NEVER_REQUESTED', pending }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(offered(one)).toEqual(['Resolve as refunded'])
    expect(one.getByText(/lee began to resolve it as refunded/)).toBeInTheDocument()
  })

  test('a question to the bank that did not end is finished also after the bank refused the refund', async () => {
    const pending = { action: 'ASK_AGAIN', staff: 'lee', startedAt: '2026-12-25T04:00:00.000Z', leasedUntil: '2026-12-25T04:05:00.000Z' }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...waits({ refundSafety: 'TERMINAL_NO_REFUND', pending }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(offered(one)).toEqual(['Ask the bank again'])
  })

  test('a resolution that waits for a second person is not asked for twice and leads to the approvals', async () => {
    fakeRoutes({ ...signedInAs('OPERATOR'), ...waits({ refundSafety: 'NEVER_REQUESTED', approvalId: 12 }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(offered(one)).toEqual(['Ask the bank again'])
    expect(one.getByRole('link', { name: 'Approval 12' })).toHaveAttribute('href', '/approvals')
  })

  test('an operator asks the bank again with a reason and reads the new state', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...waits(),
      [askRoute]: { body: { requestId: 'w-1', action: 'ASK_AGAIN', outcome: 'REFUSED', status: 'REVIEW_NEEDED', attempts: 2 } },
    })
    renderApp('/reviews')

    const { user, one } = await opened()
    const ask = one.getByRole('button', { name: 'Ask the bank again' })
    expect(ask).toBeDisabled()
    await user.type(one.getByLabelText('Reason for w-1'), ' The bank is back ')
    const before = received.filter((request) => request.url === '/api/wallet/wallet/reviews/w-1').length
    await user.click(ask)

    expect(await one.findByRole('status')).toHaveTextContent('The bank refused it. The top-up still waits for a person.')
    expect(jsonBody(received.find((request) => request.method === 'POST' && request.url.endsWith('/ask-again')))).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank is back',
    })
    await waitFor(() => {
      expect(received.filter((request) => request.url === '/api/wallet/wallet/reviews/w-1').length).toBeGreaterThan(before)
    })
  })

  test('a resolution needs the reference of the evidence and says how the top-up ended', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...waits({ refundSafety: 'TERMINAL_NO_REFUND' }),
      [resolveRoute]: { body: { requestId: 'w-1', action: 'RESOLVE', outcome: 'CHARGED', status: 'SUCCEEDED', attempts: 1 } },
    })
    renderApp('/reviews')

    const { user, one } = await opened()
    await user.type(one.getByLabelText('Reason for w-1'), 'The bank kept the money')
    expect(one.getByRole('button', { name: 'Resolve as charged' })).toBeDisabled()
    await user.type(one.getByLabelText('Reference for w-1'), 'BANK-7')
    await user.click(one.getByRole('button', { name: 'Resolve as charged' }))

    expect(await one.findByRole('status')).toHaveTextContent('The amount was credited to the wallet, and the top-up left this list.')
    expect(offered(one)).toEqual([])
    expect(jsonBody(received.find((request) => `${request.method} ${request.url}` === resolveRoute))).toEqual({
      outcome: 'CHARGED',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank kept the money',
      reference: 'BANK-7',
    })
  })

  test('a resolution over the amount one person settles says which approval it waits for', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...waits({ refundSafety: 'TERMINAL_NO_REFUND' }),
      [resolveRoute]: {
        status: 202,
        body: {
          approvalId: 12,
          action: 'RESOLVE',
          subject: 'wallet:top-up:w-1',
          amount: 5000,
          needed: 'SECOND_PERSON',
          why: 'AMOUNT',
          requestedBy: 'jay',
          reasonCode: 'OTHER',
          reason: 'Paid back',
          reference: 'BANK-7',
          status: 'WAITING',
          outcome: null,
          requestedAt: '2026-12-25T05:00:00.000Z',
          detail: { requestId: 'w-1', outcome: 'REFUNDED' },
          decisions: [],
        },
      },
    })
    renderApp('/reviews')

    const { user, one } = await opened()
    await user.type(one.getByLabelText('Reason for w-1'), 'Paid back')
    await user.type(one.getByLabelText('Reference for w-1'), 'BANK-7')
    await user.click(one.getByRole('button', { name: 'Resolve as refunded' }))

    expect(await one.findByRole('status')).toHaveTextContent('The action waits for approval 12')
  })

  test('a refused action keeps the reason and reads the top-up again', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...waits(),
      [askRoute]: { status: 503, body: { error: 'NOT_CONFIRMED', message: 'Another service did not answer. Send the same request again.' } },
    })
    renderApp('/reviews')

    const { user, one } = await opened()
    await user.type(one.getByLabelText('Reason for w-1'), 'The bank is back')
    const reads = () => received.filter((request) => `${request.method} ${request.url}` === oneRoute).length
    const before = reads()
    await user.click(one.getByRole('button', { name: 'Ask the bank again' }))

    expect(await one.findByRole('alert')).toHaveTextContent('Another service did not answer.')
    expect(one.getByLabelText('Reason for w-1')).toHaveValue('The bank is back')
    await waitFor(() => {
      expect(reads()).toBeGreaterThan(before)
    })
  })

  test('money of the bank that nobody owns is named, and a top-up the ledger refused gets no action', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...waits(
        { status: 'LEDGER_REFUSED', reason: null, attempts: null, step: 'Credit', error: 'TOP_UP_OPENED_ELSEWHERE', refundSafety: null, actions: [] },
        { ledger: { ownedByWalletService: false, status: null, amount: null }, movedWithoutAnOwner: true },
      ),
    })
    renderApp('/reviews')

    const { one } = await opened()
    expect(one.getByText('The ledger does not keep it for wallet-service')).toBeInTheDocument()
    expect(one.getByText(/The bank moved this money and no wallet has it/)).toBeInTheDocument()
    expect(offered(one)).toEqual([])
  })

  test('a side that did not answer is said to be missing', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...waits({}, { ledger: null, moneyService: null, bank: null, movedWithoutAnOwner: null }) })
    renderApp('/reviews')

    const { one } = await opened()
    expect(one.getAllByText('No answer')).toHaveLength(3)
  })
})
