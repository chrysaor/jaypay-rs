import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const listRoute = 'GET /api/payment/settlement/webhook-deliveries?size=50'
const resendRoute = 'POST /api/payment/settlement/webhook-deliveries/8/resend'

const failed = {
  deliveryId: 8,
  eventId: 'event-8',
  eventType: 'refund.succeeded',
  refundId: 31,
  endpointId: 2,
  merchantId: '1009001',
  url: 'https://merchant.example/hooks',
  deliveryStatus: 'FAILED',
  attempts: 8,
  lastStatusCode: 500,
  lastError: null,
  lastTriedAt: '2026-12-07T01:00:00.000Z',
  nextAttemptAt: null,
  deliveredAt: null,
  failedAt: '2026-12-07T01:00:00.000Z',
  createdAt: '2026-12-06T01:00:00.000Z',
}

describe('webhook deliveries of the settlement site', () => {
  test('a settlement operator in merchant operations sees the failed deliveries and sends nothing', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator', ['merchant-operations']),
      [listRoute]: { body: { deliveries: [{ ...failed, merchantId: '10••••01' }], nextBefore: null } },
    })
    renderApp('/webhook-deliveries')

    const row = within(await screen.findByRole('row', { name: /#8 refund.succeeded of refund #31/ }))
    expect(row.getByText('500')).toBeInTheDocument()
    expect(row.getByText('10••••01')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send again' })).not.toBeInTheDocument()
  })

  test('a settlement manager sends a failed delivery again with a reason and the reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['merchant-operations']),
      [listRoute]: { body: { deliveries: [failed], nextBefore: null } },
      [resendRoute]: { body: { ...failed, deliveryStatus: 'PENDING', attempts: 0, failedAt: null } },
    })
    renderApp('/webhook-deliveries')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for delivery 8'), 'The merchant fixed its endpoint')
    await user.type(screen.getByLabelText('Reference for delivery 8'), 'TICKET-4')
    await user.click(screen.getByRole('button', { name: 'Send again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Delivery 8 is PENDING.')
    const sent = received.find((request) => `${request.method} ${request.url}` === resendRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The merchant fixed its endpoint', reference: 'TICKET-4' })
  })

  test('a resend that gets no answer says the outcome is unknown and reads the deliveries again', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['merchant-operations']),
      [listRoute]: { body: { deliveries: [failed], nextBefore: null } },
      [resendRoute]: 'unreachable',
    })
    const reads = () => received.filter((request) => `${request.method} ${request.url}` === listRoute).length
    renderApp('/webhook-deliveries')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for delivery 8'), 'The merchant fixed its endpoint')
    await user.type(screen.getByLabelText('Reference for delivery 8'), 'TICKET-4')
    const readsBefore = reads()
    await user.click(screen.getByRole('button', { name: 'Send again' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('it is not known whether the server did it')
    await waitFor(() => {
      expect(reads()).toBeGreaterThan(readsBefore)
    })
    expect(screen.getByRole('button', { name: 'Sign out' })).toBeInTheDocument()
  })

  test('pages the failed deliveries from a cursor kept in the address', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator', ['merchant-operations']),
      [listRoute]: { body: { deliveries: [failed], nextBefore: 8 } },
      [`${listRoute}&before=8`]: { body: { deliveries: [{ ...failed, deliveryId: 7 }], nextBefore: null } },
    })
    renderApp('/webhook-deliveries')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /#8 refund.succeeded/ })
    await user.click(within(screen.getByRole('navigation', { name: 'Pages' })).getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /#7 refund.succeeded/ })).toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()
  })
})
