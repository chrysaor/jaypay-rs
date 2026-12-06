import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { member, region, renderApp, signedInAs } from '../test/render'

const findRoute = 'GET /api/membership/memberships/1'
const modifyRoute = 'PUT /api/membership/memberships/1'
const walletRoute = 'POST /api/money/money/member-money'
const accountRoute = 'GET /api/banking/banking/account/1'
const topUpsRoute = 'GET /api/money/money/top-ups/1'
const remittancesRoute = 'GET /api/remittance/remittance/1'
const paymentsRoute = 'GET /api/payment/payment/history/1'
const merchantRoute = 'GET /api/payment/merchants/1'
const changeMerchantRoute = 'PUT /api/payment/merchants/1'
const merchantChangesRoute = 'GET /api/payment/merchants/1/changes'
const membershipChangesRoute = 'GET /api/membership/memberships/1/changes'
const accountChangesRoute = 'GET /api/banking/banking/account/1/changes'
const keyChangesRoute = 'GET /api/payment/merchants/1/api-key-changes'

function merchantChange(overrides: object) {
  return {
    changeId: 1,
    term: 'FEE_RATE',
    valueBefore: null,
    valueAfter: '300',
    reasonCode: 'ENROLLED',
    reason: 'Enrolled by its first payment',
    reference: null,
    changedBy: 'SYSTEM',
    staff: null,
    changedAt: '2026-11-24T09:00:00.000Z',
    ...overrides,
  }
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
    await user.selectOptions(form.getByLabelText('Reason code'), 'CUSTOMER_REQUEST')
    await user.type(form.getByLabelText('Reason'), 'The member asked for a new email')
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
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'The member asked for a new email',
    })
  })

  test('an operator cannot save the profile without a reason', async () => {
    const requests = fakeRoutes({ ...signedInAs('OPERATOR'), [findRoute]: { body: member } })
    const user = renderApp('/members/1')

    const form = await region('Profile')
    expect(form.getByLabelText('Reason')).toBeRequired()
    await user.click(form.getByRole('button', { name: 'Save changes' }))

    expect(requests.some((r) => r.method === 'PUT')).toBe(false)
  })

  test('the change history shows who changed the profile, the bank account and the API keys and why', async () => {
    const recorded = { reference: null, staff: null, reasonCode: null, reason: null, service: null, changedAt: '2026-11-24T09:00:00.000Z' }
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [membershipChangesRoute]: {
        body: {
          changes: [
            {
              ...recorded,
              changeId: 2,
              field: 'CORP',
              valueBefore: 'false',
              valueAfter: 'true',
              changedBy: 'STAFF',
              staff: 'operator-kim',
              reasonCode: 'CUSTOMER_REQUEST',
              reason: 'Opened a shop',
              reference: 'CALL-7',
            },
            { ...recorded, changeId: 1, field: 'ADDRESS', valueBefore: 'Busan', valueAfter: 'Seoul', changedBy: 'MEMBER' },
            {
              ...recorded,
              changeId: 0,
              field: 'NAME',
              valueBefore: null,
              valueAfter: 'Kim',
              changedBy: 'SYSTEM',
              reasonCode: 'INSIDE_THE_NETWORK',
              reason: 'Signed up by a request from inside the network, which names no person',
              service: 'payment-service',
            },
          ],
          nextBefore: null,
        },
      },
      [accountChangesRoute]: {
        body: {
          changes: [
            {
              ...recorded,
              changeId: 3,
              accountBefore: null,
              accountAfter: { registeredBankAccountId: '5', bankName: 'Jay Bank', bankAccountNumber: '****02-1', linkedStatusIsValid: true },
              changedBy: 'MEMBER',
            },
          ],
          nextBefore: null,
        },
      },
      [keyChangesRoute]: {
        body: {
          changes: [{ ...recorded, changeId: 4, keyId: 8, prefix: 'jp_1a2b3c4d', action: 'REVOKED', changedBy: 'MEMBER' }],
          nextBefore: null,
        },
      },
    })
    renderApp('/members/1')

    const card = await region('Change history')
    expect(await card.findByText('operator-kim')).toBeInTheDocument()
    expect(card.getByText('CUSTOMER_REQUEST: Opened a shop (CALL-7)')).toBeInTheDocument()
    expect(card.getByText('Corporate account')).toBeInTheDocument()
    expect(await card.findByText('Jay Bank ****02-1')).toBeInTheDocument()
    expect(await card.findByText('jp_1a2b3c4d (#8)')).toBeInTheDocument()
    expect(card.getByText('Revoked')).toBeInTheDocument()
    expect(card.getAllByText('MEMBER')).toHaveLength(3)
    expect(card.getByText('System (payment-service)')).toBeInTheDocument()
  })

  test('a rejected save shows the server error', async () => {
    fakeRoutes({ ...signedInAs(), [findRoute]: { body: member }, [modifyRoute]: { status: 500 } })
    const user = renderApp('/members/1')

    const form = await region('Profile')
    await user.type(form.getByLabelText('Reason'), 'Checked')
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
      [merchantChangesRoute]: { body: { changes: [merchantChange({})], nextBefore: null } },
    })
    const user = renderApp('/members/1')

    const card = await region('Merchant')
    const feeRate = await card.findByLabelText('Fee rate in basis points')
    expect(feeRate).toHaveValue(300)
    expect(card.getByLabelText('Takes payments and gets payouts')).toBeChecked()
    await user.clear(feeRate)
    await user.type(feeRate, '250')
    await user.click(card.getByLabelText('Takes payments and gets payouts'))
    await user.selectOptions(card.getByLabelText('Reason code'), 'OTHER')
    await user.type(card.getByLabelText('Reason'), ' Chargebacks under review ')
    await user.type(card.getByLabelText('Reference'), 'RISK-3')
    await user.click(card.getByRole('button', { name: 'Save merchant' }))

    expect(await card.findByRole('status')).toHaveTextContent('Saved.')
    expect(jsonBody(requests.find((r) => r.method === 'PUT'))).toEqual({
      feeRateBasisPoints: 250,
      merchantStatus: 'SUSPENDED',
      reasonCode: 'OTHER',
      reason: 'Chargebacks under review',
      reference: 'RISK-3',
    })
  })

  test('an operator cannot save the merchant terms without a reason', async () => {
    const requests = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE' } },
      [merchantChangesRoute]: { body: { changes: [], nextBefore: null } },
    })
    const user = renderApp('/members/1')

    const card = await region('Merchant')
    expect(await card.findByLabelText('Reason')).toBeRequired()
    await user.click(card.getByRole('button', { name: 'Save merchant' }))

    expect(requests.some((r) => r.method === 'PUT')).toBe(false)
  })

  test('a viewer sees the merchant terms without a way to change them', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: {
        body: {
          merchantId: '1',
          feeRateBasisPoints: 300,
          merchantStatus: 'SUSPENDED',
          suspendedAt: '2026-11-25T10:00:00.000Z',
          suspensionReasonCode: 'OTHER',
          suspensionReason: 'Chargebacks under review',
        },
      },
      [merchantChangesRoute]: {
        body: {
          changes: [
            merchantChange({
              changeId: 2,
              term: 'STATUS',
              valueBefore: 'ACTIVE',
              valueAfter: 'SUSPENDED',
              reasonCode: 'OTHER',
              reason: 'Chargebacks under review',
              reference: 'RISK-3',
              changedBy: 'STAFF',
              staff: 'operator-kim',
            }),
            merchantChange({}),
          ],
          nextBefore: null,
        },
      },
    })
    renderApp('/members/1')

    const card = await region('Merchant')
    expect(await card.findByLabelText('Fee rate in basis points')).toBeDisabled()
    expect(card.getByLabelText('Takes payments and gets payouts')).not.toBeChecked()
    expect(card.queryByRole('button', { name: 'Save merchant' })).not.toBeInTheDocument()
    expect(card.queryByLabelText('Reason')).not.toBeInTheDocument()
    expect(card.getByRole('note')).toHaveTextContent('Chargebacks under review')
    expect(await card.findByText('operator-kim')).toBeInTheDocument()
    expect(card.getByText('SYSTEM')).toBeInTheDocument()
    expect(card.getByText('OTHER: Chargebacks under review (RISK-3)')).toBeInTheDocument()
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
})
