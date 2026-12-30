import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

const moneyList = 'GET /api/money/money/approvals?size=50'
const remittanceList = 'GET /api/remittance/remittance/approvals?size=50'

const walletList = 'GET /api/wallet/wallet/approvals?size=50'

function page(approvals: unknown[], nextBefore: number | null = null) {
  return { approvals, nextBefore }
}
const approveRoute = 'POST /api/remittance/remittance/approvals/7/approve'
const asAdminRoute = 'POST /api/money/money/approvals/9/approve-as-admin'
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
  action: 'ADJUST',
  subject: 'money:adjustment:4',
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

function lists(remittance: unknown[], money: unknown[] = [], wallet: unknown[] = []) {
  return {
    [moneyList]: { body: page(money) },
    [remittanceList]: { body: page(remittance) },
    [walletList]: { body: page(wallet) },
  }
}

describe('approvals', () => {
  test('says of a release of payout holds up to which hold it saw, and leads to the batch', async () => {
    const release = {
      ...waiting,
      approvalId: 31,
      action: 'PAYOUT_HOLD_RELEASE',
      subject: 'payout-batch:01942f3a-0000-7000-8000-000000000001',
      detail: { batchId: '01942f3a-0000-7000-8000-000000000001', throughHold: 3, closedAs: 'MOVED' },
    }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...lists([], [release]) })
    renderApp('/approvals')
    const cell = await screen.findByText(/PAYOUT_HOLD_RELEASE of the holds up to hold 3/)
    expect(within(cell).getByRole('link', { name: 'See the batch' })).toHaveAttribute('href', '/payout-batches?batch=01942f3a-0000-7000-8000-000000000001')
  })

  test('says of a release that closes an open batch that the batch ends as cancelled', async () => {
    const close = {
      ...waiting,
      approvalId: 32,
      action: 'PAYOUT_HOLD_RELEASE',
      subject: 'payout-batch:01942f3a-0000-7000-8000-000000000001',
      detail: { batchId: '01942f3a-0000-7000-8000-000000000001', throughHold: 3, closedAs: null, closesAs: 'CANCELLED' },
    }
    fakeRoutes({ ...signedInAs('OPERATOR'), ...lists([], [close]) })
    renderApp('/approvals')
    const cell = await screen.findByText(/PAYOUT_HOLD_RELEASE of the holds up to hold 3\. It closes the batch as cancelled, and its payments leave in the next batch\./)
    expect(within(cell).getByRole('link', { name: 'See the batch' })).toBeInTheDocument()
  })

  test('each place pages its requests older and newer on its own and keeps the page in the address', async () => {
    fakeRoutes({
      ...signedInAs('OPERATOR'),
      [moneyList]: { body: page([]) },
      [walletList]: { body: page([]) },
      [remittanceList]: { body: page([{ ...waiting, approvalId: 8 }], 8) },
      [`${remittanceList}&before=8`]: { body: page([{ ...waiting, approvalId: 7 }]) },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    const remittances = await region('Remittances')
    const shown = () => remittances.queryAllByRole('row').slice(1).map((row) => within(row).getAllByRole('cell')[0]?.firstChild?.textContent)
    await waitFor(() => {
      expect(shown()).toEqual(['8'])
    })
    const pages = within(remittances.getByRole('navigation', { name: 'Pages of the remittance approvals' }))
    await user.click(pages.getByRole('button', { name: 'Older' }))
    await waitFor(() => {
      expect(shown()).toEqual(['7'])
    })
    expect(pages.getByText('Page 2')).toBeInTheDocument()
    await user.click(pages.getByRole('button', { name: 'Newer' }))
    await waitFor(() => {
      expect(shown()).toEqual(['8'])
    })
  })

  test('lists the open requests of the money and remittance services with what they need, leaves payouts to the settlement site, and a viewer decides nothing', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), ...lists([waiting], [large]) })
    renderApp('/approvals')

    const remittances = within(await screen.findByRole('region', { name: 'Remittances' }))
    const row = within(await remittances.findByRole('row', { name: /remittance:review:id-1/ }))
    expect(row.getByText('₩250,000')).toBeInTheDocument()
    expect(row.getByText(/A second person/)).toBeInTheDocument()
    expect(row.getByText(/The amount needs a second person/)).toBeInTheDocument()
    const ledger = within(screen.getByRole('region', { name: 'Wallets and the ledger' }))
    expect(await ledger.findByText('lee')).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Payouts' })).not.toBeInTheDocument()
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

  test.each(['approve', 'refuse'] as const)('a second person reads how a top-up is to be resolved and can %s it', async (decision) => {
    const route = `POST /api/wallet/wallet/approvals/12/${decision}`
    const topUp = {
      ...waiting,
      approvalId: 12,
      action: 'RESOLVE',
      subject: 'wallet:top-up:w-1',
      detail: { requestId: 'w-1', outcome: 'REFUNDED' },
    }
    const received = fakeRoutes({
      ...signedInAs('OPERATOR'),
      ...lists([], [], [topUp]),
      [route]: { body: { ...topUp, status: decision === 'approve' ? 'CARRIED_OUT' : 'REFUSED' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    const topUps = await region('Top-ups')
    expect(await topUps.findByText(/RESOLVE as REFUNDED/)).toBeInTheDocument()
    await user.type(topUps.getByLabelText('Reason for approval 12'), 'The statement shows it')
    await user.click(topUps.getByRole('button', { name: decision === 'approve' ? 'Approve' : 'Refuse' }))

    expect(await topUps.findByRole('status')).toHaveTextContent('Approval 12 is now')
    expect(received.some((request) => `${request.method} ${request.url}` === route)).toBe(true)
  })

  test('an admin approves a large request as admin', async () => {
    const received = fakeRoutes({
      ...signedInAs('ADMIN'),
      ...lists([], [large]),
      [asAdminRoute]: { body: { ...large, status: 'CARRIED_OUT', outcome: 'ADJUSTED' } },
    })
    renderApp('/approvals')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for approval 9'), 'The statement shows the difference')
    await user.click(screen.getByRole('button', { name: 'Approve as admin' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Approval 9 is now CARRIED_OUT, ADJUSTED.')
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
