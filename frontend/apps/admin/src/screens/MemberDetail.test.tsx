import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { heldByQueries, member, region, renderApp, signedInAs } from '../test/render'

const findRoute = 'GET /api/membership/memberships/1'
const modifyRoute = 'PUT /api/membership/memberships/1'
const walletRoute = 'POST /api/money/money/member-money'
const accountRoute = 'GET /api/banking/banking/account/1'
const topUpsRoute = 'GET /api/money/money/top-ups/1'
const remittancesRoute = 'GET /api/remittance/remittance/1'
const paymentsRoute = 'GET /api/payment/payment/history/1'
const merchantRoute = 'GET /api/payment/merchants/1'
const changeMerchantRoute = 'PUT /api/payment/merchants/1'
const keysRoute = 'GET /api/payment/merchants/1/api-keys'
const issueKeyRoute = 'POST /api/payment/merchants/1/api-keys'
const revokeKeyRoute = 'DELETE /api/payment/merchants/1/api-keys/4'

const liveKey = { keyId: 4, prefix: 'jp_4a1b2c3d', createdAt: '2026-12-01T09:00:00.000Z', revokedAt: null }
const revokedKey = { keyId: 3, prefix: 'jp_9f8e7d6c', createdAt: '2026-11-20T09:00:00.000Z', revokedAt: '2026-11-30T09:00:00.000Z' }

function generatedKey() {
  return `jp_${crypto.randomUUID().replaceAll('-', '')}${crypto.randomUUID().replaceAll('-', '')}`
}

function merchantWithKeys(role: 'OPERATOR' | 'VIEWER', keys: object[]) {
  return { ...signedInAs(role), [findRoute]: { body: { ...member, corp: true } }, [keysRoute]: { body: keys } }
}

function everythingKept() {
  const stores = [localStorage, sessionStorage].map((store) => JSON.stringify(Object.entries(store)))
  return [...stores, window.location.href, document.cookie].join('\n')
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

const memberRoutes = {
  [walletRoute]: { body: [{ memberMoneyId: '1', membershipId: '1', balance: 7000 }] },
  [accountRoute]: {
    body: { registeredBankAccountId: '5', membershipId: '1', bankName: 'Jay Bank', bankAccountNumber: '9002-1', linkedStatusIsValid: true },
  },
  [topUpsRoute]: { body: [{ requestId: 'top-up-1', amount: 10000, status: 'SUCCEEDED', requestedAt: '2026-11-24T09:00:00.000Z' }] },
  [remittancesRoute]: {
    body: [
      remittance({ requestId: 'remit-in', fromMembershipId: '3', toMembershipId: '1', amount: 2000, requestedAt: '2026-11-24T11:00:00.000Z' }),
      remittance({
        requestId: 'remit-bank',
        remittanceType: 1,
        toMembershipId: null,
        toBankName: 'Jay Bank',
        toBankAccountNumber: '4002-1',
        remittanceStatus: 'REFUNDED',
        requestedAt: '2026-11-24T10:30:00.000Z',
      }),
      remittance({ requestId: 'remit-1' }),
    ],
  },
  [paymentsRoute]: {
    body: [
      {
        paymentId: 10,
        requestId: 'pay-1',
        requestMembershipId: '1',
        franchiseId: '7',
        requestPrice: 12000,
        feeRateBasisPoints: 300,
        fee: 360,
        payout: 11640,
        paymentStatus: 'PAID',
        approvedAt: '2026-11-24T12:00:00.000Z',
        requestedAt: '2026-11-24T12:00:00.000Z',
      },
    ],
  },
}

describe('member detail', () => {
  test('shows the member in an edit form', async () => {
    fakeRoutes({ ...signedInAs(), [findRoute]: { body: member } })
    renderApp('/members/1')

    expect(await screen.findByRole('heading', { name: 'Member #1' })).toBeInTheDocument()
    const form = await region('Profile')
    expect(form.getByLabelText('Name')).toHaveValue('Hong Gildong')
    expect(form.getByLabelText('Email')).toHaveValue('hong@example.com')
    expect(form.getByLabelText('Address')).toHaveValue('Seoul')
    expect(form.getByLabelText('Active')).toBeChecked()
    expect(form.getByLabelText('Corporate account')).not.toBeChecked()
  })

  test('saves changes with the boolean fields the backend reads', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [findRoute]: { body: member },
      [modifyRoute]: { body: { ...member, email: 'gildong@example.com', valid: false } },
    })
    const user = renderApp('/members/1')

    const form = await region('Profile')
    const email = form.getByLabelText('Email')
    await user.clear(email)
    await user.type(email, 'gildong@example.com')
    await user.click(form.getByLabelText('Active'))
    await user.click(form.getByRole('button', { name: 'Save changes' }))

    expect(await form.findByRole('status')).toHaveTextContent('Saved.')
    const sent = requests.find((r) => r.method === 'PUT')
    expect(sent?.contentType).toBe('application/json')
    expect(jsonBody(sent)).toEqual({
      membershipId: '1',
      name: 'Hong Gildong',
      email: 'gildong@example.com',
      address: 'Seoul',
      valid: false,
      corp: false,
    })
  })

  test('a rejected save shows the server error', async () => {
    fakeRoutes({ ...signedInAs(), [findRoute]: { body: member }, [modifyRoute]: { status: 500 } })
    const user = renderApp('/members/1')

    const form = await region('Profile')
    await user.click(form.getByRole('button', { name: 'Save changes' }))

    expect(await form.findByRole('alert')).toHaveTextContent('HTTP 500')
  })

  test('a member that cannot be loaded shows the error', async () => {
    fakeRoutes({ ...signedInAs(), [findRoute]: { body: undefined } })
    renderApp('/members/1')

    expect(await screen.findByRole('alert')).toHaveTextContent('empty response')
  })

  test('shows the balance and the linked bank account', async () => {
    const requests = fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: member }, ...memberRoutes })
    renderApp('/members/1')

    const wallet = await region('Wallet')
    expect(await wallet.findByText('₩7,000')).toBeInTheDocument()
    const account = await region('Bank account')
    expect(await account.findByText('Jay Bank')).toBeInTheDocument()
    expect(account.getByText('9002-1')).toBeInTheDocument()
    expect(account.getByText('Linked')).toBeInTheDocument()
    expect(jsonBody(requests.find((r) => r.url === '/api/money/money/member-money'))).toEqual({ targetMembershipIds: ['1'] })
  })

  test('lists the top-ups, remittances and payments newest first, each with its flow and the other member', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: member }, ...memberRoutes })
    renderApp('/members/1')

    const history = await region('History')
    await waitFor(() => {
      expect(history.getAllByRole('row')).toHaveLength(6)
    })
    const entries = history.getAllByRole('row').slice(1)
    expect(entries.map((row) => within(row).getAllByRole('cell')[1]?.textContent)).toEqual([
      'Payment',
      'Remittance',
      'Remittance',
      'Remittance',
      'Top-up',
    ])
    const payment = within(entries[0] as HTMLElement)
    expect(payment.getByText('To merchant')).toBeInTheDocument()
    expect(payment.getByRole('link', { name: '7' })).toHaveAttribute('href', '/members/7')
    expect(payment.getByText('-₩12,000')).toBeInTheDocument()
    expect(payment.getByText('Paid')).toBeInTheDocument()
    expect(payment.getByRole('link', { name: 'pay-1' })).toHaveAttribute('href', '/event-flow?flowType=PAYMENT&flowId=pay-1')
    const received = within(entries[1] as HTMLElement)
    expect(received.getByText('From member')).toBeInTheDocument()
    expect(received.getByRole('link', { name: '3' })).toHaveAttribute('href', '/members/3')
    expect(received.getByText('+₩2,000')).toBeInTheDocument()
    expect(within(entries[2] as HTMLElement).getByText('To Jay Bank 4002-1')).toBeInTheDocument()
    expect(within(entries[2] as HTMLElement).getByText('Refunded')).toBeInTheDocument()
    const sent = within(entries[3] as HTMLElement)
    expect(sent.getByText('To member')).toBeInTheDocument()
    expect(sent.getByRole('link', { name: 'remit-1' })).toHaveAttribute('href', '/event-flow?flowType=REMITTANCE&flowId=remit-1')
    const topUp = within(entries[4] as HTMLElement)
    expect(topUp.getByText('+₩10,000')).toBeInTheDocument()
    expect(topUp.getByText('Succeeded')).toBeInTheDocument()
    expect(topUp.getByRole('link', { name: 'top-up-1' })).toHaveAttribute('href', '/event-flow?flowType=RECHARGE&flowId=top-up-1')
  })

  test('a member without a wallet, a bank account or any history says so', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: member },
      [walletRoute]: { body: [] },
      [accountRoute]: { status: 404 },
      [topUpsRoute]: { body: [] },
      [remittancesRoute]: { body: [] },
      [paymentsRoute]: { body: [] },
    })
    renderApp('/members/1')

    expect(await (await region('Wallet')).findByText('No wallet yet.')).toBeInTheDocument()
    expect(await (await region('Bank account')).findByText('No bank account linked.')).toBeInTheDocument()
    expect(await (await region('History')).findByText('No top-ups, remittances or payments yet.')).toBeInTheDocument()
  })

  test('a history list that fails shows its error and the other lists still show', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: member }, ...memberRoutes, [remittancesRoute]: { status: 503 } })
    renderApp('/members/1')

    const history = await region('History')
    expect(await history.findByRole('alert')).toHaveTextContent('HTTP 503')
    expect(await history.findByText('Payment')).toBeInTheDocument()
    expect(history.getByText('Top-up')).toBeInTheDocument()
    expect(history.queryByText('Remittance')).not.toBeInTheDocument()
  })

  test('an operator switches a corporate member off as a merchant and changes its fee rate', async () => {
    const requests = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE' } },
      [changeMerchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 250, merchantStatus: 'SUSPENDED' } },
    })
    const user = renderApp('/members/1')

    const card = await region('Merchant')
    const feeRate = await card.findByLabelText('Fee rate in basis points')
    expect(feeRate).toHaveValue(300)
    expect(card.getByLabelText('Takes payments and gets payouts')).toBeChecked()
    await user.clear(feeRate)
    await user.type(feeRate, '250')
    await user.click(card.getByLabelText('Takes payments and gets payouts'))
    await user.click(card.getByRole('button', { name: 'Save merchant' }))

    expect(await card.findByRole('status')).toHaveTextContent('Saved.')
    expect(jsonBody(requests.find((r) => r.method === 'PUT'))).toEqual({ feeRateBasisPoints: 250, merchantStatus: 'SUSPENDED' })
  })

  test('a viewer sees the merchant terms without a way to change them', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'SUSPENDED' } },
    })
    renderApp('/members/1')

    const card = await region('Merchant')
    expect(await card.findByLabelText('Fee rate in basis points')).toBeDisabled()
    expect(card.getByLabelText('Takes payments and gets payouts')).not.toBeChecked()
    expect(card.queryByRole('button', { name: 'Save merchant' })).not.toBeInTheDocument()
  })

  test('a corporate member that was never paid has no merchant record yet', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: { ...member, corp: true } }, [merchantRoute]: { status: 404 } })
    renderApp('/members/1')

    expect(await (await region('Merchant')).findByText(/No merchant record yet/)).toBeInTheDocument()
  })

  test('a member that is not corporate has no merchant card', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: member } })
    renderApp('/members/1')

    await region('Profile')
    expect(screen.queryByRole('region', { name: 'Merchant' })).not.toBeInTheDocument()
  })

  test('a viewer sees the profile without a way to change it', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [findRoute]: { body: member } })
    renderApp('/members/1')

    const form = await region('Profile')
    expect(form.getByLabelText('Name')).toBeDisabled()
    expect(form.getByLabelText('Email')).toBeDisabled()
    expect(form.getByLabelText('Address')).toBeDisabled()
    expect(form.getByLabelText('Active')).toBeDisabled()
    expect(form.getByLabelText('Corporate account')).toBeDisabled()
    expect(form.queryByRole('button', { name: 'Save changes' })).not.toBeInTheDocument()
  })

  test('lists the API keys of a merchant by prefix, with the time each was created and revoked', async () => {
    fakeRoutes(merchantWithKeys('VIEWER', [revokedKey, liveKey]))
    renderApp('/members/1')

    const card = await region('API keys')
    const rows = (await card.findAllByRole('row')).slice(1).map((row) => within(row).getAllByRole('cell').map((cell) => cell.textContent))
    expect(rows).toEqual([
      ['jp_9f8e7d6c...', expect.stringContaining('Nov 20, 2026'), expect.stringContaining('Nov 30, 2026'), ''],
      ['jp_4a1b2c3d...', expect.stringContaining('Dec 1, 2026'), 'Active', ''],
    ])
  })

  test('a viewer sees the API keys without a way to create or revoke one', async () => {
    fakeRoutes(merchantWithKeys('VIEWER', [liveKey]))
    renderApp('/members/1')

    const card = await region('API keys')
    await card.findByText('jp_4a1b2c3d...')
    expect(card.queryByRole('button')).not.toBeInTheDocument()
  })

  test('a merchant without a key says so', async () => {
    fakeRoutes(merchantWithKeys('OPERATOR', []))
    renderApp('/members/1')

    const card = await region('API keys')
    expect(await card.findByText('No API key yet.')).toBeInTheDocument()
    expect(card.getByRole('button', { name: 'Create API key' })).toBeEnabled()
  })

  test('an operator creates a key, sees it once with a warning, and it is gone after closing', async () => {
    const key = generatedKey()
    const issued = { keyId: 5, key, prefix: key.slice(0, 11), createdAt: '2026-12-06T09:00:00.000Z' }
    const routes: Record<string, { body: unknown }> = { ...merchantWithKeys('OPERATOR', [liveKey]), [issueKeyRoute]: { body: issued } }
    const requests = fakeRoutes(routes)
    const user = renderApp('/members/1')

    const card = await region('API keys')
    await card.findByText('jp_4a1b2c3d...')
    routes[keysRoute] = { body: [liveKey, { keyId: 5, prefix: issued.prefix, createdAt: issued.createdAt, revokedAt: null }] }
    await user.click(card.getByRole('button', { name: 'Create API key' }))

    const shown = await card.findByRole('status')
    expect(shown).toHaveTextContent(key)
    expect(shown).toHaveTextContent('Copy this key now. It is shown once and cannot be read again.')
    expect(await card.findByText(`${issued.prefix}...`)).toBeInTheDocument()
    expect(requests.find((request) => request.method === 'POST' && request.url.endsWith('/api-keys'))?.body).toBeNull()
    expect(everythingKept()).not.toContain(key)

    await user.click(card.getByRole('button', { name: 'I copied the key' }))

    expect(card.queryByRole('status')).not.toBeInTheDocument()
    expect(document.body.innerHTML).not.toContain(key)
    expect(everythingKept()).not.toContain(key)
  })

  test('the key that was created is not kept where another screen or a later visit could read it', async () => {
    const key = generatedKey()
    const issued = { keyId: 5, key, prefix: key.slice(0, 11), createdAt: '2026-12-06T09:00:00.000Z' }
    fakeRoutes({ ...merchantWithKeys('OPERATOR', []), [issueKeyRoute]: { body: issued } })
    const user = renderApp('/members/1')

    const card = await region('API keys')
    await user.click(await card.findByRole('button', { name: 'Create API key' }))
    expect(await card.findByRole('status')).toHaveTextContent(key)
    await user.click(screen.getByRole('link', { name: 'Back to members' }))

    await waitFor(() => {
      expect(screen.queryByRole('region', { name: 'API keys' })).not.toBeInTheDocument()
    })
    expect(JSON.stringify(heldByQueries())).not.toContain(key)
  })

  test('an operator revokes a key only after confirming', async () => {
    const routes: Record<string, { body: unknown }> = {
      ...merchantWithKeys('OPERATOR', [revokedKey, liveKey]),
      [revokeKeyRoute]: { body: { ...liveKey, revokedAt: '2026-12-06T09:30:00.000Z' } },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/members/1')
    const revocations = () => requests.filter((request) => request.method === 'DELETE')

    const card = await region('API keys')
    expect(await card.findAllByRole('button', { name: /^Revoke/ })).toHaveLength(1)
    await user.click(card.getByRole('button', { name: 'Revoke jp_4a1b2c3d...' }))
    expect(card.getByText('Revoke jp_4a1b2c3d...? Requests with this key are refused at once.')).toBeInTheDocument()
    await user.click(card.getByRole('button', { name: 'Keep the key' }))
    expect(revocations()).toHaveLength(0)

    await user.click(card.getByRole('button', { name: 'Revoke jp_4a1b2c3d...' }))
    routes[keysRoute] = { body: [revokedKey, { ...liveKey, revokedAt: '2026-12-06T09:30:00.000Z' }] }
    await user.click(card.getByRole('button', { name: 'Revoke the key' }))

    await waitFor(() => {
      expect(card.queryByRole('button', { name: /^Revoke/ })).not.toBeInTheDocument()
    })
    expect(revocations().map((request) => request.url)).toEqual(['/api/payment/merchants/1/api-keys/4'])
    expect(card.queryByText('Active')).not.toBeInTheDocument()
  })

  test('a key that could not be created or revoked shows the server error', async () => {
    fakeRoutes({ ...merchantWithKeys('OPERATOR', [liveKey]), [issueKeyRoute]: { status: 500 }, [revokeKeyRoute]: { status: 500 } })
    const user = renderApp('/members/1')

    const card = await region('API keys')
    await user.click(await card.findByRole('button', { name: 'Create API key' }))
    expect(await card.findByRole('alert')).toHaveTextContent('HTTP 500')
    await user.click(card.getByRole('button', { name: 'Revoke jp_4a1b2c3d...' }))
    await user.click(card.getByRole('button', { name: 'Revoke the key' }))

    await waitFor(() => {
      expect(card.getAllByRole('alert')).toHaveLength(1)
    })
    expect(card.getByRole('alert')).toHaveTextContent('HTTP 500')
    expect(card.queryByRole('status')).not.toBeInTheDocument()
  })

  test('a member that is not corporate has no API keys card', async () => {
    const requests = fakeRoutes({ ...signedInAs('OPERATOR'), [findRoute]: { body: member } })
    renderApp('/members/1')

    await region('Profile')
    expect(screen.queryByRole('region', { name: 'API keys' })).not.toBeInTheDocument()
    expect(requests.filter((request) => request.url.includes('api-keys'))).toEqual([])
  })
})
