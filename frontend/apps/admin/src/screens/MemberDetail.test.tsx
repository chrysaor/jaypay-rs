import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { formatDateTime } from '@jaypay/ui/format'
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, test } from 'vitest'
import { member, region, renderApp, signedInAs } from '../test/render'

function topUpPage(rows: unknown[], nextBefore: string | null = null) {
  return { topUps: rows, nextBefore }
}

function remittancePage(rows: unknown[], nextBefore: string | null = null) {
  return { remittances: rows, nextBefore }
}

function paymentPage(rows: unknown[], nextBefore: string | null = null) {
  return { payments: rows, nextBefore }
}

const findRoute = 'GET /api/membership/memberships/1'
const modifyRoute = 'PUT /api/membership/memberships/1'
const walletRoute = 'POST /api/money/money/member-money'
const accountRoute = 'GET /api/banking/banking/account/1'
const topUpsRoute = 'GET /api/money/money/top-ups/1?size=50'
const remittancesRoute = 'GET /api/remittance/remittance/1?size=50'
const paymentsRoute = 'GET /api/payment/payment/history/1?size=50'
const merchantRoute = 'GET /api/payment/merchants/1'
const admission = { businessNumber: '1234567891', representativeName: 'Kim Daepyo', admittedAt: '2026-12-28T01:02:03Z' }
const changeMerchantRoute = 'PUT /api/payment/merchants/1'
const merchantChangesRoute = 'GET /api/payment/merchants/1/changes'
const membershipChangesRoute = 'GET /api/membership/memberships/1/changes'
const accountChangesRoute = 'GET /api/banking/banking/account/1/changes'
const keyChangesRoute = 'GET /api/payment/merchants/1/api-key-changes'

const keysRoute = 'GET /api/payment/merchants/1/api-keys?size=50'
const revokeKeyRoute = 'DELETE /api/payment/merchants/1/api-keys/4'

const liveKey = { keyId: 4, prefix: 'jp_4a1b2c3d', scopes: ['CHECKOUT', 'READ'], createdAt: '2026-12-01T09:00:00.000Z', revokedAt: null }
const revokedKey = {
  keyId: 3,
  prefix: 'jp_9f8e7d6c',
  scopes: ['CHECKOUT', 'READ', 'REFUND'],
  createdAt: '2026-11-20T09:00:00.000Z',
  revokedAt: '2026-11-30T09:00:00.000Z',
}

function merchantWithKeys(role: 'OPERATOR' | 'VIEWER', keys: object[]) {
  return { ...signedInAs(role), [findRoute]: { body: { ...member, corp: true } }, [keysRoute]: { body: { keys, nextBefore: null } } }
}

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
  [topUpsRoute]: { body: topUpPage([{ requestId: 'top-up-1', amount: 10000, status: 'SUCCEEDED', requestedAt: '2026-11-24T09:00:00.000Z' }]) },
  [remittancesRoute]: {
    body: remittancePage([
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
    ]),
  },
  [paymentsRoute]: {
    body: paymentPage([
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
    ]),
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
    expect(form.getByText('Active')).toBeInTheDocument()
    expect(form.queryByLabelText('Active')).not.toBeInTheDocument()
    expect(form.getByLabelText('Corporate account')).not.toBeChecked()
  })

  test('shows a member who is not valid as inactive, with no way to change that', async () => {
    fakeRoutes({ ...signedInAs(), [findRoute]: { body: { ...member, valid: false } } })
    renderApp('/members/1')

    const form = await region('Profile')
    expect(form.getByText('Inactive')).toBeInTheDocument()
    expect(form.queryByRole('checkbox', { name: /active/i })).not.toBeInTheDocument()
  })

  test('saves changes without the valid flag, which no edit changes', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [findRoute]: { body: member },
      [modifyRoute]: { body: { ...member, email: 'gildong@example.com' } },
    })
    const user = renderApp('/members/1')

    const form = await region('Profile')
    const email = form.getByLabelText('Email')
    await user.clear(email)
    await user.type(email, 'gildong@example.com')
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

  test('pages the history older and newer from the list that ends first', async () => {
    const topUp = (requestId: string, requestedAt: string) => ({ requestId, amount: 1000, status: 'SUCCEEDED', requestedAt })
    const paid = {
      paymentId: 10,
      requestMembershipId: '1',
      franchiseId: '7',
      requestPrice: 12000,
      feeRateBasisPoints: 300,
      fee: 360,
      payout: 11640,
      paymentStatus: 'PAID',
      approvedAt: null,
    }
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: member },
      ...memberRoutes,
      [topUpsRoute]: { body: topUpPage([topUp('t-1', '2026-11-24T09:05:00.000Z'), topUp('t-3', '2026-11-24T09:03:00.000Z')], 'mark-3') },
      [`${topUpsRoute}&before=mark-3`]: { body: topUpPage([topUp('t-4', '2026-11-24T09:02:00.000Z')]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: {
        body: paymentPage([
          { ...paid, requestId: 'pay-2', requestedAt: '2026-11-24T09:04:00.000Z' },
          { ...paid, requestId: 'pay-5', requestedAt: '2026-11-24T09:01:00.000Z' },
        ]),
      },
    })
    renderApp('/members/1')
    const user = userEvent.setup()

    const history = await region('History')
    const requests = () => history.getAllByRole('row').slice(1).map((row) => within(row).getAllByRole('cell')[5]?.textContent)
    expect(await history.findByRole('link', { name: 'pay-2' })).toBeInTheDocument()
    expect(requests()).toEqual(['t-1', 'pay-2'])
    expect(history.getByRole('button', { name: 'Newer' })).toBeDisabled()
    await user.click(history.getByRole('button', { name: 'Older' }))
    expect(await history.findByRole('link', { name: 'pay-5' })).toBeInTheDocument()
    expect(requests()).toEqual(['t-3', 't-4', 'pay-5'])
    expect(history.getByRole('button', { name: 'Older' })).toBeDisabled()
    await user.click(history.getByRole('button', { name: 'Newer' }))
    expect(await history.findByRole('link', { name: 't-1' })).toBeInTheDocument()
    expect(requests()).toEqual(['t-1', 'pay-2'])
  })

  test('the history of another member opens on its newest page', async () => {
    const topUp = (requestId: string, requestedAt: string) => ({ requestId, amount: 1000, status: 'SUCCEEDED', requestedAt })
    const paid = {
      paymentId: 10,
      requestMembershipId: '1',
      franchiseId: '7',
      requestPrice: 12000,
      feeRateBasisPoints: 300,
      fee: 360,
      payout: 11640,
      paymentStatus: 'PAID',
      approvedAt: null,
    }
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: member },
      ...memberRoutes,
      [topUpsRoute]: { body: topUpPage([topUp('t-1', '2026-11-24T09:05:00.000Z'), topUp('t-3', '2026-11-24T09:03:00.000Z')], 'mark-3') },
      [`${topUpsRoute}&before=mark-3`]: { body: topUpPage([topUp('t-4', '2026-11-24T09:02:00.000Z')]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: { body: paymentPage([{ ...paid, requestId: 'pay-5', requestedAt: '2026-11-24T09:01:00.000Z' }]) },
      'GET /api/membership/memberships/7': { body: { ...member, membershipId: '7', name: 'Jay Coffee', corp: true } },
      'GET /api/money/money/top-ups/7?size=50': {
        body: topUpPage([topUp('s-1', '2026-11-24T08:05:00.000Z'), topUp('s-0', '2026-11-24T08:03:00.000Z')], 'mark-7'),
      },
      'GET /api/money/money/top-ups/7?size=50&before=mark-7': { body: topUpPage([topUp('s-2', '2026-11-24T08:01:00.000Z')]) },
      'GET /api/remittance/remittance/7?size=50': {
        body: remittancePage([remittance({ toMembershipId: '7', requestedAt: '2026-11-24T08:04:00.000Z' })]),
      },
      'GET /api/payment/payment/history/7?size=50': { body: paymentPage([]) },
    })
    renderApp('/members/7')
    const user = userEvent.setup()

    expect(await screen.findByRole('link', { name: 's-1' })).toBeInTheDocument()
    await user.click(await (await region('History')).findByRole('link', { name: '1' }))
    await user.click(await (await region('History')).findByRole('button', { name: 'Older' }))
    await user.click(await (await region('History')).findByRole('link', { name: '7' }))

    expect(await screen.findByRole('link', { name: 's-1' })).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: 's-2' })).not.toBeInTheDocument()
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

  test('a payment not confirmed yet says how far its confirmation got', async () => {
    const requested = (requestId: string, confirmation: string, sweepAttempts: number) => ({
      paymentId: sweepAttempts + 20,
      requestId,
      requestMembershipId: '1',
      franchiseId: '7',
      requestPrice: 12000,
      feeRateBasisPoints: 300,
      fee: 360,
      payout: 11640,
      paymentStatus: 'REQUESTED',
      confirmation,
      sweepAttempts,
      approvedAt: null,
      requestedAt: `2026-11-24T12:0${String(sweepAttempts)}:00.000Z`,
    })
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: member },
      ...memberRoutes,
      [paymentsRoute]: {
        body: paymentPage([requested('pay-in-review', 'IN_REVIEW', 5), requested('pay-retrying', 'RETRYING', 2), requested('pay-confirming', 'CONFIRMING', 0)]),
      },
    })
    renderApp('/members/1')

    const history = await region('History')
    const outcomeOf = async (requestId: string) => {
      const link = await history.findByRole('link', { name: requestId })
      return within(link.closest('tr') as HTMLElement)
    }
    expect((await outcomeOf('pay-in-review')).getByText('In review after 5 attempts')).toBeInTheDocument()
    expect((await outcomeOf('pay-retrying')).getByText('Retrying, 2 attempts')).toBeInTheDocument()
    expect((await outcomeOf('pay-confirming')).getByText('Confirming')).toBeInTheDocument()
  })

  test('a member without a wallet, a bank account or any history says so', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: member },
      [walletRoute]: { body: [] },
      [accountRoute]: { status: 404 },
      [topUpsRoute]: { body: topUpPage([]) },
      [remittancesRoute]: { body: remittancePage([]) },
      [paymentsRoute]: { body: paymentPage([]) },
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
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE', ...admission } },
      [changeMerchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 250, merchantStatus: 'SUSPENDED', ...admission } },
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

  test.each([
    ['is still decided', { state: 'WAITING' }, 'Waiting for the decision', null],
    ['was designated', { state: 'DESIGNATED' }, 'Designated', null],
    ['was refused', { state: 'REFUSED', reason: 'BANK_ACCOUNT_SUSPENDED' }, 'Refused', 'The bank has suspended the registered account.'],
    ['was refused for a reason a later version adds', { state: 'REFUSED', reason: 'SOMETHING_NEW' }, 'Refused', 'SOMETHING_NEW'],
    ['has a state a later version adds', { state: 'SOMETHING_ELSE' }, 'SOMETHING_ELSE', null],
    ['has no row', undefined, 'Not recorded', null],
  ])('the merchant card says when the first payout account %s', async (_, payoutAccount, state, reason) => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE', ...admission, payoutAccount } },
    })
    renderApp('/members/1')

    const card = await region('Merchant')
    const shown = (await card.findByText('First payout account')).nextElementSibling
    expect(shown).toHaveTextContent(reason === null ? state : `${state} ${reason}`)
    expect(card.queryByRole('note')).not.toBeInTheDocument()
  })

  test('the merchant card says that the bank takes no payout to an account, and that this is as old as the last run', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: {
        body: {
          merchantId: '1',
          feeRateBasisPoints: 300,
          merchantStatus: 'ACTIVE',
          ...admission,
          payoutAccount: { state: 'DESIGNATED' },
          newPayoutAccountNeeded: { accountId: '7', since: '2026-12-29T00:10:00Z' },
        },
      },
    })
    renderApp('/members/1')

    const note = await (await region('Merchant')).findByRole('note')
    expect(note).toHaveTextContent(/did not take the payouts sent to payout account #7/)
    expect(note).toHaveTextContent(formatDateTime('2026-12-29T00:10:00Z'))
    expect(note).toHaveTextContent(/last run of the batches.*may have changed its account since/)
  })

  test('an operator cannot save the merchant terms without a reason', async () => {
    const requests = fakeRoutes({
      ...signedInAs('OPERATOR'),
      [findRoute]: { body: { ...member, corp: true } },
      [merchantRoute]: { body: { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE', ...admission } },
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
          ...admission,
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
    expect(within(card.getByText('Business registration number').nextElementSibling as HTMLElement).getByText('123-45-67891')).toBeInTheDocument()
    expect(within(card.getByText('Representative').nextElementSibling as HTMLElement).getByText('Kim Daepyo')).toBeInTheDocument()
    expect(card.getByText('Admitted').nextElementSibling).toHaveTextContent(/2026/)
  })

  test('a corporate member that was not admitted is shown as such, without terms to change', async () => {
    const requests = fakeRoutes({ ...signedInAs('OPERATOR'), [findRoute]: { body: { ...member, corp: true } }, [merchantRoute]: { status: 404 } })
    renderApp('/members/1')

    const card = await region('Merchant')
    expect(await card.findByText(/Not admitted as a merchant.*applies in its merchant console/)).toBeInTheDocument()
    expect(card.queryByLabelText('Fee rate in basis points')).not.toBeInTheDocument()
    expect(card.queryByRole('button', { name: 'Save merchant' })).not.toBeInTheDocument()
    expect(requests.some((request) => request.method === 'PUT')).toBe(false)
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
    expect(form.getByLabelText('Corporate account')).toBeDisabled()
    expect(form.queryByRole('button', { name: 'Save changes' })).not.toBeInTheDocument()
  })

  test('lists the API keys of a merchant by prefix, with their scopes and the time each was created and revoked', async () => {
    fakeRoutes(merchantWithKeys('VIEWER', [revokedKey, liveKey]))
    renderApp('/members/1')

    const card = await region('API keys')
    const rows = (await card.findAllByRole('row')).slice(1).map((row) => within(row).getAllByRole('cell').map((cell) => cell.textContent))
    expect(rows).toEqual([
      ['jp_9f8e7d6c...', 'CHECKOUT, READ, REFUND', expect.stringContaining('Nov 20, 2026'), expect.stringContaining('Nov 30, 2026'), ''],
      ['jp_4a1b2c3d...', 'CHECKOUT, READ', expect.stringContaining('Dec 1, 2026'), 'Active', ''],
    ])
  })

  test('pages the API keys of a merchant newest first', async () => {
    fakeRoutes({
      ...merchantWithKeys('VIEWER', []),
      [keysRoute]: { body: { keys: [liveKey], nextBefore: 4 } },
      [`${keysRoute}&before=4`]: { body: { keys: [revokedKey], nextBefore: null } },
    })
    const user = userEvent.setup()
    renderApp('/members/1')

    const card = await region('API keys')
    expect(await card.findByRole('cell', { name: 'jp_4a1b2c3d...' })).toBeInTheDocument()
    await user.click(within(card.getByRole('navigation', { name: 'Pages of the API keys' })).getByRole('button', { name: 'Older' }))
    expect(await card.findByRole('cell', { name: 'jp_9f8e7d6c...' })).toBeInTheDocument()
    expect(card.queryByRole('cell', { name: 'jp_4a1b2c3d...' })).not.toBeInTheDocument()
  })

  test('an older page of the API keys left empty does not say that the merchant has no key', async () => {
    fakeRoutes({ ...merchantWithKeys('VIEWER', []), [`${keysRoute}&before=4`]: { body: { keys: [], nextBefore: null } } })
    renderApp('/members/1?keysTrail=4')

    const card = await region('API keys')
    expect(await card.findByText('No API key is left on this page. Newer pages may still hold some.')).toBeInTheDocument()
    expect(card.queryByText('No API key yet.')).not.toBeInTheDocument()
  })

  test('a viewer sees the API keys without a way to revoke one', async () => {
    fakeRoutes(merchantWithKeys('VIEWER', [liveKey]))
    renderApp('/members/1')

    const card = await region('API keys')
    await card.findByText('jp_4a1b2c3d...')
    expect(card.queryByRole('button')).not.toBeInTheDocument()
  })

  test('no staff role creates a key, because a key goes out only to the merchant', async () => {
    fakeRoutes(merchantWithKeys('OPERATOR', []))
    renderApp('/members/1')

    const card = await region('API keys')
    expect(await card.findByText('No API key yet.')).toBeInTheDocument()
    expect(card.queryByRole('button')).not.toBeInTheDocument()
  })

  test('an operator revokes a key only after confirming, with the reason the record keeps', async () => {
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
    const form = within(card.getByRole('form', { name: 'Revoke jp_4a1b2c3d...' }))
    await user.selectOptions(form.getByLabelText('Reason code'), 'OTHER')
    await user.type(form.getByLabelText('Reason'), 'The merchant reported the key as leaked')
    await user.type(form.getByLabelText('Reference'), 'CASE-7')
    routes[keysRoute] = { body: { keys: [revokedKey, { ...liveKey, revokedAt: '2026-12-06T09:30:00.000Z' }], nextBefore: null } }
    await user.click(form.getByRole('button', { name: 'Revoke the key' }))

    await waitFor(() => {
      expect(card.queryByRole('button', { name: /^Revoke/ })).not.toBeInTheDocument()
    })
    expect(revocations().map((request) => request.url)).toEqual(['/api/payment/merchants/1/api-keys/4'])
    expect(jsonBody(revocations()[0])).toEqual({
      reasonCode: 'OTHER',
      reason: 'The merchant reported the key as leaked',
      reference: 'CASE-7',
    })
    expect(card.queryByText('Active')).not.toBeInTheDocument()
  })

  test('a key that could not be revoked shows the server error and stays in the form', async () => {
    fakeRoutes({ ...merchantWithKeys('OPERATOR', [liveKey]), [revokeKeyRoute]: { status: 500 } })
    const user = renderApp('/members/1')

    const card = await region('API keys')
    await user.click(await card.findByRole('button', { name: 'Revoke jp_4a1b2c3d...' }))
    await user.type(card.getByLabelText('Reason'), 'Checked')
    await user.click(card.getByRole('button', { name: 'Revoke the key' }))

    expect(await card.findByRole('alert')).toHaveTextContent('HTTP 500')
    expect(card.getByRole('button', { name: 'Revoke the key' })).toBeEnabled()
  })

  test('a member that is not corporate has no API keys card', async () => {
    const requests = fakeRoutes({ ...signedInAs('OPERATOR'), [findRoute]: { body: member } })
    renderApp('/members/1')

    await region('Profile')
    expect(screen.queryByRole('region', { name: 'API keys' })).not.toBeInTheDocument()
    expect(requests.filter((request) => request.url.includes('api-keys'))).toEqual([])
  })
  test('each history of a member pages on its own from a cursor kept in the address', async () => {
    const recorded = { reference: null, staff: null, reasonCode: null, reason: null, service: null, changedBy: 'MEMBER', changedAt: '2026-11-24T09:00:00.000Z' }
    const profile = (changeId: number, valueAfter: string) => ({ ...recorded, changeId, field: 'ADDRESS', valueBefore: null, valueAfter })
    const account = (changeId: number, bankName: string) => ({
      ...recorded,
      changeId,
      accountBefore: null,
      accountAfter: { registeredBankAccountId: '5', bankName, bankAccountNumber: '****02-1', linkedStatusIsValid: true },
    })
    const key = (changeId: number, prefix: string) => ({ ...recorded, changeId, keyId: 8, prefix, action: 'ISSUED' })
    const received = fakeRoutes({
      ...signedInAs('VIEWER'),
      [findRoute]: { body: { ...member, corp: true } },
      [membershipChangesRoute]: { body: { changes: [profile(9, 'Seoul')], nextBefore: 9 } },
      [`${membershipChangesRoute}?before=9`]: { body: { changes: [profile(8, 'Busan')], nextBefore: null } },
      [accountChangesRoute]: { body: { changes: [account(7, 'Jay Bank')], nextBefore: 7 } },
      [`${accountChangesRoute}?before=7`]: { body: { changes: [account(6, 'Old Bank')], nextBefore: null } },
      [keyChangesRoute]: { body: { changes: [key(5, 'jp_new')], nextBefore: 5 } },
      [`${keyChangesRoute}?before=5`]: { body: { changes: [key(4, 'jp_old')], nextBefore: null } },
    })
    renderApp('/members/1')
    const user = userEvent.setup()
    const older = async (name: string) => {
      await user.click(within(await screen.findByRole('navigation', { name })).getByRole('button', { name: 'Older' }))
    }

    const card = await region('Change history')
    expect(await card.findByText('Seoul')).toBeInTheDocument()
    await older('Pages of the history of the profile')
    expect(await card.findByText('Busan')).toBeInTheDocument()
    expect(card.getByText('Jay Bank ****02-1')).toBeInTheDocument()
    await older('Pages of the history of the bank account')
    expect(await card.findByText('Old Bank ****02-1')).toBeInTheDocument()
    await older('Pages of the history of the API keys')
    expect(await card.findByText('jp_old (#8)')).toBeInTheDocument()
    expect(card.getByText('Busan')).toBeInTheDocument()
    expect(received.filter((request) => request.url.includes('/changes?before=') || request.url.includes('-changes?before='))).toHaveLength(3)
  })
})
