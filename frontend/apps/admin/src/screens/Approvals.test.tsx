import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const moneyList = 'GET /api/money/money/approvals'
const remittanceList = 'GET /api/remittance/remittance/approvals'
const paymentList = 'GET /api/payment/settlement/approvals'
const approveRoute = 'POST /api/remittance/remittance/approvals/7/approve'
const asAdminRoute = 'POST /api/payment/settlement/approvals/9/approve-as-admin'
const cancelRoute = 'POST /api/remittance/remittance/approvals/7/cancel'

const waiting = {
  approvalId: 7,
  action: 'CLOSE_AS_NOT_PAID',
  subject: 'remittance:review:id-1',
  amount: 250000,
  needed: 'SECOND_PERSON',
  why: 'AMOUNT',
  requestedBy: 'kim',
  reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
  reason: 'The bank cannot find the transfer',
  reference: 'BANK-CASE-7',
  status: 'WAITING',
  outcome: null,
  requestedAt: '2026-12-07T01:00:00.000Z',
  decisions: [
    {
      decision: 'REQUESTED',
      staff: 'kim',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank cannot find the transfer',
      reference: 'BANK-CASE-7',
      decidedAt: '2026-12-07T01:00:00.000Z',
    },
  ],
}

const large = {
  ...waiting,
  approvalId: 9,
  action: 'CLOSE_AS_PAID',
  subject: 'payment:payout:4',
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

function lists(remittance: unknown[], payment: unknown[] = []) {
  return {
    [moneyList]: { body: [] },
    [remittanceList]: { body: remittance },
    [paymentList]: { body: payment },
  }
}

describe('approvals', () => {
  test('lists the open requests of every service with what they need, and a viewer decides nothing', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...lists([waiting], [large]) })
    renderApp('/approvals')

    const remittances = within(await screen.findByRole('region', { name: 'Remittances' }))
    const row = within(await remittances.findByRole('row', { name: /remittance:review:id-1/ }))
    expect(row.getByText('₩250,000')).toBeInTheDocument()
    expect(row.getByText(/A second person/)).toBeInTheDocument()
    const payouts = within(screen.getByRole('region', { name: 'Payouts' }))
    expect(await payouts.findByText('lee')).toBeInTheDocument()
    expect(within(screen.getByRole('region', { name: 'Wallets and the ledger' })).getByText('No request waits.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Approve' })).not.toBeInTheDocument()
  })

  test('another staff member approves with a reason and the reference, and sees how the request ended', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...lists([waiting]),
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
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'Checked with the bank',
      reference: 'BANK-CASE-7',
    })
  })

  test('an admin approves a large request as admin', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...lists([], [large]),
      [asAdminRoute]: { body: { ...large, status: 'CARRIED_OUT', outcome: 'CLOSED_AS_PAID' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for approval 9'), 'The statement shows the payout')
    await user.click(screen.getByRole('button', { name: 'Approve as admin' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Approval 9 is now CARRIED_OUT, CLOSED_AS_PAID.')
    expect(received.some((request) => `${request.method} ${request.url}` === asAdminRoute)).toBe(true)
  })

  test('the staff member who asked only cancels the request', async () => {
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...lists([{ ...waiting, requestedBy: 'jay' }]),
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
