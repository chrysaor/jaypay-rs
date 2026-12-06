import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const stopRoute = 'GET /api/payment/settlement/payout-stop'
const liftRoute = 'POST /api/payment/settlement/payout-stop/lift'

const stopped = {
  stopped: true,
  stoppedAt: '2026-12-07T01:00:00.000Z',
  reason: 'the ledger does not reconcile: difference 50, unbalancedEntries 0, mismatchedWalletCount 0',
  liftedAt: null,
  liftedBy: null,
  liftReason: null,
}

describe('the payout stop', () => {
  test('a settlement viewer sees since when and why payouts are stopped without the lift', async () => {
    fakeRoutes({ ...signedInAs('settlement-viewer', ['risk']), [stopRoute]: { body: stopped } })
    renderApp('/payout-stop')

    expect(await screen.findByText('Stopped')).toBeInTheDocument()
    expect(screen.getByText(stopped.reason)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Lift the stop' })).not.toBeInTheDocument()
  })

  test('shows who lifted the last stop and why', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: {
        body: { ...stopped, stopped: false, liftedAt: '2026-12-07T02:00:00.000Z', liftedBy: 'manager-lee', liftReason: 'The entry was fixed' },
      },
    })
    renderApp('/payout-stop')

    expect(await screen.findByText('Running')).toBeInTheDocument()
    expect(screen.getByText('manager-lee')).toBeInTheDocument()
    expect(screen.getByText('The entry was fixed')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Lift the stop' })).not.toBeInTheDocument()
  })

  test('a settlement manager lifts the stop with a reason', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: stopped },
      [liftRoute]: {
        body: { ...stopped, stopped: false, liftedAt: '2026-12-07T02:00:00.000Z', liftedBy: 'jay', liftReason: 'The entry was fixed' },
      },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const lift = await screen.findByRole('button', { name: 'Lift the stop' })
    expect(lift).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for the lift'), ' The entry was fixed ')
    await user.click(lift)

    expect(await screen.findByRole('status')).toHaveTextContent('Payouts run again.')
    const sent = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(sent)).toEqual({ reason: 'The entry was fixed' })
  })
})
