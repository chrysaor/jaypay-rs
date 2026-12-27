import { fakeRoutes, jsonBody, type ReceivedRequest } from '@jaypay/api/testing'
import { screen, waitFor } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { member, region, renderApp, signedInRoutes } from '../test/render'

const notice = 'Link a bank account to start. You can add, send, receive and pay money once it is linked.'

function topUpPage(rows: unknown[], nextBefore: string | null = null) {
  return { topUps: rows, nextBefore }
}

const balanceRoute = 'POST /api/money/money/member-money'
const topUpRoute = 'POST /api/money/money/increase-eda'
const topUpsRoute = 'GET /api/money/money/top-ups/1?size=50'
const asked = { moneyChangingRequestId: '42', moneyChangingType: 1, moneyChangingResultStatus: 0, amount: 10000 }
const listed = (request: ReceivedRequest | undefined, status: string, refusal: object = {}) => [
  { requestId: (jsonBody(request) as { requestId: string }).requestId, amount: 10000, status, requestedAt: '2026-12-03T05:00:00Z', ...refusal },
]
const slow = { timeout: 5000 }

describe('wallet', () => {
  test("shows the signed-in member's balance", async () => {
    const requests = fakeRoutes({
      ...signedInRoutes,
      [balanceRoute]: { body: [{ memberMoneyId: '3', membershipId: '1', balance: 25000 }] },
    })
    renderApp('/', { signedIn: true })

    const balance = await region('Balance')
    expect(await balance.findByText('₩25,000')).toBeInTheDocument()
    expect(jsonBody(requests.find((r) => r.url.endsWith('/member-money')))).toEqual({ targetMembershipIds: ['1'] })
  })

  test('a member without money yet sees a zero balance', async () => {
    fakeRoutes({ ...signedInRoutes, [balanceRoute]: { body: [] } })
    renderApp('/', { signedIn: true })

    expect(await (await region('Balance')).findByText('₩0')).toBeInTheDocument()
  })

  test('adding money asks the bank and shows the money once the bank sent it', async () => {
    const routes: Record<string, { body: unknown }> = {
      ...signedInRoutes,
      [balanceRoute]: { body: [{ memberMoneyId: '3', membershipId: '1', balance: 0 }] },
      [topUpRoute]: { body: asked },
      [topUpsRoute]: { body: topUpPage([]) },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/', { signedIn: true })
    const balance = await region('Balance')
    await balance.findByText('₩0')

    const charge = await region('Add money')
    await user.type(charge.getByLabelText('Amount'), '10000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))

    expect(await charge.findByRole('status')).toHaveTextContent('Asking your bank for ₩10,000.')
    const sent = requests.find((r) => r.url.endsWith('/increase-eda'))
    const { requestId, ...charged } = jsonBody(sent) as Record<string, unknown>
    expect(requestId).toMatch(/^[0-9a-f-]{36}$/)
    expect(charged).toEqual({ targetMembershipId: '1', amount: 10000 })

    routes[balanceRoute] = { body: [{ memberMoneyId: '3', membershipId: '1', balance: 10000 }] }
    routes[topUpsRoute] = { body: topUpPage(listed(sent, 'SUCCEEDED')) }

    await waitFor(() => { expect(charge.getByRole('status')).toHaveTextContent('Added ₩10,000 to your wallet.'); }, slow)
    expect(await balance.findByText('₩10,000')).toBeInTheDocument()
  })

  test('a top-up the bank refuses is reported and adds nothing', async () => {
    const routes: Record<string, { body: unknown }> = {
      ...signedInRoutes,
      [balanceRoute]: { body: [] },
      [topUpRoute]: { body: asked },
      [topUpsRoute]: { body: topUpPage([]) },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/', { signedIn: true })

    const charge = await region('Add money')
    await user.type(charge.getByLabelText('Amount'), '10000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))
    await charge.findByRole('status')
    routes[topUpsRoute] = { body: topUpPage(listed(requests.find((r) => r.url.endsWith('/increase-eda')), 'FAILED')) }

    expect(await charge.findByRole('alert', {}, slow)).toHaveTextContent(
      'Your bank did not send ₩10,000, so nothing was added. We have no reason from your bank.',
    )
    expect(charge.queryByRole('status')).not.toBeInTheDocument()
  })

  test.each([
    ['ACCOUNT_SUSPENDED', 'Your bank has suspended this account. Link another account on the Bank account page.'],
    ['LIMIT_EXCEEDED', 'This is over the limit of your bank account. Add a smaller amount, or try again later.'],
    ['BANK_ERROR', 'Your bank had a problem. Try again later.'],
    ['A_CODE_OF_A_LATER_RELEASE', 'Your bank gave a reason we cannot name. Try again later, or link another account on the Bank account page.'],
    [null, 'We have no reason from your bank. Try again later, or link another account on the Bank account page.'],
  ])('a top-up the bank refuses with %s says what the member can do', async (refusalCode, advice) => {
    const routes: Record<string, { body: unknown }> = {
      ...signedInRoutes,
      [balanceRoute]: { body: [] },
      [topUpRoute]: { body: asked },
      [topUpsRoute]: { body: topUpPage([]) },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/', { signedIn: true })

    const charge = await region('Add money')
    await user.type(charge.getByLabelText('Amount'), '10000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))
    await charge.findByRole('status')
    routes[topUpsRoute] = { body: topUpPage(listed(requests.find((r) => r.url.endsWith('/increase-eda')), 'FAILED', { refusalCode })) }

    expect((await charge.findByRole('alert', {}, slow)).textContent).toBe(`Your bank did not send ₩10,000, so nothing was added. ${advice}`)
  })

  test('a member who linked no account yet sees where to link one', async () => {
    fakeRoutes({
      ...signedInRoutes,
      'GET /api/membership/memberships/1': { body: { ...member, valid: false } },
      [balanceRoute]: { body: [] },
    })
    renderApp('/', { signedIn: true })

    expect(await screen.findByText(notice)).toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'Link a bank account' })).toHaveAttribute('href', '/account')
  })

  test('a member who is valid sees no notice about a bank account', async () => {
    fakeRoutes({ ...signedInRoutes, [balanceRoute]: { body: [] } })
    renderApp('/', { signedIn: true })

    await region('Add money')
    await screen.findByText('Hong Gildong')

    expect(screen.queryByText(notice)).not.toBeInTheDocument()
  })

  test('a member without a bank account is told to link one on the first try', async () => {
    const requests = fakeRoutes({
      ...signedInRoutes,
      [balanceRoute]: { body: [] },
      [topUpRoute]: {
        status: 409,
        body: {
          error: 'BANK_ACCOUNT_NOT_REGISTERED',
          message: 'Register a bank account first. A top-up takes the money from it, and nothing changed.',
        },
      },
    })
    const user = renderApp('/', { signedIn: true })

    const charge = await region('Add money')
    await user.type(charge.getByLabelText('Amount'), '10000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))

    expect(await charge.findByRole('alert')).toHaveTextContent('Link a bank account first. The money comes from it.')
    expect(charge.queryByRole('status')).not.toBeInTheDocument()
    expect(requests.filter((r) => r.url.endsWith('/increase-eda'))).toHaveLength(1)
    expect(requests.filter((r) => r.url.includes('/top-ups/'))).toHaveLength(0)
  })

  test('retrying a failed charge reuses its request id so the wallet is charged once', async () => {
    const requests = fakeRoutes({ ...signedInRoutes, [balanceRoute]: { body: [] }, [topUpRoute]: { status: 502 } })
    const user = renderApp('/', { signedIn: true })

    const charge = await region('Add money')
    for (let attempt = 0; attempt < 2; attempt++) {
      await user.clear(charge.getByLabelText('Amount'))
      await user.type(charge.getByLabelText('Amount'), '10000')
      await user.click(charge.getByRole('button', { name: 'Add money' }))
      await charge.findByRole('alert')
    }
    await user.clear(charge.getByLabelText('Amount'))
    await user.type(charge.getByLabelText('Amount'), '20000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))

    await waitFor(() => {
      expect(requests.filter((r) => r.url.endsWith('/increase-eda'))).toHaveLength(3)
    })
    const ids = requests.filter((r) => r.url.endsWith('/increase-eda')).map((r) => (jsonBody(r) as { requestId: string }).requestId)
    expect(ids[1]).toBe(ids[0])
    expect(ids[2]).not.toBe(ids[0])
  })

  test('a charge the backend drops is reported', async () => {
    fakeRoutes({ ...signedInRoutes, [balanceRoute]: { body: [] }, [topUpRoute]: { body: undefined } })
    const user = renderApp('/', { signedIn: true })

    const charge = await region('Add money')
    await user.type(charge.getByLabelText('Amount'), '10000')
    await user.click(charge.getByRole('button', { name: 'Add money' }))

    expect(await charge.findByRole('alert')).toHaveTextContent('empty response')
  })

  test('a balance that cannot be loaded shows the error', async () => {
    fakeRoutes({ ...signedInRoutes, [balanceRoute]: { status: 502 } })
    renderApp('/', { signedIn: true })

    expect(await (await region('Balance')).findByRole('alert')).toHaveTextContent('HTTP 502')
  })
})
