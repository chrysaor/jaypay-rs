import { fakeRoutes } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const reviews = {
  'GET /api/money/money/reviews': { body: [] },
  'GET /api/remittance/remittance/reviews': { body: [] },
  'GET /api/payment/payment/reviews': { body: [] },
}
const listRoute = 'GET /api/money/money/late-work'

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
      [listRoute]: {
        body: {
          deadlines: [deadline, { ...deadline, deadlineId: 'd-2', requestId: null, attempts: 5, failed: true }],
          messages: [message],
        },
      },
    })
    renderApp('/reviews')

    const late = within(await screen.findByRole('row', { name: /r-1/ }))
    expect(late.getByText('durably-saga:recharge')).toBeInTheDocument()
    expect(late.getByText('14 times, tried again')).toBeInTheDocument()
    expect(late.getByText('the wallet change is missing')).toBeInTheDocument()
    const failed = within(screen.getByRole('row', { name: /d-2/ }))
    expect(failed.getByText('5 times, never runs again')).toBeInTheDocument()
    const waiting = within(screen.getByRole('row', { name: /r-2/ }))
    expect(waiting.getByText('request-firm-banking')).toBeInTheDocument()
    expect(waiting.getByText('9 times')).toBeInTheDocument()
    expect(waiting.getByText('banking-service answered 503')).toBeInTheDocument()
  })

  test('says when no deadline is late and no message waits', async () => {
    fakeRoutes({ ...signedInAs(), ...reviews, [listRoute]: { body: { deadlines: [], messages: [] } } })
    renderApp('/reviews')

    expect(await screen.findByText('No deadline of a top-up is late.')).toBeInTheDocument()
    expect(screen.getByText('No message of a top-up waits.')).toBeInTheDocument()
  })
})
