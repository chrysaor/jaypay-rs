import { fakeRoutes } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { leaveFor } from './leave'
import { running } from './test/payoutStop'
import { pendingKey, renderApp, signedInAs, type TestRole } from './test/render'

const endpoints = '/realms/staff/protocol/openid-connect'
const stopRoute = 'GET /api/payment/settlement/payout-stop'
const scheduleRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule'
const scheduleChangesRoute = 'GET /api/payment/settlement/merchant-reconciliation/schedule/changes?size=50'
const payoutsRoute = 'GET /api/payment/settlement/payouts?status=CLOSED_BUT_PAID&size=50'
const unpaidRoute = 'GET /api/payment/settlement/unpaid-payments?size=50'
const reconciliationRoute = 'GET /api/payment/settlement/merchant-reconciliation'

const schedule = { everySeconds: 3600, changedAt: null, checkedAt: null, dueAt: null }

const answers = {
  [stopRoute]: { body: running },
  'GET /api/payment/settlement/payout-stop/merchants?size=50': { body: { stops: [], nextBefore: null } },
  [scheduleRoute]: { body: schedule },
  [scheduleChangesRoute]: { body: { changes: [], nextBefore: null } },
  [payoutsRoute]: { body: { payouts: [], nextBefore: null } },
  [unpaidRoute]: { body: { payments: [], nextAfter: null, total: 0, byReason: [] } },
  [reconciliationRoute]: { body: { checkedAt: null, mismatches: [] } },
}

async function menuLabels() {
  const menu = await screen.findByRole('navigation', { name: 'Settlement menu' })
  return within(menu)
    .queryAllByRole('link')
    .map((link) => link.textContent)
}

describe('signing in', () => {
  test('a visitor who is not signed in is sent to the staff realm as the settlement site', async () => {
    const requests = fakeRoutes({})
    renderApp('/payouts')

    await waitFor(() => {
      expect(leaveFor).toHaveBeenCalledOnce()
    })
    const url = vi.mocked(leaveFor).mock.lastCall?.[0] ?? ''
    const [path, query = ''] = url.split('?')
    expect(path).toBe(`${endpoints}/auth`)
    expect(new URLSearchParams(query).get('client_id')).toBe('jaypay-settlement-site')
    expect(JSON.parse(sessionStorage.getItem(pendingKey) ?? 'null')).toMatchObject({ returnTo: '/payouts' })
    expect(requests).toEqual([])
  })

  test.each<TestRole>(['admin', 'operator', 'viewer'])(
    'a staff member with only the admin console role %s does not open the site and calls nothing',
    async (role) => {
      const requests = fakeRoutes({ ...signedInAs(role, ['finance']), ...answers })
      renderApp('/payout-stop')

      expect(await screen.findByRole('heading', { name: 'No access to JayPay Settlement' })).toBeInTheDocument()
      expect(screen.queryByRole('navigation', { name: 'Settlement menu' })).not.toBeInTheDocument()
      expect(requests.filter((request) => request.url.startsWith('/api/'))).toEqual([])
    },
  )

  test('a settlement role without a group opens no view', async () => {
    const requests = fakeRoutes({ ...signedInAs('settlement-manager', []), ...answers })
    renderApp('/payout-stop')

    expect(await screen.findByRole('heading', { name: 'No access to JayPay Settlement' })).toBeInTheDocument()
    expect(screen.getByRole('status')).toHaveTextContent('no settlement group')
    expect(requests.filter((request) => request.url.startsWith('/api/'))).toEqual([])
  })
})

describe('the menu that the registry draws', () => {
  test.each<[TestRole, string[], string[]]>([
    ['settlement-viewer', ['finance'], ['Reconciliation schedule', 'Payout stop', 'Payout limits', 'Reports']],
    [
      'settlement-operator',
      ['finance'],
      [
        'Payouts',
        'Unpaid payments',
        'Merchant reconciliation',
        'Reconciliation schedule',
        'Payout stop',
        'Payout limits',
        'Approvals',
        'Refunds',
        'Reports',
      ],
    ],
    [
      'settlement-manager',
      ['finance'],
      [
        'Payouts',
        'Unpaid payments',
        'Merchant reconciliation',
        'Reconciliation schedule',
        'Payout stop',
        'Payout limits',
        'Approvals',
        'Refunds',
        'Reports',
        'Export record',
      ],
    ],
    [
      'settlement-operator',
      ['merchant-operations'],
      ['Payouts', 'Unpaid payments', 'Merchant reconciliation', 'Approvals', 'Refunds', 'Webhook deliveries', 'Reports'],
    ],
    ['settlement-operator', ['risk'], ['Merchant reconciliation', 'Payout stop', 'Payout limits', 'Approvals', 'Refunds', 'Reports']],
    ['settlement-viewer', ['merchant-operations'], ['Reports']],
    ['settlement-viewer', ['risk', 'merchant-operations'], ['Payout stop', 'Payout limits', 'Reports']],
  ])('a %s in %j sees %j', async (role, held, labels) => {
    fakeRoutes({ ...signedInAs(role, held), ...answers })
    renderApp('/')

    expect(await menuLabels()).toEqual(labels)
  })

  test('the start opens the first view the person may see', async () => {
    fakeRoutes({ ...signedInAs('settlement-viewer', ['finance']), ...answers })
    renderApp('/')

    expect(await screen.findByRole('heading', { name: 'Reconciliation schedule' })).toBeInTheDocument()
  })

  test('a view the role does not open is refused without calling its API', async () => {
    const requests = fakeRoutes({ ...signedInAs('settlement-viewer', ['finance']), ...answers })
    renderApp('/payouts')

    expect(await screen.findByRole('heading', { name: 'Not open to you' })).toBeInTheDocument()
    expect(requests.some((request) => request.url.startsWith('/api/payment/settlement/payouts'))).toBe(false)
  })

  test('a view of another group is refused without calling its API', async () => {
    const requests = fakeRoutes({ ...signedInAs('settlement-manager', ['merchant-operations']), ...answers })
    renderApp('/payout-stop')

    expect(await screen.findByRole('heading', { name: 'Not open to you' })).toBeInTheDocument()
    expect(requests.some((request) => request.url === '/api/payment/settlement/payout-stop')).toBe(false)
  })

  test('names the person, the role and the groups', async () => {
    fakeRoutes({ ...signedInAs('settlement-operator', ['risk', 'finance']), ...answers })
    renderApp('/')

    const sidebar = within(await screen.findByRole('complementary'))
    expect(sidebar.getByText('jay')).toBeInTheDocument()
    expect(sidebar.getByText('Settlement operator')).toBeInTheDocument()
    expect(sidebar.getByText('Finance, Risk')).toBeInTheDocument()
  })
})
