import { fakeRoutes, jsonBody, type Reply } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { running } from '../test/payoutStop'
import { renderApp, signedInAs } from '../test/render'

const stopRoute = 'GET /api/payment/settlement/payout-stop'
const stopPayoutsRoute = 'POST /api/payment/settlement/payout-stop'
const merchantStopsRoute = 'GET /api/payment/settlement/payout-stop/merchants?size=50'
const liftRoute = 'POST /api/payment/settlement/payout-stop/lift'

const stopped = {
  authority: 'LEGACY',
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
  test.each([undefined, 'UNKNOWN'])('offers no action for authority %s', async (authority) => {
    const received = fakeRoutes({
      ...signedInAs(),
      [stopRoute]: { body: { ...stopped, authority } },
      [merchantStopsRoute]: { body: { stops: [merchantStop], nextBefore: null } },
    })
    renderApp('/payout-stop')

    expect(await screen.findByRole('alert')).toHaveTextContent(/authority/)
    expect(screen.queryAllByRole('button', { name: /^(Lift|Stop)/ })).toHaveLength(0)
    expect(received.some((request) => request.url.includes('/payout-stop/merchants'))).toBe(false)
  })

  test('a failed refresh hides the commands from the previous read', async () => {
    fakeRoutes({
      ...signedInAs(),
      [stopRoute]: { body: running },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
    })
    const user = renderApp('/payout-stop')
    await user.type(await screen.findByLabelText('Reason for stopping every payout'), 'The bank reported fraud')
    fakeRoutes({
      [stopPayoutsRoute]: { body: { ...merchantStop, merchantId: null } },
      [stopRoute]: 'unreachable',
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
    })
    await user.click(screen.getByRole('button', { name: 'Stop every payout' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('Could not reach the server.')
    expect(screen.queryAllByRole('button', { name: /^(Lift|Stop)/ })).toHaveLength(0)
  })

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
          authority: 'LEGACY',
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
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'OTHER',
      reason: 'The entry was fixed',
      reference: 'CASE-36',
      commandKey: expect.any(String) as string,
    })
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

    expect(await screen.findByText('No new payout starts for any merchant.')).toBeInTheDocument()
    const sent = received.find((request) => `${request.method} ${request.url}` === stopPayoutsRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank reported fraud',
      reference: 'BANK-1',
      commandKey: expect.any(String) as string,
    })
  })

  test('a stop without an answer is not offered again while this service holds the stops', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [stopRoute]: { body: running },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [stopPayoutsRoute]: { status: 503, body: { error: 'UNAVAILABLE', message: 'The service did not answer.' } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    await user.type(await screen.findByLabelText('Reason for stopping every payout'), 'The bank reported fraud')
    await user.click(screen.getByRole('button', { name: 'Stop every payout' }))

    expect(await screen.findByText('The service did not answer.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send the same command again' })).not.toBeInTheDocument()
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
    expect(jsonBody(stoppedOne)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'Under review',
      merchantId: '1009001',
      commandKey: expect.any(String) as string,
    })

    const merchants = await screen.findByRole('table', { name: 'Merchants whose payouts are stopped' })
    await user.type(within(merchants).getByLabelText('Reason for lifting the stop of merchant 1009001'), 'Cleared')
    await user.click(within(merchants).getByRole('button', { name: 'Lift the stop of merchant 1009001' }))
    const lifted = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(lifted)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'Cleared',
      merchantId: '1009001',
      commandKey: expect.any(String) as string,
    })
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

const control = {
  read: true,
  incarnation: '0195a1c0-0000-7000-8000-000000000001',
  revision: 12,
  evidenceReadAt: '2026-12-18T01:00:00.000Z',
  evidenceMaxAgeSeconds: 300,
  blocks: [
    {
      blockId: 7,
      scope: 'GLOBAL',
      merchantId: null,
      cause: 'STAFF',
      openedAt: '2026-12-18T00:30:00.000Z',
      staff: 'manager-kim',
      reasonCode: 'CONFIRMED_WITH_THE_OTHER_SIDE',
      reason: 'The bank reported fraud',
      reference: 'BANK-1',
    },
    {
      blockId: 8,
      scope: 'GLOBAL',
      merchantId: null,
      cause: 'LEDGER',
      openedAt: '2026-12-18T00:40:00.000Z',
      staff: null,
      reasonCode: null,
      reason: null,
      reference: null,
    },
    {
      blockId: 9,
      scope: 'GLOBAL',
      merchantId: null,
      cause: 'EVIDENCE_GAP',
      openedAt: '2026-12-18T00:50:00.000Z',
      staff: null,
      reasonCode: null,
      reason: null,
      reference: null,
    },
  ],
}

const underMoney = {
  ...running,
  authority: 'MONEY',
  blockId: 7,
  stopped: true,
  cause: 'STAFF',
  newPayoutsStart: false,
  control,
}

const commanded = {
  authority: 'MONEY',
  commandKey: 'kept',
  outcome: 'LIFTED',
  stopped: false,
  blockId: 7,
  scope: 'GLOBAL',
  merchantId: null,
  cause: 'STAFF',
  incarnation: control.incarnation,
  revision: 13,
}

describe('the payout stop after the handover to money-service', () => {
  test('shows every open cause, lifts a block of a person with what was read, and offers no lift for a gap', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: underMoney },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [liftRoute]: { body: commanded },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const blocks = await screen.findByRole('table', { name: 'Open blocks of every merchant' })
    expect(screen.getByText('Do not start')).toBeInTheDocument()
    expect(within(blocks).getByText('Stopped by a person')).toBeInTheDocument()
    expect(within(blocks).getByText('The ledger does not reconcile')).toBeInTheDocument()
    expect(within(blocks).getByText('The record of the ledger reads has a gap')).toBeInTheDocument()
    expect(within(blocks).getByText(/No staff member lifts this block/)).toBeInTheDocument()
    expect(within(blocks).getByRole('button', { name: 'Lift block 8 of every merchant by a reconciliation' })).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Stop every payout' })).not.toBeInTheDocument()

    await user.type(within(blocks).getByLabelText('Reason for lifting block 7 of every merchant'), 'The fraud was cleared')
    await user.click(within(blocks).getByRole('button', { name: 'Lift block 7 of every merchant' }))

    expect(await screen.findByText(/Block 7 is lifted/)).toBeInTheDocument()
    const sent = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The fraud was cleared',
      commandKey: expect.any(String) as string,
      blockId: 7,
      incarnation: control.incarnation,
      revision: 12,
    })
  })

  test('a block of the ledger is lifted by a reconciliation, without the revision that was read', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['risk']),
      [stopRoute]: { body: underMoney },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [liftRoute]: { body: { ...commanded, blockId: 8, cause: 'LEDGER' } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const blocks = await screen.findByRole('table', { name: 'Open blocks of every merchant' })
    await user.type(
      within(blocks).getByLabelText('Reason for lifting block 8 of every merchant by a reconciliation'),
      'The entry was fixed',
    )
    await user.click(within(blocks).getByRole('button', { name: 'Lift block 8 of every merchant by a reconciliation' }))

    expect(await screen.findByText(/The ledger balanced, so block 8 is lifted/)).toBeInTheDocument()
    const sent = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The entry was fixed',
      commandKey: expect.any(String) as string,
      blockId: 8,
    })
  })

  test('an unanswered command keeps its key through a network failure and an unknown authority', async () => {
    const valid = { body: { ...underMoney, stopped: false, cause: null, blockId: null, newPayoutsStart: true, control: { ...control, blocks: [] } } }
    const routes: Record<string, Reply> = {
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: valid,
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [stopPayoutsRoute]: {
        status: 503,
        body: { error: 'PAYOUT_CONTROL_NOT_READ', message: 'money-service did not answer about the payout control.' },
      },
    }
    const received = fakeRoutes(routes)
    renderApp('/payout-stop')
    const user = userEvent.setup()

    expect(await screen.findByText('Start for every merchant without a block of its own')).toBeInTheDocument()
    expect(screen.getByText('No block of every merchant is open.')).toBeInTheDocument()
    await user.type(screen.getByLabelText('Reason for stopping every payout'), 'The bank reported fraud')
    routes[stopRoute] = 'unreachable'
    await user.click(screen.getByRole('button', { name: 'Stop every payout' }))
    expect(await screen.findByText('Could not reach the server.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send the same command again' })).not.toBeInTheDocument()

    routes[stopRoute] = { body: { ...valid.body, authority: 'UNKNOWN' } }
    window.dispatchEvent(new Event('visibilitychange'))
    expect(await screen.findByText(/authority/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send the same command again' })).not.toBeInTheDocument()

    routes[stopRoute] = valid
    window.dispatchEvent(new Event('visibilitychange'))
    await user.click(await screen.findByRole('button', { name: 'Send the same command again' }))

    const sent = received.filter((request) => `${request.method} ${request.url}` === stopPayoutsRoute).map(jsonBody)
    expect(sent).toHaveLength(2)
    expect(sent[1]).toEqual(sent[0])
  })

  test('a lift that money-service refused says why, and is not offered again under its key', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: underMoney },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
      [liftRoute]: {
        status: 409,
        body: {
          error: 'PAYOUT_CONTROL_REFUSED',
          message: 'money-service refused this command, so nothing changed here.',
          answeredStatus: 409,
          answeredError: 'STALE_EVIDENCE',
          answeredMessage: 'The control moved.',
        },
      },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const blocks = await screen.findByRole('table', { name: 'Open blocks of every merchant' })
    await user.type(within(blocks).getByLabelText('Reason for lifting block 7 of every merchant'), 'The fraud was cleared')
    await user.click(within(blocks).getByRole('button', { name: 'Lift block 7 of every merchant' }))

    expect(await screen.findByText(/changed after this page read it, so nothing was lifted/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Send the same command again' })).not.toBeInTheDocument()
  })

  test('says what keeps new payouts from starting when no block does', async () => {
    fakeRoutes({
      ...signedInAs('settlement-viewer', ['finance']),
      [stopRoute]: {
        body: {
          ...underMoney,
          stopped: false,
          cause: null,
          blockId: null,
          newPayoutsStart: false,
          newPayoutsHeldBy: 'EVIDENCE_TOO_OLD',
          control: { ...control, blocks: [] },
        },
      },
      [merchantStopsRoute]: { body: { stops: [], nextBefore: null } },
    })
    renderApp('/payout-stop')

    expect(await screen.findByText(/the last completed read of the ledger is older than it may be/)).toBeInTheDocument()
    expect(screen.getByText('No block of every merchant is open.')).toBeInTheDocument()
    expect(screen.queryByText('Start for every merchant without a block of its own')).not.toBeInTheDocument()
  })

  test('a control that was not read shows no state as clear and offers no lift', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: {
        body: {
          ...running,
          authority: 'MONEY',
          stopped: true,
          newPayoutsStart: false,
          control: { read: false, incarnation: null, revision: null, evidenceReadAt: null, evidenceMaxAgeSeconds: null, blocks: [] },
        },
      },
      [merchantStopsRoute]: {
        status: 503,
        body: { error: 'PAYOUT_CONTROL_NOT_READ', message: 'money-service did not answer about the payout control.' },
      },
    })
    renderApp('/payout-stop')

    expect(await screen.findByRole('alert')).toHaveTextContent('The payout control of money-service could not be read')
    expect(screen.getByText('Do not start')).toBeInTheDocument()
    expect(screen.queryByText('Running')).not.toBeInTheDocument()
    expect(screen.queryByRole('table', { name: 'Open blocks of every merchant' })).not.toBeInTheDocument()
  })

  test('a block of one merchant is lifted by its id, and the list names its cause', async () => {
    const received = fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: { ...underMoney, stopped: false, cause: null, blockId: null, newPayoutsStart: true, control: { ...control, blocks: [] } } },
      [merchantStopsRoute]: {
        body: { stops: [{ ...merchantStop, authority: 'MONEY', stopId: null, blockId: 21 }], nextBefore: null },
      },
      [liftRoute]: { body: { ...commanded, blockId: 21, scope: 'MERCHANT', merchantId: '1009001' } },
    })
    renderApp('/payout-stop')
    const user = userEvent.setup()

    const merchants = await screen.findByRole('table', { name: 'Merchants whose payouts are stopped' })
    expect(within(merchants).getByText('Stopped by a person')).toBeInTheDocument()
    await user.type(within(merchants).getByLabelText('Reason for lifting block 21 of merchant 1009001'), 'Cleared')
    await user.click(within(merchants).getByRole('button', { name: 'Lift block 21 of merchant 1009001' }))

    await screen.findByText(/Block 21 is lifted/)
    const sent = received.find((request) => `${request.method} ${request.url}` === liftRoute)
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'Cleared',
      commandKey: expect.any(String) as string,
      merchantId: '1009001',
      blockId: 21,
      incarnation: control.incarnation,
      revision: 12,
    })
  })
})

describe('the payout stop during the handover', () => {
  test('says that no new payout starts and offers neither a stop nor a lift', async () => {
    fakeRoutes({
      ...signedInAs('settlement-manager', ['finance']),
      [stopRoute]: { body: { ...stopped, authority: 'CUTOVER', newPayoutsStart: false } },
      [merchantStopsRoute]: { body: { stops: [merchantStop], nextBefore: null } },
    })
    renderApp('/payout-stop')

    expect(await screen.findByText(/is being handed over to money-service/)).toBeInTheDocument()
    expect(await screen.findByRole('table', { name: 'Merchants whose payouts are stopped' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Lift the stop' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Stop every payout' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Stop the payouts of this merchant' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Lift the stop of merchant/ })).not.toBeInTheDocument()
  })
})
