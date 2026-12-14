import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test, vi } from 'vitest'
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

const reviews = {
  'GET /api/money/money/reviews?size=50': { body: queued([]) },
  'GET /api/money/ledger/clearing/direct-top-ups?size=50': { body: { directTopUps: [], nextAfter: null, total: 0 } },
  'GET /api/remittance/remittance/reviews?size=50': { body: queued([]) },
  'GET /api/payment/payment/reviews?size=50': { body: queued([]) },
  'GET /api/membership/memberships/pending-accounts?size=50': { body: { pendingAccounts: [], nextAfter: null, total: 0 } },
}
const listRoute = 'GET /api/money/money/late-work/deadlines?size=50'
const runAgainRoute = 'POST /api/money/money/late-work/deadlines/d-2/run-again'
const cancelRoute = `POST /api/money/money/late-work/messages/5d0c1b1e-0d6a-4d0b-8a57-6f3d5a0f7c22/cancel`

const deadline = {
  deadlineId: '0b0e7c7e-6f0a-4a43-9d39-1d6b0c1f2a11',
  requestId: 'r-1',
  kind: 'durably-saga:recharge',
  attempts: 14,
  lastError: 'the wallet change is missing',
  dueAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
  failed: false,
}

const message = {
  messageId: '5d0c1b1e-0d6a-4d0b-8a57-6f3d5a0f7c22',
  requestId: 'r-2',
  kind: 'request-firm-banking',
  attempts: 9,
  lastError: 'banking-service answered 503',
  publishedAt: '2026-12-06T01:00:00.000Z',
  ageSeconds: 3600,
}

describe('late work of the top-ups', () => {
  test('lists the late deadlines and the waiting messages with their top-up, attempts and last error', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...reviews,
      ...lateRoutes({
          deadlines: [deadline, { ...deadline, deadlineId: 'd-2', requestId: null, attempts: 5, failed: true }],
          messages: [message],
          setAside: [],
        }),
    })
    renderApp('/reviews')

    const late = within(await (await region('Top-ups that wait')).findByRole('row', { name: /r-1/ }))
    expect(late.getByText('durably-saga:recharge')).toBeInTheDocument()
    expect(late.getByText('14 times, tried again')).toBeInTheDocument()
    expect(late.getByText('the wallet change is missing')).toBeInTheDocument()
    const failed = within((await region('Top-ups that wait')).getByRole('row', { name: /d-2/ }))
    expect(failed.getByText('5 times, stopped')).toBeInTheDocument()
    const waiting = within((await region('Top-ups that wait')).getByRole('row', { name: /r-2/ }))
    expect(waiting.getByText('request-firm-banking')).toBeInTheDocument()
    expect(waiting.getByText('9 times')).toBeInTheDocument()
    expect(waiting.getByText('banking-service answered 503')).toBeInTheDocument()
  })

  test('says when no deadline is late and no message waits', async () => {
    fakeRoutes({ ...signedInAs(), ...reviews, ...lateRoutes({ deadlines: [], messages: [], setAside: [] }) })
    renderApp('/reviews')

    expect(await screen.findByText('No deadline of a top-up is late.')).toBeInTheDocument()
    expect(screen.getByText('No message of a top-up waits.')).toBeInTheDocument()
  })

  test('an operator runs a failed deadline again with a reason, and a deadline that still runs has no action', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...reviews,
      ...lateRoutes({ deadlines: [deadline, { ...deadline, deadlineId: 'd-2', requestId: 'r-9', failed: true }], messages: [], setAside: [] }),
      [runAgainRoute]: { body: { deadlineId: 'd-2', requestId: 'r-9', outcome: 'SCHEDULED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const runAgain = await screen.findByRole('button', { name: 'Run again' })
    expect(screen.getAllByRole('button', { name: 'Run again' })).toHaveLength(1)
    expect(runAgain).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for the deadline of r-9'), ' The books are open again ')
    await user.type(screen.getByLabelText('Reference for the deadline of r-9'), ' CASE-7 ')
    await user.click(runAgain)

    expect(await screen.findByRole('status')).toHaveTextContent('The deadline of r-9 runs again')
    const sent = received.find((request) => `${request.method} ${request.url}` === runAgainRoute)
    expect(jsonBody(sent)).toEqual({ reason: 'The books are open again', reasonCode: 'SYSTEM_FAULT', reference: 'CASE-7' })
  })

  test('an operator cancels a call with a reason, and a credited top-up on its way to Kafka is not cancelled', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...reviews,
      ...lateRoutes({ deadlines: [], messages: [message, { ...message, messageId: 'm-2', requestId: 'r-3', kind: 'wallet-recharged' }], setAside: [] }),
      [cancelRoute]: { body: { messageId: message.messageId, requestId: 'r-2', outcome: 'CANCELLED' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const cancel = await screen.findByRole('button', { name: 'Cancel the call' })
    expect(screen.getAllByRole('button', { name: 'Cancel the call' })).toHaveLength(1)
    expect(cancel).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for request-firm-banking of r-2'), 'The bank never got it')
    await user.selectOptions(screen.getByLabelText('Reason code for request-firm-banking of r-2'), 'CONFIRMED_WITH_THE_OTHER_SIDE')
    await user.click(cancel)

    expect(await screen.findByRole('status')).toHaveTextContent('request-firm-banking of r-2 is cancelled')
    const sent = received.find((request) => `${request.method} ${request.url}` === cancelRoute)
    expect(jsonBody(sent)).toEqual({ reason: 'The bank never got it', reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE' })
  })

  test('an operator sets a credited top-up that Kafka does not take aside and sends one that was set aside again', async () => {
    const setAsideRoute = 'POST /api/money/money/late-work/messages/m-2/set-aside'
    const sendAgainRoute = 'POST /api/money/money/late-work/set-aside/m-7/send-again'
    const aside = {
      messageId: 'm-7',
      requestId: 'r-7',
      membershipId: '42',
      attempts: 31,
      lastError: 'the record is too large',
      setAsideAt: '2026-12-06T01:00:00.000Z',
      ageSeconds: 3600,
    }
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...reviews,
      ...lateRoutes({
          deadlines: [],
          messages: [{ ...message, messageId: 'm-2', requestId: 'r-3', kind: 'wallet-recharged' }],
          setAside: [aside],
        }),
      [setAsideRoute]: { body: { messageId: 'm-2', requestId: 'r-3', outcome: 'SET_ASIDE' } },
      [sendAgainRoute]: { body: { messageId: 'm-7', requestId: 'r-7', outcome: 'WAITING' } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const row = within(await (await region('Top-ups that wait')).findByRole('row', { name: /r-7/ }))
    expect(row.getByText('31 times')).toBeInTheDocument()
    expect(row.getByText('the record is too large')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for wallet-recharged of r-3'), 'Kafka refuses its size')
    await user.click(screen.getByRole('button', { name: 'Set aside' }))
    expect(await screen.findByRole('status')).toHaveTextContent('wallet-recharged of r-3 is set aside')
    await user.type(screen.getByLabelText('Reason for the set aside wallet-recharged of r-7'), 'The limit was raised')
    await user.click(screen.getByRole('button', { name: 'Send again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('wallet-recharged of r-7 waits to be sent again')
    const sent = (route: string) => jsonBody(received.find((request) => `${request.method} ${request.url}` === route))
    expect(sent(setAsideRoute)).toEqual({ reason: 'Kafka refuses its size', reasonCode: 'SYSTEM_FAULT' })
    expect(sent(sendAgainRoute)).toEqual({ reason: 'The limit was raised', reasonCode: 'SYSTEM_FAULT' })
  })

  test('a viewer gets no action', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...reviews,
      ...lateRoutes({ deadlines: [{ ...deadline, failed: true }], messages: [message], setAside: [] }),
    })
    renderApp('/reviews')

    await (await region('Top-ups that wait')).findByRole('row', { name: /r-1/ })
    expect(screen.queryByRole('button', { name: 'Run again' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Cancel the call' })).not.toBeInTheDocument()
    expect(screen.queryByRole('columnheader', { name: 'Action' })).not.toBeInTheDocument()
  })

  test('Refresh reads the late work again', async () => {
    const received = fakeRoutes({ ...signedInAs(), ...reviews, ...lateRoutes({ deadlines: [], messages: [], setAside: [] }) })
    renderApp('/reviews')
    const user = userEvent.setup()
    await screen.findByText('No deadline of a top-up is late.')
    const read = () => received.filter((request) => `${request.method} ${request.url}` === listRoute).length
    const before = read()

    await user.click(screen.getByRole('button', { name: 'Refresh' }))

    await vi.waitFor(() => {
      expect(read()).toBe(before + 1)
    })
  })

  test('each list of late work pages oldest first with its own mark and says how many wait', async () => {
    const second = { ...deadline, deadlineId: 'd-9', requestId: 'r-9' }
    fakeRoutes({
      ...signedInAs('VIEWER'),
      ...reviews,
      ...lateRoutes({ deadlines: [], messages: [], setAside: [] }),
      [listRoute]: { body: { deadlines: [deadline], nextAfter: 'mark-1', total: 2 } },
      [`${listRoute}&after=mark-1`]: { body: { deadlines: [second], nextAfter: null, total: 2 } },
    })
    renderApp('/reviews')
    const user = userEvent.setup()

    const late = await region('Top-ups that wait')
    expect(await late.findByText('2 late deadlines, the oldest first.')).toBeInTheDocument()
    expect(late.queryByRole('navigation', { name: 'Pages of the waiting messages' })).not.toBeInTheDocument()
    await user.click(
      within(late.getByRole('navigation', { name: 'Pages of the late deadlines' })).getByRole('button', { name: 'Next' }),
    )

    expect(await late.findByRole('row', { name: /r-9/ })).toBeInTheDocument()
    expect(late.queryByRole('row', { name: /r-1/ })).not.toBeInTheDocument()
  })
})
