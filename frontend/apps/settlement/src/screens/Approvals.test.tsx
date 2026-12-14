import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const listRoute = 'GET /api/payment/settlement/approvals?size=50'

function page(approvals: unknown[], nextBefore: number | null = null) {
  return { approvals, nextBefore }
}
const approveRoute = 'POST /api/payment/settlement/approvals/7/approve'
const asAdminRoute = 'POST /api/payment/settlement/approvals/9/approve-as-admin'
const cancelRoute = 'POST /api/payment/settlement/approvals/7/cancel'

const waiting = {
  approvalId: 7,
  action: 'CLOSE_AS_NOT_PAID',
  subject: 'payment:payout:5',
  amount: 250000,
  needed: 'SECOND_PERSON',
  why: 'AMOUNT',
  requestedBy: 'kim',
  reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
  reason: 'The bank cannot find the payout',
  reference: 'BANK-CASE-7',
  status: 'WAITING',
  outcome: null,
  requestedAt: '2026-12-07T01:00:00.000Z',
  decisions: [
    {
      decision: 'REQUESTED',
      staff: 'kim',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank cannot find the payout',
      reference: 'BANK-CASE-7',
      decidedAt: '2026-12-07T01:00:00.000Z',
    },
  ],
}

const large = {
  ...waiting,
  approvalId: 9,
  action: 'CLOSE_AS_PAID',
  subject: 'payment:payout:6',
  amount: 2000000,
  needed: 'SECOND_PERSON_AND_ADMIN',
  decisions: [
    ...waiting.decisions,
    {
      decision: 'APPROVED',
      staff: 'lee',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'Checked with the bank',
      reference: null,
      decidedAt: '2026-12-07T02:00:00.000Z',
    },
  ],
}

describe('approvals of the settlement site', () => {
  test('pages the requests older and newer and keeps the page in the address', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator'),
      [listRoute]: { body: page([waiting], 4) },
      [`${listRoute}&before=4`]: { body: page([large]) },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /payment:payout:5/ })).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /payment:payout:6/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /payment:payout:5/ })).not.toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Newer' }))
    expect(await screen.findByRole('row', { name: /payment:payout:5/ })).toBeInTheDocument()
  })

  test('a settlement operator sees the open requests with what they need and decides nothing', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator'), [listRoute]: { body: page([waiting, large]) } })
    renderApp('/approvals')

    const row = within(await screen.findByRole('row', { name: /payment:payout:5/ }))
    expect(row.getByText('₩250,000')).toBeInTheDocument()
    expect(row.getByText(/A second settlement manager/)).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /payment:payout:6/ })).getByText('lee')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Approve' })).not.toBeInTheDocument()
  })

  test('another settlement manager approves with a reason and the reference, and sees how the request ended', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [listRoute]: { body: page([waiting]) },
      [approveRoute]: { body: { ...waiting, status: 'CARRIED_OUT', outcome: 'CLOSED_WITHOUT_THE_BANK' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    const approve = await screen.findByRole('button', { name: 'Approve' })
    expect(approve).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Approve as admin' })).not.toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for approval 7'), ' Checked with the bank ')
    await user.type(screen.getByLabelText('Reference for approval 7'), 'BANK-CASE-7')
    await user.click(approve)

    expect(await screen.findByRole('status')).toHaveTextContent('Approval 7 is now CARRIED_OUT, CLOSED_WITHOUT_THE_BANK.')
    const sent = received.find((request) => `${request.method} ${request.url}` === approveRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'Checked with the bank', reference: 'BANK-CASE-7' })
  })

  test('a settlement manager approves a large request as admin', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [listRoute]: { body: page([large]) },
      [asAdminRoute]: { body: { ...large, status: 'CARRIED_OUT', outcome: 'CLOSED_AS_PAID' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for approval 9'), 'The statement shows the payout')
    await user.click(screen.getByRole('button', { name: 'Approve as admin' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Approval 9 is now CARRIED_OUT, CLOSED_AS_PAID.')
    expect(received.some((request) => `${request.method} ${request.url}` === asAdminRoute)).toBe(true)
  })

  test('the settlement manager who asked only cancels the request', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager'),
      [listRoute]: { body: page([{ ...waiting, requestedBy: 'jay' }]) },
      [cancelRoute]: { body: { ...waiting, status: 'CANCELLED' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for approval 7'), 'The bank answered after all')
    expect(screen.queryByRole('button', { name: 'Approve' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Refuse' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Cancel the request' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Approval 7 is now CANCELLED.')
    expect(received.some((request) => `${request.method} ${request.url}` === cancelRoute)).toBe(true)
  })
})
