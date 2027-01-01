import { fakeRoutes, heldReply, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const requestedRoute = 'GET /api/payment/settlement/refunds?status=REQUESTED&size=50'
const awaitingRoute = 'GET /api/payment/settlement/refunds?status=AWAITING_APPROVAL&size=50'
const negativeRoute = 'GET /api/payment/settlement/negative-balances'
const approveRoute = 'POST /api/payment/settlement/refunds/31/approve'

const refund = {
  refundId: 31,
  paymentId: 42,
  merchantId: '1009001',
  payerId: '1002001',
  amount: 3000,
  feeBack: 90,
  merchantShare: 2910,
  reason: 'CUSTOMER_REQUEST',
  memo: null,
  requesterKind: 'MERCHANT_KEY',
  requester: 'key-1',
  reference: null,
  refundStatus: 'REQUESTED',
  refusalReason: null,
  approvalReason: null,
  afterPayout: false,
  requestedAt: '2026-12-07T01:00:00.000Z',
  concludedAt: null,
}

const negative = {
  merchantId: '1009001',
  balance: -500,
  owed: 2500,
  receivable: 3000,
  negativeSince: '2026-12-06T01:00:00.000Z',
  overdue: false,
}

describe('refunds of the settlement site', () => {
  test('shows the public ids of a refund and of its payment first and their internal ids next to them', async () => {
    const publicId = 'rfd_019b2f6c7d8e7a1b9c3d4e5f11223344'
    const paymentPublicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [requestedRoute]: { body: { refunds: [{ ...refund, publicId, paymentPublicId }], nextBefore: null } },
      [negativeRoute]: { body: { merchants: [] } },
    })
    renderApp('/refunds')

    const row = within(await screen.findByRole('row', { name: /#31 of payment .*#42/ }))
    expect(row.getByRole('button', { name: publicId })).toHaveTextContent('rfd_019b…11223344')
    expect(row.getByRole('button', { name: paymentPublicId })).toHaveTextContent('pay_019b…3f9c2e1b')
    expect(row.getByText('#31')).toBeInTheDocument()
    expect(row.getByText('#42')).toBeInTheDocument()
  })

  test('a settlement operator sees the refunds waiting for the ledger and the merchants that owe, with member ids masked and no action', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [requestedRoute]: { body: { refunds: [{ ...refund, merchantId: '10••••01', payerId: '10••••01' }], nextBefore: null } },
      [negativeRoute]: { body: { merchants: [{ ...negative, merchantId: '10••••01' }] } },
    })
    renderApp('/refunds')

    const row = within(await screen.findByRole('row', { name: /#31 of payment #42/ }))
    expect(row.getByText('₩3,000')).toBeInTheDocument()
    expect(row.getAllByText('10••••01')).toHaveLength(2)
    const owing = within(await screen.findByRole('region', { name: 'Negative balances' }))
    expect(owing.getByText('-₩500')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Ask the ledger again' })).not.toBeInTheDocument()
  })

  test('a refund the ledger cannot post says so and that it waits to be asked again', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [requestedRoute]: {
        body: { refunds: [{ ...refund, ledgerDefectAt: '2026-12-07T01:00:05.000Z' }, { ...refund, refundId: 32 }], nextBefore: null },
      },
      [negativeRoute]: { body: { merchants: [] } },
    })
    renderApp('/refunds')

    const marked = within(await screen.findByRole('row', { name: /#31 of payment #42/ }))
    expect(marked.getByText(/The ledger cannot post it since/)).toBeInTheDocument()
    expect(marked.getByRole('button', { name: 'Ask the ledger again' })).toBeInTheDocument()
    const waiting = within(screen.getByRole('row', { name: /#32 of payment #42/ }))
    expect(waiting.queryByText(/The ledger cannot post it since/)).not.toBeInTheDocument()
  })

  test('a refund that waits for the ledger is only asked again, and no state of a refund waits for a wallet', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [requestedRoute]: { body: { refunds: [refund], nextBefore: null } },
      [negativeRoute]: { body: { merchants: [] } },
    })
    renderApp('/refunds')

    expect(await screen.findByRole('button', { name: 'Ask the ledger again' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Close without a refund' })).not.toBeInTheDocument()
    const states = within(screen.getByLabelText('State'))
    expect(states.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'Waiting for the ledger',
      'Over the limit of a day of the merchant',
      'Refunded',
      'Refused',
    ])
  })

  test('a settlement manager approves a refund over the limit of a day with a reason', async () => {
    const awaiting = { ...refund, refundStatus: 'AWAITING_APPROVAL', approvalReason: 'DAILY_AMOUNT_LIMIT' }
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [awaitingRoute]: { body: { refunds: [awaiting], nextBefore: null } },
      [negativeRoute]: { body: { merchants: [] } },
      [approveRoute]: { body: { ...awaiting, refundStatus: 'SUCCEEDED' } },
    })
    renderApp('/refunds?status=AWAITING_APPROVAL')
    const user = userEvent.setup()

    const approve = await screen.findByRole('button', { name: 'Approve the refund' })
    const row = within(screen.getByRole('row', { name: /#31/ }))
    expect(row.getByText(/Over the amount the merchant may refund in a day/)).toBeInTheDocument()
    expect(row.getByText(/The API key of the merchant key-1/)).toBeInTheDocument()
    expect(approve).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for refund 31'), 'The merchant confirmed it')
    await user.click(approve)

    expect(await screen.findByRole('status')).toHaveTextContent('Refund 31 is SUCCEEDED.')
    const sent = received.find((request) => `${request.method} ${request.url}` === approveRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The merchant confirmed it' })
    expect(screen.getByText('No merchant owes more than it is owed.')).toBeInTheDocument()
  })

  test('pages the refunds of a state from a cursor and starts again on another state', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [negativeRoute]: { body: { merchants: [] } },
      [requestedRoute]: { body: { refunds: [refund], nextBefore: 31 } },
      [`${requestedRoute}&before=31`]: { body: { refunds: [{ ...refund, refundId: 30 }], nextBefore: null } },
      [awaitingRoute]: { body: { refunds: [], nextBefore: null } },
    })
    renderApp('/refunds')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /#31/ })
    await user.click(within(screen.getByRole('navigation', { name: 'Pages' })).getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /#30/ })).toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('State'), 'AWAITING_APPROVAL')
    expect(await screen.findByText('No refund is in this state.')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
  })

  test('another state shows none of the rows of the state before while its own load', async () => {
    const awaiting = heldReply()
    fakeRoutes({
      ...signedInAs('settlement-manager'),
      [negativeRoute]: { body: { merchants: [] } },
      [requestedRoute]: { body: { refunds: [refund], nextBefore: null } },
      [awaitingRoute]: awaiting.reply,
    })
    renderApp('/refunds')
    const user = userEvent.setup()

    await screen.findByRole('row', { name: /#31/ })
    await user.selectOptions(screen.getByLabelText('State'), 'AWAITING_APPROVAL')

    expect(screen.queryByRole('row', { name: /#31/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Approve the refund' })).not.toBeInTheDocument()
    awaiting.release({ body: { refunds: [], nextBefore: null } })
    expect(await screen.findByText('No refund is in this state.')).toBeInTheDocument()
  })
})
