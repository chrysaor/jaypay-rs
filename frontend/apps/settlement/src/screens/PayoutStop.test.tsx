import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const stopRoute = 'GET /api/payment/settlement/payout-stop'
const stopPayoutsRoute = 'POST /api/payment/settlement/payout-stop'
const merchantStopsRoute = 'GET /api/payment/settlement/payout-stop/merchants?size=50'
const liftRoute = 'POST /api/payment/settlement/payout-stop/lift'

const stopped = {
  stopId: 1,
  stopped: true,
  stoppedAt: '2026-12-07T01:00:00.000Z',
  reason: 'the ledger does not reconcile: difference 50, unbalancedEntries 0, mismatchedWalletCount 0',
  liftedAt: null,
  liftedBy: null,
  liftReason: null,
  liftReasonCode: null,
  liftReference: null,
  cause: 'LEDGER_DOES_NOT_RECONCILE',
  merchantId: null,
  stoppedBy: null,
  reasonCode: null,
  reference: null,
}

const running = {
  stopId: null,
  stopped: false,
  stoppedAt: null,
  reason: null,
  liftedAt: null,
  liftedBy: null,
  liftReason: null,
  liftReasonCode: null,
  liftReference: null,
  cause: null,
  merchantId: null,
  stoppedBy: null,
  reasonCode: null,
  reference: null,
}

const merchantStop = {
  stopId: 4,
  stopped: true,
  stoppedAt: '2026-12-07T03:00:00.000Z',
  reason: 'The merchant is under review',
  liftedAt: null,
  liftedBy: null,
  liftReason: null,
  liftReasonCode: null,
  liftReference: null,
  cause: 'STAFF',
  merchantId: '1009001',
  stoppedBy: 'manager-kim',
  reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
  reference: 'CASE-35',
}

describe('the payout stop', () => {
  test('a settlement viewer sees since when and why payouts are stopped, and the stopped merchants, without an action', async () => {
    fakeRoutes({
      ...signedInAs('settlement-viewer', ['risk']),
      [stopRoute]: { body: stopped },
      [merchantStopsRoute]: { body: { stops: [{ ...merchantStop, merchantId: '10••••01' }], nextBefore: null } },
    })
    renderApp('/payout-stop')

    expect(await screen.findByText('Stopped')).toBeInTheDocument()
    expect(screen.getByText(stopped.reason)).toBeInTheDocument()
    expect(screen.getByText('The ledger does not reconcile')).toBeInTheDocument()
    const merchants = await screen.findByRole('table', { name: 'Merchants whose payouts are stopped' })
    expect(within(merchants).getByText('10••••01')).toBeInTheDocument()
    expect(within(merchants).getByText('manager-kim')).toBeInTheDocument()
    expect(within(merchants).getByText('CASE-35')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Lift the stop' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Stop every payout' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Stop the payouts of this merchant' })).not.toBeInTheDocument()
  })

  test('shows who stopped the payouts by hand, with the reason code and the reference, and who lifted it', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: {
        body: {
          ...merchantStop,
          merchantId: null,
          stopped: false,
          liftedAt: '2026-12-07T04:00:00.000Z',
          liftedBy: 'manager-lee',
          liftReason: 'The review ended',
          liftReasonCode: 'CUSTOMER_REQUEST',
          liftReference: 'CASE-36',
        },
      },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
    })
    renderApp('/payout-stop')

    expect(await screen.findByText('Running')).toBeInTheDocument()
    expect(screen.getByText('Stopped by a person')).toBeInTheDocument()
    expect(screen.getByText('manager-kim')).toBeInTheDocument()
    expect(screen.getByText('Confirmed with the other side', { selector: 'dd' })).toBeInTheDocument()
    expect(screen.getByText('CASE-35')).toBeInTheDocument()
    expect(screen.getByText('manager-lee')).toBeInTheDocument()
    expect(screen.getByText('The review ended')).toBeInTheDocument()
    expect(screen.getByText('Customer request', { selector: 'dd' })).toBeInTheDocument()
    expect(screen.getByText('CASE-36')).toBeInTheDocument()
    expect(await screen.findByText('No merchant has its payouts stopped.')).toBeInTheDocument()
  })

  test('a settlement manager lifts the stop with a reason code, a reason and a reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: stopped },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [liftRoute]: {
        body: { ...stopped, stopped: false, liftedAt: '2026-12-07T02:00:00.000Z', liftedBy: 'jay', liftReason: 'The entry was fixed' },
      },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const lift = await screen.findByRole('button', { name: 'Lift the stop' })
    expect(lift).toBeDisabled()
    await user.selectOptions(screen.getByLabelText('Reason code for lifting the stop'), 'OTHER')
    await user.type(screen.getByLabelText('Reason for lifting the stop'), ' The entry was fixed ')
    await user.type(screen.getByLabelText('Reference for lifting the stop'), 'CASE-36')
    await user.click(lift)

    expect(await screen.findByText('Payouts run again.')).toBeInTheDocument()
    const sent = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(sent)).toEqual({ reasonCode: 'OTHER', reason: 'The entry was fixed', reference: 'CASE-36' })
  })

  test('a settlement manager stops every payout with a reason code, a reason and a reference', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [stopRoute]: { body: running },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [stopPayoutsRoute]: { body: { ...merchantStop, merchantId: null } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const stopEvery = await screen.findByRole('button', { name: 'Stop every payout' })
    expect(stopEvery).toBeDisabled()
    await user.selectOptions(
      screen.getByLabelText('Reason code for stopping every payout'),
      'CONFIRMED_WITH_THE_OTHER_SIDE',
    )
    await user.type(screen.getByLabelText('Reason for stopping every payout'), 'The bank reported fraud')
    await user.type(screen.getByLabelText('Reference for stopping every payout'), 'BANK-1')
    await user.click(stopEvery)

    expect(await screen.findByText('Every payout is stopped.')).toBeInTheDocument()
    const sent = received.find((request) => `${request.method} ${request.url}` === stopPayoutsRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank reported fraud',
      reference: 'BANK-1',
    })
  })

  test('a settlement manager stops the payouts of one merchant and lifts that stop alone', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: running },
      [merchantStopsRoute]: { body: { stops: [merchantStop], nextBefore: null } },
      [stopPayoutsRoute]: { body: merchantStop },
      [liftRoute]: { body: { ...merchantStop, stopped: false, liftedBy: 'jay', liftReason: 'Cleared' } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const stopOne = await screen.findByRole('button', { name: 'Stop the payouts of this merchant' })
    await user.type(screen.getByLabelText('Merchant id'), ' 1009001 ')
    await user.type(screen.getByLabelText('Reason for stopping the payouts of a merchant'), 'Under review')
    await user.click(stopOne)
    expect(await screen.findByText('The payouts of merchant 1009001 are stopped.')).toBeInTheDocument()
    const stoppedOne = received.find((request) => `${request.method} ${request.url}` === stopPayoutsRoute)
    expect(jsonBody(stoppedOne)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'Under review', merchantId: '1009001' })

    const merchants = await screen.findByRole('table', { name: 'Merchants whose payouts are stopped' })
    await user.type(within(merchants).getByLabelText('Reason for lifting the stop of merchant 1009001'), 'Cleared')
    await user.click(within(merchants).getByRole('button', { name: 'Lift the stop of merchant 1009001' }))
    const lifted = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(lifted)).toEqual({ reasonCode: 'SYSTEM_FAULT', reason: 'Cleared', merchantId: '1009001' })
  })

  test('pages the stopped merchants newest first', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: running },
      [merchantStopsRoute]: { body: { stops: [{ ...merchantStop, stopId: 9, merchantId: '1009002' }], nextBefore: 9 } },
      [`${merchantStopsRoute}&before=9`]: { body: { stops: [merchantStop], nextBefore: null } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    expect(await screen.findByRole('row', { name: /1009002/ })).toBeInTheDocument()
    await user.click(within(await screen.findByRole('navigation', { name: 'Pages' })).getByRole('button', { name: 'Older' }))
    expect(await screen.findByRole('row', { name: /1009001/ })).toBeInTheDocument()
    expect(received.some((request) => request.url.endsWith('&before=9'))).toBe(true)
  })

  test('an older page emptied by lifts does not say that no merchant is stopped', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: running },
      [`${merchantStopsRoute}&before=4`]: { body: { stops: [], nextBefore: null } },
    })
    renderApp('/payout-stop?trail=4')
    expect(await screen.findByText('No merchant on this page has its payouts stopped any more. Newer pages may still hold some.')).toBeInTheDocument()
    expect(screen.queryByText('No merchant has its payouts stopped.')).not.toBeInTheDocument()
  })
})
