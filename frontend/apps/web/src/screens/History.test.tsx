import { fakeRoutes, type ReceivedRequest } from '@jaypay/api/testing'
import { chooseTimeZone } from '@jaypay/ui/timeZone'
import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, test } from 'vitest'
import { region, renderApp, signedInRoutes } from '../test/render'

function topUpPage(rows: unknown[], nextBefore: string | null = null) {
  return { topUps: rows, nextBefore }
}

function remittancePage(rows: unknown[], nextBefore: string | null = null) {
  return { remittances: rows, nextBefore }
}

function paymentPage(rows: unknown[], nextBefore: string | null = null) {
  return { payments: rows, nextBefore }
}

const topUpsRoute = 'GET /api/money/money/top-ups/1?size=50'
const remittancesRoute = 'GET /api/remittance/remittance/1?size=50'
const paymentsRoute = 'GET /api/payment/payment/history/1?size=50'

const merchantsRoute = 'GET /api/membership/memberships/merchants'

const names = {
  'GET /api/membership/memberships/2/name': { body: { membershipId: '2', name: 'Kim Minji', corp: false } },
  'GET /api/membership/memberships/3/name': { body: { membershipId: '3', name: 'Park Jisoo', corp: false } },
  [`${merchantsRoute}?ids=7`]: { body: { merchants: [{ membershipId: '7', name: 'Jay Coffee', corp: true }], nextBefore: null } },
}

function minutesBefore(minutes: number) {
  return new Date(Date.UTC(2026, 10, 24, 12, 0) - minutes * 60_000).toISOString()
}

function nameRequests(requests: ReceivedRequest[]) {
  return requests.filter((r) => r.url.endsWith('/name') || r.url.includes('/merchants?')).map((r) => r.url)
}

function remittance(overrides: object) {
  return {
    remittanceId: crypto.randomUUID(),
    requestId: crypto.randomUUID(),
    fromMembershipId: '1',
    remittanceType: 0,
    toMembershipId: '2',
    toBankName: null,
    toBankAccountNumber: null,
    amount: 5000,
    remittanceStatus: 'COMPLETED',
    requestedAt: '2026-11-24T10:00:00.000Z',
    ...overrides,
  }
}

function payment(overrides: object) {
  return {
    paymentId: 10,
    requestId: 'r-10',
    requestMembershipId: '1',
    franchiseId: '7',
    requestPrice: 12000,
    feeRateBasisPoints: 300,
    fee: 360,
    payout: 11640,
    paymentStatus: 'PAID',
    approvedAt: '2026-11-24T10:05:00.000Z',
    requestedAt: '2026-11-24T10:05:00.000Z',
    ...overrides,
  }
}

function topUp(overrides: object) {
  return { requestId: crypto.randomUUID(), amount: 30000, status: 'SUCCEEDED', requestedAt: '2026-11-24T10:01:00.000Z', ...overrides }
}

async function expectEntries(...expected: string[][]) {
  const history = await region('Your history')
  await waitFor(() => {
    const listed = history.queryAllByRole('listitem').map((item) => item.textContent)
    expect(listed).toHaveLength(expected.length)
    expected.forEach((parts, index) => {
      for (const part of parts) expect(listed[index]).toContain(part)
    })
  })
}

afterEach(() => {
  chooseTimeZone('UTC')
})

describe('history', () => {
  test('is shown in UTC, and in the time zone the member chooses', async () => {
    fakeRoutes({
      ...signedInRoutes,
      [topUpsRoute]: { body: topUpPage([topUp({ requestedAt: '2026-11-24T16:01:00.000Z' })]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    expect(await screen.findByText(/^Nov 24, 2026, 4:01\sPM UTC$/)).toBeInTheDocument()
    await userEvent.selectOptions(screen.getByLabelText('Times in'), 'Asia/Seoul')
    expect(screen.getByText(/^Nov 25, 2026, 1:01\sAM Asia\/Seoul$/)).toBeInTheDocument()
  })

  test('lists the top-ups, the remittances sent and received and the payments of the member, newest first', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([topUp({})]) },
      [remittancesRoute]: {
        body: remittancePage([
          remittance({ fromMembershipId: '3', toMembershipId: '1', amount: 7000, requestedAt: '2026-11-24T10:04:00.000Z' }),
          remittance({ requestedAt: '2026-11-24T10:03:00.000Z' }),
          remittance({
            remittanceType: 1,
            toMembershipId: null,
            toBankName: 'Shinhan Bank',
            toBankAccountNumber: '987-654',
            amount: 2000,
            requestedAt: '2026-11-24T10:02:00.000Z',
          }),
        ]),
      },
      [paymentsRoute]: { body: paymentPage([payment({})]) },
    })
    renderApp('/history', { signedIn: true })

    await expectEntries(
      ['Paid Jay Coffee', '-₩12,000'],
      ['Received from Park Jisoo', '+₩7,000'],
      ['Sent to Kim Minji', '-₩5,000'],
      ['Sent to Shinhan Bank 987-654', '-₩2,000'],
      ['Added money', '+₩30,000', 'Nov 24, 2026'],
    )
  })

  test('says what became of money that did not move', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([topUp({ status: 'FAILED', requestedAt: '2026-11-24T10:03:00.000Z' })]) },
      [remittancesRoute]: { body: remittancePage([remittance({ remittanceStatus: 'REFUNDED', requestedAt: '2026-11-24T10:02:00.000Z' })]) },
      [paymentsRoute]: { body: paymentPage([payment({ paymentStatus: 'FAILED', approvedAt: null, requestedAt: '2026-11-24T10:01:00.000Z' })]) },
    })
    renderApp('/history', { signedIn: true })

    await expectEntries(['Added money', 'Failed'], ['Sent to Kim Minji', 'Returned to your wallet'], ['Paid Jay Coffee', 'Declined'])
  })

  test('says what the member can do about each top-up the bank refused, and about no other', async () => {
    const at = (minute: number) => ({ requestedAt: `2026-11-24T10:${String(minute)}:00.000Z` })
    fakeRoutes({
      ...signedInRoutes,
      [topUpsRoute]: {
        body: topUpPage([
          topUp({ status: 'FAILED', refusalCode: 'HOLDER_MISMATCH', ...at(16) }),
          topUp({ status: 'FAILED', refusalCode: 'LIMIT_EXCEEDED', ...at(15) }),
          topUp({ status: 'FAILED', refusalCode: null, ...at(14) }),
          topUp({ status: 'FAILED', ...at(13) }),
          topUp({ status: 'CHARGE_REFUSED_BUT_MOVED', refusalCode: 'BANK_ERROR', ...at(12) }),
          topUp({ status: 'PENDING', refusalCode: 'BANK_ERROR', ...at(11) }),
          topUp({ status: 'SUCCEEDED', refusalCode: 'BANK_ERROR', ...at(10) }),
        ]),
      },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    const noReason = 'We have no reason from your bank. Try again later, or link another account on the Bank account page.'
    await expectEntries(
      ['Failed', 'Your bank says someone else holds this account. Link an account in your own name on the Bank account page.'],
      ['Failed', 'This is over the limit of your bank account. Add a smaller amount, or try again later.'],
      ['Failed', noReason],
      ['Failed', noReason],
      ['Being checked'],
      ['In progress'],
      ['Done'],
    )
    const entries = (await region('Your history')).getAllByRole('listitem').map((item) => item.textContent)
    for (const entry of entries.slice(4)) expect(entry).not.toMatch(/Your bank/)
  })

  test('tells a payment being confirmed from one that support checks', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: {
        body: paymentPage([
          payment({ paymentId: 13, paymentStatus: 'REQUESTED', confirmation: 'IN_REVIEW', sweepAttempts: 5, approvedAt: null, requestedAt: '2026-11-24T10:03:00.000Z' }),
          payment({ paymentId: 12, paymentStatus: 'REQUESTED', confirmation: 'RETRYING', sweepAttempts: 2, approvedAt: null, requestedAt: '2026-11-24T10:02:00.000Z' }),
          payment({ paymentId: 11, paymentStatus: 'REQUESTED', confirmation: 'CONFIRMING', sweepAttempts: 0, approvedAt: null, requestedAt: '2026-11-24T10:01:00.000Z' }),
        ]),
      },
    })
    renderApp('/history', { signedIn: true })

    await expectEntries(['Paid Jay Coffee', 'Being checked by support'], ['Paid Jay Coffee', 'Being confirmed'], ['Paid Jay Coffee', 'Being confirmed'])
  })

  test('says that support settled a remittance whose refund the ledger refused', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([remittance({ remittanceStatus: 'REFUND_CLOSED', requestedAt: '2026-11-24T10:02:00.000Z' })]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    await expectEntries(['Sent to Kim Minji', 'Not delivered, settled by support'])
  })

  test('asks once for the name of each member it shows, and for the merchants it shows in one request', async () => {
    const shownMembers = Array.from({ length: 24 }, (_, index) => String(100 + index))
    const sent = Array.from({ length: 48 }, (_, index) =>
      remittance({ toMembershipId: shownMembers[index % 24], requestedAt: minutesBefore(10 + index) }),
    )
    const requests = fakeRoutes({
      ...signedInRoutes,
      ...names,
      ...Object.fromEntries(
        shownMembers.map((id) => [`GET /api/membership/memberships/${id}/name`, { body: { membershipId: id, name: `Name ${id}`, corp: false } }]),
      ),
      [`${merchantsRoute}?ids=7,8`]: { body: { merchants: [{ membershipId: '7', name: 'Jay Coffee', corp: true }], nextBefore: null } },
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage(sent, 'older') },
      [paymentsRoute]: {
        body: paymentPage([
          payment({ paymentId: 1, requestedAt: minutesBefore(1) }),
          payment({ paymentId: 2, franchiseId: '8', requestedAt: minutesBefore(2) }),
        ]),
      },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findAllByText('Sent to Name 100')).toHaveLength(2)
    expect(nameRequests(requests).toSorted()).toEqual(
      [...shownMembers.map((id) => `/api/membership/memberships/${id}/name`), '/api/membership/memberships/merchants?ids=7,8'].toSorted(),
    )
    expect(await history.findByText('Paid Jay Coffee')).toBeInTheDocument()
  })

  test('asks for the names of more than 200 merchants 200 at a time', async () => {
    const merchantIds = Array.from({ length: 201 }, (_, index) => String(1000 + index))
    const named = (ids: string[]) => ({
      body: { merchants: ids.map((id) => ({ membershipId: id, name: `Shop ${id}`, corp: true })), nextBefore: null },
    })
    const requests = fakeRoutes({
      ...signedInRoutes,
      [`${merchantsRoute}?ids=${merchantIds.slice(0, 200).join(',')}`]: named(merchantIds.slice(0, 200)),
      [`${merchantsRoute}?ids=${merchantIds.slice(200).join(',')}`]: named(merchantIds.slice(200)),
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: {
        body: paymentPage(
          merchantIds.map((id, index) =>
            payment({ paymentId: index + 1, requestId: `r-${id}`, franchiseId: id, requestedAt: minutesBefore(index) }),
          ),
        ),
      },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByText('Paid Shop 1000')).toBeInTheDocument()
    expect(await history.findByText('Paid Shop 1200')).toBeInTheDocument()
    expect(nameRequests(requests).filter((url) => url.includes('/merchants?'))).toHaveLength(2)
  })

  test('names the merchants of a batch that answered when another batch of names does not answer', async () => {
    const merchantIds = Array.from({ length: 201 }, (_, index) => String(1000 + index))
    fakeRoutes({
      ...signedInRoutes,
      [`${merchantsRoute}?ids=${merchantIds.slice(0, 200).join(',')}`]: { status: 503 },
      [`${merchantsRoute}?ids=${merchantIds.slice(200).join(',')}`]: {
        body: { merchants: [{ membershipId: '1200', name: 'Shop 1200', corp: true }], nextBefore: null },
      },
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: {
        body: paymentPage(
          merchantIds.map((id, index) =>
            payment({ paymentId: index + 1, requestId: `r-${id}`, franchiseId: id, requestedAt: minutesBefore(index) }),
          ),
        ),
      },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByText('Paid Shop 1200')).toBeInTheDocument()
    expect(history.getByText('Paid member 1000')).toBeInTheDocument()
  })

  test('money that did not move shows its amount without a sign', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([topUp({ status: 'FAILED', requestedAt: minutesBefore(3) })]) },
      [remittancesRoute]: { body: remittancePage([remittance({ remittanceStatus: 'FAILED', requestedAt: minutesBefore(2) })]) },
      [paymentsRoute]: { body: paymentPage([payment({ paymentStatus: 'FAILED', approvedAt: null, requestedAt: minutesBefore(1) })]) },
    })
    renderApp('/history', { signedIn: true })

    await expectEntries(['Paid Jay Coffee', 'Declined'], ['Sent to Kim Minji', 'Declined'], ['Added money', 'Failed'])
    const history = await region('Your history')
    expect(history.getAllByRole('listitem').map((item) => item.querySelector('.history-amount')?.textContent)).toEqual([
      '₩12,000',
      '₩5,000',
      '₩30,000',
    ])
  })

  test('pages the history older and newer without leaving out what lies between the lists', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: {
        body: topUpPage([topUp({ requestId: 't-1', requestedAt: minutesBefore(1) }), topUp({ requestId: 't-3', requestedAt: minutesBefore(3) })], 'mark-3'),
      },
      [`${topUpsRoute}&before=mark-3`]: {
        body: topUpPage([
          topUp({ requestId: 't-3b', amount: 7000, requestedAt: minutesBefore(3) }),
          topUp({ requestId: 't-4', requestedAt: minutesBefore(4) }),
        ]),
      },
      [remittancesRoute]: {
        body: remittancePage([
          remittance({ remittanceId: 'r-2', requestedAt: minutesBefore(2) }),
          remittance({ remittanceId: 'r-5', requestedAt: minutesBefore(5), toMembershipId: '9' }),
        ]),
      },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })
    const user = userEvent.setup()

    const history = await region('Your history')
    await waitFor(() => {
      expect(history.getAllByRole('listitem')).toHaveLength(2)
    })
    expect(history.getByRole('button', { name: 'Newer' })).toBeDisabled()
    await user.click(history.getByRole('button', { name: 'Older' }))
    expect(await history.findByText('Sent to member 9')).toBeInTheDocument()
    expect(history.getAllByRole('listitem')).toHaveLength(4)
    expect(history.getAllByRole('listitem').map((item) => item.querySelector('.history-amount')?.textContent)).toContain('+₩7,000')
    expect(history.getByRole('button', { name: 'Older' })).toBeDisabled()
    await user.click(history.getByRole('button', { name: 'Newer' }))
    await waitFor(() => {
      expect(history.getAllByRole('listitem')).toHaveLength(2)
    })
    expect(history.queryByText('Sent to member 9')).not.toBeInTheDocument()
    expect(history.getByRole('button', { name: 'Newer' })).toBeDisabled()
  })

  test('reads on by itself when every row of a page of a list has the time the page ends on', async () => {
    fakeRoutes({
      ...signedInRoutes,
      [topUpsRoute]: {
        body: topUpPage(
          [topUp({ requestId: 't-1', requestedAt: minutesBefore(3) }), topUp({ requestId: 't-2', requestedAt: minutesBefore(3) })],
          'mark-2',
        ),
      },
      [`${topUpsRoute}&before=mark-2`]: { body: topUpPage([topUp({ requestId: 't-3', amount: 7000, requestedAt: minutesBefore(3) })]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    await waitFor(() => {
      expect(history.getAllByRole('listitem')).toHaveLength(3)
    })
    expect(history.queryByText(/Nothing has happened in your wallet yet/)).not.toBeInTheDocument()
  })

  test('a list that ends on a time that cannot be read still shows the rest of the history', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([topUp({ requestId: 't-1', requestedAt: 'not a time' })], 'mark-1') },
      [remittancesRoute]: { body: remittancePage([remittance({ requestedAt: minutesBefore(2) })]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByText('Sent to Kim Minji')).toBeInTheDocument()
  })

  test('names a member without a name by the member id', async () => {
    fakeRoutes({
      ...signedInRoutes,
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([remittance({ toMembershipId: '9' })]) },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByText('Sent to member 9')).toBeInTheDocument()
  })

  test('a member with no history is told how to start', async () => {
    fakeRoutes({ ...signedInRoutes, [topUpsRoute]: { body: topUpPage([]) }, [remittancesRoute]: { body: remittancePage([]) }, [paymentsRoute]: { body: paymentPage([]) } })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByText(/Nothing has happened in your wallet yet/)).toBeInTheDocument()
    expect(history.getByRole('link', { name: 'Add money' })).toHaveAttribute('href', '/')
  })

  test('a part of the history the server does not answer shows an error, and the rest is listed', async () => {
    fakeRoutes({
      ...signedInRoutes,
      ...names,
      [topUpsRoute]: { body: topUpPage([topUp({})]) },
      [remittancesRoute]: { status: 503 },
      [paymentsRoute]: { body: paymentPage([]) },
    })
    renderApp('/history', { signedIn: true })

    const history = await region('Your history')
    expect(await history.findByRole('alert')).toHaveTextContent('HTTP 503')
    expect(await history.findByText('Added money')).toBeInTheDocument()
  })
})
