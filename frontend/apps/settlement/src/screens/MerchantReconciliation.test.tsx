import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const reconciliationRoute = 'GET /api/payment/settlement/merchant-reconciliation'
const reconcileAgainRoute = 'POST /api/payment/settlement/merchant-reconciliation/1000000042/reconcile-again'

const mismatch = {
  mismatchId: 3,
  merchantId: '1000000042',
  equation: 'FEES',
  expected: 300,
  found: 250,
  inFlight: 0,
  holdsPayouts: true,
  firstSeenAt: '2026-12-07T00:00:00.000Z',
  lastCheckedAt: '2026-12-07T01:00:00.000Z',
}

describe('merchant reconciliation', () => {
  test('lists the mismatches of each merchant with masked member ids and no action for a settlement operator', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator', ['risk']),
      [reconciliationRoute]: { body: { checkedAt: '2026-12-07T01:00:00.000Z', mismatches: [mismatch] } },
    })
    renderApp('/merchant-reconciliation')

    const row = within(await screen.findByRole('row', { name: /10••••42/ }))
    expect(row.getByText('Fees of the payments against the ledger')).toBeInTheDocument()
    expect(row.getByText('₩300')).toBeInTheDocument()
    expect(row.getByText('₩250')).toBeInTheDocument()
    expect(row.getByText('Yes')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Reconcile again' })).not.toBeInTheDocument()
  })

  test('says when every merchant reconciles', async () => {
    fakeRoutes({
      ...signedInAs('settlement-operator', ['finance']),
      [reconciliationRoute]: { body: { checkedAt: null, mismatches: [] } },
    })
    renderApp('/merchant-reconciliation')

    expect(await screen.findByText('The payments of every merchant reconcile.')).toBeInTheDocument()
  })

  test('a settlement manager reconciles a merchant again with the evidence', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [reconciliationRoute]: { body: { checkedAt: '2026-12-07T01:00:00.000Z', mismatches: [mismatch] } },
      [reconcileAgainRoute]: {
        body: { merchantId: '1000000042', status: 'RECONCILED', checkedAt: '2026-12-07T02:00:00.000Z', since: null, mismatches: [] },
      },
    })
    renderApp('/merchant-reconciliation')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /1000000042/ })).toBeInTheDocument()
    const again = screen.getByRole('button', { name: 'Reconcile again' })
    expect(again).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for merchant 1000000042'), 'The fee entry was corrected')
    await user.type(screen.getByLabelText('Reference for merchant 1000000042'), 'CASE-11')
    await user.click(again)

    expect(await screen.findByRole('status')).toHaveTextContent('The payments of the merchant reconcile again.')
    const sent = received.find((request) => `${request.method} ${request.url}` === reconcileAgainRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'The fee entry was corrected', reference: 'CASE-11' })
  })
})
