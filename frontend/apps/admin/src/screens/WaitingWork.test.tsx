import { fakeRoutes, heldReply } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

type LateRows = { deadlines: object[]; messages: object[]; setAside: object[] }

function lateRoutes({ deadlines, messages, setAside }: LateRows) {
  const queue = (field: string, rows: object[]) => ({ body: { [field]: rows, nextAfter: null, total: rows.length } })
  return {
    'GET /api/money/money/late-work/deadlines?size=50': queue('deadlines', deadlines),
    'GET /api/money/money/late-work/messages?size=50': queue('messages', messages),
    'GET /api/money/money/late-work/set-aside?size=50': queue('setAside', setAside),
  }
}

function queued<T>(reviews: T[]) {
  return { reviews, nextAfter: null, total: reviews.length }
}

const topUpsRoute = 'GET /api/money/money/reviews?size=50'
const directRoute = 'GET /api/money/ledger/clearing/direct-top-ups?size=50'
const remittancesRoute = 'GET /api/remittance/remittance/reviews?size=50'
const paymentsRoute = 'GET /api/payment/payment/reviews?size=50'
const pendingRoute = 'GET /api/membership/memberships/pending-accounts?size=50'
const resolveRoute = 'POST /api/money/money/reviews/r-1/resolve'

const nothingWaits = {
  [topUpsRoute]: { body: queued([]) },
  [directRoute]: { body: { directTopUps: [], nextAfter: null, total: 0 } },
  [remittancesRoute]: { body: queued([]) },
  [paymentsRoute]: { body: queued([]) },
  ...lateRoutes({ deadlines: [], messages: [], setAside: [] }),
  [pendingRoute]: { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}

const topUp = {
  requestId: 'r-1',
  membershipId: '7',
  amount: 700,
  state: 'ROLLBACK_UNCONFIRMED',
  reviewNeededAt: '2026-12-06T04:00:00.000Z',
  ageSeconds: 3600,
  attempts: 14,
  lastError: 'The bank has not confirmed the refund',
  deadlineId: null,
}

const everySource = {
  [topUpsRoute]: { body: queued([topUp]) },
  [directRoute]: {
    body: {
      directTopUps: [{ requestId: 't-9', membershipId: '8', amount: 900, openedAt: '2026-12-06T02:00:00.000Z', ageSeconds: 1 }],
      nextAfter: null,
      total: 1,
    },
  },
  [remittancesRoute]: {
    body: queued([
      {
        remittanceId: 'id-1',
        requestId: 'rm-1',
        fromMembershipId: '9',
        amount: 2500,
        state: 'DEBITED',
        requestedAt: '2026-12-06T06:00:00.000Z',
        ageSeconds: 1,
        attempts: 3,
        lastError: 'The credit of the receiver is not confirmed',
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
      },
    ]),
  },
  [paymentsRoute]: {
    body: queued([
      {
        paymentId: 41,
        requestId: 'pay-1',
        requestMembershipId: '10',
        franchiseId: '9',
        amount: 3000,
        state: 'REQUESTED',
        requestedAt: '2026-12-06T01:00:00.000Z',
        ageSeconds: 1,
        attempts: 3,
        lastError: 'The debit of the payer is not confirmed',
      },
    ]),
  },
  ...lateRoutes({
      deadlines: [
        {
          deadlineId: '0b0e7c7e-6f0a-4a43-9d39-1d6b0c1f2a11',
          requestId: 'r-5',
          kind: 'durably-saga:recharge',
          attempts: 14,
          lastError: 'the wallet change is missing',
          dueAt: '2026-12-06T05:00:00.000Z',
          ageSeconds: 1,
          failed: true,
        },
      ],
      messages: [],
      setAside: [],
    }),
  [pendingRoute]: {
    body: {
      pendingAccounts: [{ membershipId: '12', name: 'Park', pendingSince: '2026-12-06T03:00:00.000Z', checks: 5, givenUp: true }],
      nextAfter: null,
      total: 1,
    },
  },
}

function topUps(count: number) {
  return Array.from({ length: count }, (_, index) => ({
    ...topUp,
    requestId: `r-${String(index + 1).padStart(2, '0')}`,
    reviewNeededAt: new Date(Date.UTC(2026, 11, 6, 0, index)).toISOString(),
  }))
}

describe('waiting work', () => {
  test('lists the work of every section in one table, oldest first, each row linking to its section', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...everySource })
    renderApp('/reviews')

    const waiting = await region('Waiting work')
    await waiting.findByRole('link', { name: 'Open remittance id-1' })
    const items = waiting
      .getAllByRole('row')
      .slice(1)
      .map((row) => within(row).getAllByRole('cell')[2]?.textContent)
    expect(items).toEqual(['41', 't-9', '12', 'r-1', 'r-5', 'id-1'])
    expect(waiting.getByRole('link', { name: 'Open payment 41' })).toHaveAttribute('href', '#waiting-payments')
    expect(waiting.getByRole('link', { name: 'Open late deadline r-5' })).toHaveAttribute('href', '#waiting-late-work')
    expect(waiting.getByRole('link', { name: 'Open pending account 12' })).toHaveAttribute(
      'href',
      '#waiting-pending-accounts',
    )
    expect(document.getElementById('waiting-payments')).toHaveTextContent('Payments')
    expect(document.getElementById('waiting-top-ups')).toHaveTextContent('Top-ups')
    expect(within(waiting.getByRole('row', { name: /id-1/ })).getByText('The sweep gave up')).toBeInTheDocument()
  })

  test('says when nothing waits', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...nothingWaits })
    renderApp('/reviews')

    expect(await (await region('Waiting work')).findByText('Nothing waits for a person.')).toBeInTheDocument()
  })

  test('pages a long list and keeps the page in the address', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...nothingWaits, [topUpsRoute]: { body: queued(topUps(25)) } })
    renderApp('/reviews?page=2')

    const waiting = await region('Waiting work')
    await waiting.findByRole('link', { name: 'Open top-up r-21' })
    expect(waiting.getAllByRole('row')).toHaveLength(6)
    expect(waiting.queryByRole('link', { name: 'Open top-up r-01' })).not.toBeInTheDocument()
  })

  test('refresh reads every list of the page again and keeps the person signed in', async () => {
    const received = fakeRoutes({ ...signedInAs('VIEWER'), ...nothingWaits })
    const reads = (route: string) => received.filter((request) => `${request.method} ${request.url}` === route).length
    renderApp('/reviews')
    const user = userEvent.setup()

    await (await region('Waiting work')).findByText('Nothing waits for a person.')
    await waitFor(() => {
      expect(screen.getByRole('button', { name: 'Refresh' })).toBeEnabled()
    })
    await user.click(screen.getByRole('button', { name: 'Refresh' }))

    await waitFor(() => {
      expect(Object.keys(nothingWaits).map(reads)).toEqual([2, 2, 2, 2, 2, 2, 2, 2])
    })
    expect(screen.getByRole('button', { name: 'Sign out' })).toBeInTheDocument()
  })

  test('an action that gets no answer says the outcome is unknown and reads the lists again', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...nothingWaits,
      [topUpsRoute]: { body: queued([topUp]) },
      [resolveRoute]: 'unreachable',
    })
    const reads = () => received.filter((request) => `${request.method} ${request.url}` === topUpsRoute).length
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for r-1'), 'The bank kept the charge')
    await user.type(screen.getByLabelText('Reference for r-1'), 'CASE-7')
    const readsBefore = reads()
    await user.click(screen.getByRole('button', { name: 'Resolve as charged' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('it is not known whether the server did it')
    await waitFor(() => {
      expect(reads()).toBeGreaterThan(readsBefore)
    })
    expect(screen.getByRole('button', { name: 'Sign out' })).toBeInTheDocument()
  })

  test.each([
    [{ status: 504 }, 'it is not known whether the server did it'],
    [{ status: 502, text: 'Bad Gateway' }, 'it is not known whether the server did it'],
    [
      { status: 502, body: { error: 'BANK_UNAVAILABLE', message: 'The bank did not answer, nothing changed.' } },
      'The bank did not answer, nothing changed.',
    ],
  ])('a gateway answer %j to an action says %s', async (answer, said) => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...nothingWaits,
      [topUpsRoute]: { body: queued([topUp]) },
      [resolveRoute]: answer,
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for r-1'), 'The bank kept the charge')
    await user.type(screen.getByLabelText('Reference for r-1'), 'CASE-7')
    await user.click(screen.getByRole('button', { name: 'Resolve as charged' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(said)
  })

  test('an action shows that it is sending until the answer arrives', async () => {
    const held = heldReply()
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...nothingWaits,
      [topUpsRoute]: { body: queued([topUp]) },
      [resolveRoute]: held.reply,
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for r-1'), 'The bank kept the charge')
    await user.type(screen.getByLabelText('Reference for r-1'), 'CASE-7')
    await user.click(screen.getByRole('button', { name: 'Resolve as charged' }))

    expect(await screen.findByText(/Sending…/)).toBeInTheDocument()
    held.release({ body: { requestId: 'r-1', outcome: 'CHARGED' } })
    await waitFor(() => {
      expect(screen.queryByText(/Sending…/)).not.toBeInTheDocument()
    })
  })
  test('lists the oldest rows only up to the last row of a queue that has more pages, and says how many wait in all', async () => {
    const account = (membershipId: string, minute: number) => ({
      membershipId,
      name: 'Park',
      pendingSince: new Date(Date.UTC(2026, 11, 6, 0, minute)).toISOString(),
      checks: 1,
      givenUp: false,
    })
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [topUpsRoute]: { body: queued(topUps(3)) },
      [pendingRoute]: { body: { pendingAccounts: [account('21', 0), account('22', 1)], nextAfter: '1764979260000000.22', total: 9 } },
    })
    renderApp('/reviews')

    const waiting = await region('Waiting work')
    expect(await waiting.findByRole('link', { name: 'Open pending account 22' })).toBeInTheDocument()
    expect(waiting.getByRole('link', { name: 'Open top-up r-01' })).toBeInTheDocument()
    expect(waiting.getByRole('link', { name: 'Open top-up r-02' })).toBeInTheDocument()
    expect(waiting.queryByRole('link', { name: 'Open top-up r-03' })).not.toBeInTheDocument()
    expect(waiting.getByText('12 rows wait in all. The oldest are listed here, and every row is in its section below.')).toBeInTheDocument()
  })

  test('opening a pending account from a later page of its section goes back to the oldest page, where the account is', async () => {
    const account = (membershipId: string, minute: number) => ({
      membershipId,
      name: 'Park',
      pendingSince: new Date(Date.UTC(2026, 11, 6, 0, minute)).toISOString(),
      checks: 1,
      givenUp: false,
    })
    const mark = '1764979260000000.22'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [pendingRoute]: { body: { pendingAccounts: [account('21', 0), account('22', 1)], nextAfter: mark, total: 3 } },
      [`${pendingRoute}&after=${mark}`]: { body: { pendingAccounts: [account('23', 2)], nextAfter: null, total: 3 } },
    })
    const user = renderApp(`/reviews?pendingAfter=${mark}`)

    const waiting = await region('Waiting work')
    const pending = () => within(document.getElementById('waiting-pending-accounts')?.closest('section') ?? document.body)
    expect(await pending().findByRole('row', { name: /23/ })).toBeInTheDocument()
    await user.click(await waiting.findByRole('link', { name: 'Open pending account 21' }))
    expect(await pending().findByRole('row', { name: /21/ })).toBeInTheDocument()
    expect(pending().queryByRole('row', { name: /23/ })).not.toBeInTheDocument()
  })

  test('a payment queue with more pages cuts the list at its last row and counts every payment it holds', async () => {
    const payment = (paymentId: number, minute: number) => ({
      paymentId,
      requestId: `pay-${String(paymentId)}`,
      requestMembershipId: '10',
      franchiseId: '9',
      amount: 3000,
      state: 'REQUESTED',
      requestedAt: new Date(Date.UTC(2026, 11, 6, 0, minute)).toISOString(),
      ageSeconds: 1,
      attempts: 3,
      lastError: 'The debit of the payer is not confirmed',
    })
    const mark = '1764979260000000.52'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [topUpsRoute]: { body: queued(topUps(3)) },
      [paymentsRoute]: { body: { reviews: [payment(51, 0), payment(52, 1)], nextAfter: mark, total: 9 } },
      [`${paymentsRoute}&after=${mark}`]: { body: { reviews: [payment(53, 2)], nextAfter: null, total: 9 } },
    })
    const user = renderApp(`/reviews?paymentAfter=${mark}`)

    const waiting = await region('Waiting work')
    expect(await waiting.findByRole('link', { name: 'Open payment 52' })).toBeInTheDocument()
    expect(waiting.queryByRole('link', { name: 'Open top-up r-03' })).not.toBeInTheDocument()
    expect(waiting.getByText('12 rows wait in all. The oldest are listed here, and every row is in its section below.')).toBeInTheDocument()

    const payments = () => within(document.getElementById('waiting-payments')?.closest('section') ?? document.body)
    expect(await payments().findByRole('row', { name: /pay-53/ })).toBeInTheDocument()
    await user.click(waiting.getByRole('link', { name: 'Open payment 51' }))
    expect(await payments().findByRole('row', { name: /pay-51/ })).toBeInTheDocument()
    expect(payments().queryByRole('row', { name: /pay-53/ })).not.toBeInTheDocument()
  })

  test('opening a late row from later pages of two late lists goes back to the oldest page of each', async () => {
    const deadline = (requestId: string, minute: number) => ({
      deadlineId: `d-${requestId}`,
      requestId,
      kind: 'durably-saga:recharge',
      attempts: 1,
      lastError: null,
      dueAt: new Date(Date.UTC(2026, 11, 6, 0, minute)).toISOString(),
      ageSeconds: 1,
      failed: false,
    })
    const message = (requestId: string, minute: number) => ({
      messageId: `m-${requestId}`,
      requestId,
      kind: 'request-firm-banking',
      attempts: 1,
      lastError: null,
      publishedAt: new Date(Date.UTC(2026, 11, 6, 1, minute)).toISOString(),
      ageSeconds: 1,
    })
    const deadlines = 'GET /api/money/money/late-work/deadlines?size=50'
    const messages = 'GET /api/money/money/late-work/messages?size=50'
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [deadlines]: { body: { deadlines: [deadline('r-1', 0)], nextAfter: 'd-mark', total: 2 } },
      [`${deadlines}&after=d-mark`]: { body: { deadlines: [deadline('r-2', 1)], nextAfter: null, total: 2 } },
      [messages]: { body: { messages: [message('r-3', 0)], nextAfter: 'm-mark', total: 2 } },
      [`${messages}&after=m-mark`]: { body: { messages: [message('r-4', 1)], nextAfter: null, total: 2 } },
    })
    const user = renderApp('/reviews?deadlinesAfter=d-mark&messagesAfter=m-mark')

    const waiting = await region('Waiting work')
    const late = await region('Top-ups that wait')
    expect(await late.findByRole('row', { name: /r-2/ })).toBeInTheDocument()
    expect(await late.findByRole('row', { name: /r-4/ })).toBeInTheDocument()
    await user.click(await waiting.findByRole('link', { name: 'Open late deadline r-1' }))

    expect(await late.findByRole('row', { name: /r-1/ })).toBeInTheDocument()
    expect(await late.findByRole('row', { name: /r-3/ })).toBeInTheDocument()
    expect(late.queryByRole('row', { name: /r-4/ })).not.toBeInTheDocument()
  })

  test('opening a direct top-up from a later page of its section goes back to the oldest page', async () => {
    const direct = (requestId: string, hour: number) => ({
      requestId,
      membershipId: '8',
      amount: 900,
      openedAt: new Date(Date.UTC(2026, 11, 6, hour)).toISOString(),
      ageSeconds: 1,
    })
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...nothingWaits,
      [directRoute]: { body: { directTopUps: [direct('t-1', 0)], nextAfter: 't-mark', total: 2 } },
      [`${directRoute}&after=t-mark`]: { body: { directTopUps: [direct('t-2', 1)], nextAfter: null, total: 2 } },
    })
    const user = renderApp('/reviews?directAfter=t-mark')

    const waiting = await region('Waiting work')
    const directs = await region('Direct top-ups')
    expect(await directs.findByRole('row', { name: /t-2/ })).toBeInTheDocument()
    await user.click(await waiting.findByRole('link', { name: 'Open direct top-up t-1' }))

    expect(await directs.findByRole('row', { name: /t-1/ })).toBeInTheDocument()
    expect(directs.queryByRole('row', { name: /t-2/ })).not.toBeInTheDocument()
  })
})
