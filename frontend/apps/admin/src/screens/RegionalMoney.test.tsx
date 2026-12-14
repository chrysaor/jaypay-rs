import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { region, renderApp, signedInAs } from '../test/render'

const aggregationRoute = 'POST /api/money-aggregation/money/aggregation/get-money-sum-by-address'
const queryRoute = 'GET /api/money-query/money/query/get-money-sum-by-address/Seoul'
const waitingRoute = 'GET /api/money-query/money/query/recharges-waiting-for-address?size=50'
const nothingWaits = { [waitingRoute]: { body: { recharges: [], nextAfter: null, total: 0 } } }
const oneWaits = {
  nextAfter: null,
  total: 1,
  recharges: [
    {
      messageId: '0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11',
      rechargingRequestId: 'recharge-7',
      membershipId: '42',
      amount: 3000,
      rechargedAt: '2026-12-08T01:00:00.000Z',
      reason: 'MEMBER_WITHOUT_ADDRESS',
      waitingSince: '2026-12-08T01:00:15.000Z',
      tries: 4,
      triedAt: '2026-12-08T01:08:00.000Z',
    },
  ],
}

describe('regional money', () => {
  test('shows the live aggregation and the query model total for a region', async () => {
    const requests = fakeRoutes({ ...signedInAs(), ...nothingWaits, [aggregationRoute]: { body: 150000 }, [queryRoute]: { body: 149000 } })
    const user = renderApp('/money')

    await user.type(await screen.findByLabelText('Region'), 'Seoul')
    await user.click(screen.getByRole('button', { name: 'Look up' }))

    expect(await (await region('Live aggregation')).findByText('₩150,000')).toBeInTheDocument()
    expect(await (await region('Query model')).findByText('₩149,000')).toBeInTheDocument()
    const aggregation = requests.find((r) => r.url.includes('/money-aggregation/'))
    expect(aggregation?.contentType).toBe('application/json')
    expect(jsonBody(aggregation)).toEqual({ address: 'Seoul' })
  })

  test('a region link opens with its totals', async () => {
    fakeRoutes({ ...signedInAs(), ...nothingWaits, [aggregationRoute]: { body: 0 }, [queryRoute]: { body: 0 } })
    renderApp('/money?region=Seoul')

    expect(await (await region('Live aggregation')).findByText('₩0')).toBeInTheDocument()
    expect(screen.getByLabelText('Region')).toHaveValue('Seoul')
  })

  test('one failing source does not hide the other', async () => {
    fakeRoutes({ ...signedInAs(), ...nothingWaits, [aggregationRoute]: { status: 502 }, [queryRoute]: { body: 149000 } })
    renderApp('/money?region=Seoul')

    expect(await (await region('Live aggregation')).findByRole('alert')).toHaveTextContent('HTTP 502')
    expect(await (await region('Query model')).findByText('₩149,000')).toBeInTheDocument()
  })

  test('says that every top-up is in the query model when none waits', async () => {
    fakeRoutes({ ...signedInAs(), ...nothingWaits })
    renderApp('/money')

    expect(await screen.findByText('Every top-up is in the query model.')).toBeInTheDocument()
  })

  test('lists the top-ups that wait for an address and says the query model is incomplete', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [waitingRoute]: { body: oneWaits } })
    renderApp('/money')

    expect(await screen.findByRole('status')).toHaveTextContent('1 top-ups wait, the oldest first, so the query model is incomplete.')
    expect(screen.getByText('recharge-7')).toBeInTheDocument()
    expect(screen.getByText('The member has no address')).toBeInTheDocument()
    expect(screen.getByText('₩3,000')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Close without counting' })).not.toBeInTheDocument()
  })

  test('an operator closes a waiting top-up with a reason and its evidence', async () => {
    const closeRoute = 'POST /api/money-query/money/query/recharges-waiting-for-address/0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11/close'
    const requests = fakeRoutes({
      ...signedInAs(),
      [waitingRoute]: { body: oneWaits },
      [closeRoute]: { body: { messageId: '0b0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a11', closedBy: 'kim' } },
    })
    const user = renderApp('/money')

    const close = await screen.findByRole('button', { name: 'Close without counting' })
    expect(close).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for top-up recharge-7'), 'The member left')
    await user.type(screen.getByLabelText('Evidence for top-up recharge-7'), 'TICKET-7')
    await user.click(close)

    await screen.findByRole('status')
    const sent = requests.find((r) => r.url.endsWith('/close'))
    expect(jsonBody(sent)).toEqual({ reasonCode: 'OTHER', reason: 'The member left', reference: 'TICKET-7' })
  })

  test('the waiting top-ups page oldest first after the mark of the page before', async () => {
    const later = { ...oneWaits.recharges[0], messageId: '1c0e7d3c-5a55-4e0f-9d53-0d2f6f0c1a12', rechargingRequestId: 'recharge-8' }
    fakeRoutes({
      ...signedInAs(),
      [waitingRoute]: { body: { ...oneWaits, nextAfter: 'mark-7', total: 2 } },
      [`${waitingRoute}&after=mark-7`]: { body: { recharges: [later], nextAfter: null, total: 2 } },
    })
    const user = renderApp('/money')

    const pages = await screen.findByRole('navigation', { name: 'Pages of the waiting top-ups' })
    expect(screen.getByText(/2 top-ups wait, the oldest first/)).toBeInTheDocument()
    await user.click(within(pages).getByRole('button', { name: 'Next' }))

    expect(await screen.findByRole('cell', { name: 'recharge-8' })).toBeInTheDocument()
    expect(screen.queryByRole('cell', { name: 'recharge-7' })).not.toBeInTheDocument()
    expect(within(pages).getByRole('button', { name: 'Oldest' })).toBeEnabled()
  })
})
