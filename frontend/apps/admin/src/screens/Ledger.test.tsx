import { fakeRoutes, jsonBody, type ReceivedRequest } from '@jaypay/api/testing'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { renderApp, signedInAs } from '../test/render'

const holdsRoute = 'GET /api/money/ledger/open-holds'
const notPostedRoute = 'GET /api/money/ledger/entries-not-posted'
const reconciliationRoute = 'GET /api/money/ledger/reconciliation?freshness=strict'

const hold = {
  holdKey: 'payment:r-1',
  accountType: 'WALLET',
  accountOwner: '12',
  currency: 'KRW',
  authorized: 5000,
  captured: 0,
  released: 0,
  remaining: 5000,
  status: 'OPEN',
  counterLines: [],
  expiresAt: '2026-12-10T01:00:00.000Z',
  openedAt: '2026-12-10T00:45:00.000Z',
  openedBy: 'payment-service',
  pastItsTime: true,
}

function holds(count: number) {
  return Array.from({ length: count }, (_, index) => ({
    ...hold,
    holdKey: `payment:r-${String(index + 1)}`,
    pastItsTime: index === 0,
  }))
}

const entry = {
  defectId: 9,
  entryKey: 'payout:42',
  reason: 'NOT_BALANCED',
  metAt: 'POST /ledger/payout-batches/payouts',
  times: 3,
  firstAt: '2026-12-10T00:00:00.000Z',
  lastAt: '2026-12-10T02:00:00.000Z',
}

const clearing = { balance: 0, items: 0, oldestItemAgeSeconds: null }

const reconciliation = {
  difference: 0,
  unbalancedEntries: 0,
  directTopUpClearing: clearing,
  bankTransferClearing: { balance: 3000, items: 1, oldestItemAgeSeconds: 120 },
  mismatchedWalletCount: 0,
  mismatchedWallets: [],
  mismatchedReservedCount: 1,
  mismatchedReserved: [{ membershipId: '12', reserved: 9000, openHolds: 5000 }],
  mismatchedAccountBalanceCount: 1,
  mismatchedAccountBalances: [
    {
      accountType: 'MERCHANT_PAYABLES',
      accountOwner: '71',
      currency: 'KRW',
      booked: 1000,
      ledgerBalance: 1200,
      reserved: 0,
      openHolds: 0,
    },
  ],
}

const openItemsRoute = 'GET /api/money/ledger/open-items?account='
const openItem = {
  accountType: 'BANK_TRANSFER_CLEARING',
  accountOwner: 'r-5',
  currency: 'KRW',
  amount: -3000,
  openedAt: '2026-12-10T00:00:00.000Z',
  ageSeconds: 7200,
}

describe('the ledger', () => {
  test('a viewer sees the open holds, those past their time marked, in pages of 20, and no action', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [holdsRoute]: { body: { holds: holds(25), more: false } } })
    const user = renderApp('/ledger')

    const first = within(await screen.findByRole('row', { name: /payment:r-1 / }))
    expect(first.getByText('Past its time')).toBeInTheDocument()
    expect(first.getByText('₩5,000')).toBeInTheDocument()
    expect(first.getByText('of ₩5,000')).toBeInTheDocument()
    expect(within(screen.getByRole('row', { name: /payment:r-2 / })).getByText('Open')).toBeInTheDocument()
    expect(screen.getByText('Rows 1–20 of 25')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Release/ })).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Next' }))

    expect(await screen.findByText('Rows 21–25 of 25')).toBeInTheDocument()
    expect(screen.getByRole('row', { name: /payment:r-25/ })).toBeInTheDocument()
  })

  test('the filter of the holds goes into the address and starts again from the first page', async () => {
    const requests = fakeRoutes({
      ...signedInAs('VIEWER'),
      [`${holdsRoute}?accountType=WALLET&accountOwner=12`]: { body: { holds: holds(2), more: false } },
      [holdsRoute]: { body: { holds: holds(25), more: true } },
    })
    const user = renderApp('/ledger?page=2')

    expect(await screen.findByText(/More holds are open than the 200 listed/)).toBeInTheDocument()
    await user.selectOptions(screen.getByLabelText('Account'), 'WALLET')
    await user.type(screen.getByLabelText('Member or merchant ID'), '12')
    await user.click(screen.getByRole('button', { name: 'Filter' }))

    expect(await screen.findByRole('row', { name: /payment:r-2 / })).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages' })).not.toBeInTheDocument()
    expect(requests.at(-1)?.url).toBe('/api/money/ledger/open-holds?accountType=WALLET&accountOwner=12')
  })

  test('an operator releases a hold past its time with a reason and the evidence, and stays on the page', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [holdsRoute]: { body: { holds: holds(25), more: false } },
      'POST /api/money/ledger/open-holds/payment%3Ar-1/release': {
        body: { ...hold, status: 'RELEASED', released: 5000, remaining: 0 },
      },
    })
    const user = renderApp('/ledger?page=1')

    await user.click(await screen.findByRole('button', { name: 'Release payment:r-1' }))
    expect(screen.queryByRole('button', { name: 'Release payment:r-2' })).not.toBeInTheDocument()
    const release = screen.getByRole('button', { name: 'Release the hold' })
    expect(release).toBeDisabled()
    await user.type(screen.getByLabelText('Reason for payment:r-1'), 'The payment ended without a capture')
    await user.type(screen.getByLabelText('Evidence for payment:r-1'), 'TICKET-3')
    await user.click(release)

    expect(await screen.findByRole('status')).toHaveTextContent('The hold payment:r-1 is released')
    const sent = requests.find((request) => request.url.endsWith('/release'))
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The payment ended without a capture',
      reference: 'TICKET-3',
    })
    expect(screen.getByText('Rows 1–20 of 25')).toBeInTheDocument()
  })

  test('a release the wallet cannot cover leads to counting the wallet again with the same evidence', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [holdsRoute]: { body: { holds: holds(1), more: false } },
      'POST /api/money/ledger/open-holds/payment%3Ar-1/release': {
        status: 409,
        body: { error: 'RESERVED_LESS_THAN_THE_HOLD', message: 'The wallet reserves less than the hold sets aside.' },
      },
      'POST /api/money/ledger/wallets/reserved/recount': {
        body: { recountId: 1, membershipId: '12', reservedBefore: 1000, reservedAfter: 5000 },
      },
    })
    const user = renderApp('/ledger')

    await user.click(await screen.findByRole('button', { name: 'Release payment:r-1' }))
    await user.type(screen.getByLabelText('Reason for payment:r-1'), 'Stuck hold')
    await user.click(screen.getByRole('button', { name: 'Release the hold' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('The wallet reserves less than the hold sets aside.')
    await user.click(screen.getByRole('button', { name: 'Count wallet 12 again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Wallet 12 reserves ₩5,000, was ₩1,000')
    const sent = requests.find((request) => request.url.endsWith('/reserved/recount'))
    expect(jsonBody(sent)).toEqual({ membershipId: '12', reasonCode: 'SYSTEM_FAULT', reason: 'Stuck hold' })
  })

  test('the entries not posted say why, and an operator closes one with the evidence', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [notPostedRoute]: { body: { entries: [entry], more: false } },
      'POST /api/money/ledger/entries-not-posted/9/close': { body: { defectId: 9 } },
    })
    const user = renderApp('/ledger?view=not-posted')

    const row = within(await screen.findByRole('row', { name: /payout:42/ }))
    expect(row.getByText('The lines of the entry do not add up to 0')).toBeInTheDocument()
    expect(row.getByText('POST /ledger/payout-batches/payouts')).toBeInTheDocument()
    expect(row.getByText('3')).toBeInTheDocument()

    await user.click(row.getByRole('button', { name: 'Close payout:42' }))
    await user.type(screen.getByLabelText('Reason for payout:42'), 'Fixed in 0.19.1, payout settled again')
    await user.type(screen.getByLabelText('Evidence for payout:42'), 'PR-700')
    await user.click(screen.getByRole('button', { name: 'Close the entry' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The entry payout:42 is closed')
    const sent = requests.find((request) => request.url.endsWith('/close'))
    expect(jsonBody(sent)).toEqual({
      reasonCode: 'SYSTEM_FAULT',
      reason: 'Fixed in 0.19.1, payout settled again',
      reference: 'PR-700',
    })
  })

  test('the open items of the chosen account, oldest first', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [`${openItemsRoute}BANK_TRANSFER_CLEARING&size=50`]: { body: { openItems: [openItem], nextAfter: null, total: 1 } },
      [`${openItemsRoute}RECHARGE_SUSPENSE&size=50`]: { body: { openItems: [], nextAfter: null, total: 0 } },
    })
    const user = renderApp('/ledger?view=open-items')

    const row = within(await screen.findByRole('row', { name: /r-5/ }))
    expect(row.getByText('-₩3,000')).toBeInTheDocument()
    expect(row.getByText('2 h')).toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('Account'), 'RECHARGE_SUSPENSE')

    expect(await screen.findByText('No item of this account is open.')).toBeInTheDocument()
  })

  test('the open items page oldest first with a mark, say how many are open and start again for another account', async () => {
    fakeRoutes({
      ...signedInAs('VIEWER'),
      [`${openItemsRoute}BANK_TRANSFER_CLEARING&size=50`]: { body: { openItems: [openItem], nextAfter: 'mark-1', total: 2 } },
      [`${openItemsRoute}BANK_TRANSFER_CLEARING&size=50&after=mark-1`]: {
        body: { openItems: [{ ...openItem, accountOwner: 'r-6' }], nextAfter: null, total: 2 },
      },
      [`${openItemsRoute}RECHARGE_SUSPENSE&size=50`]: { body: { openItems: [], nextAfter: null, total: 0 } },
    })
    const user = renderApp('/ledger?view=open-items')

    expect(await screen.findByText('2 open items, the oldest first.')).toBeInTheDocument()
    await user.click(
      within(screen.getByRole('navigation', { name: 'Pages of the open items' })).getByRole('button', { name: 'Next' }),
    )
    expect(await screen.findByRole('row', { name: /r-6/ })).toBeInTheDocument()
    expect(screen.queryByRole('row', { name: /r-5/ })).not.toBeInTheDocument()

    await user.selectOptions(screen.getByLabelText('Account'), 'RECHARGE_SUSPENSE')

    expect(await screen.findByText('No item of this account is open.')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages of the open items' })).not.toBeInTheDocument()
  })

  test('the reconciliation shows the difference and lets an operator count a wallet or an account again', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      [reconciliationRoute]: { body: reconciliation },
      'POST /api/money/ledger/wallets/reserved/recount': {
        body: { recountId: 2, membershipId: '12', reservedBefore: 9000, reservedAfter: 5000 },
      },
      'POST /api/money/ledger/account-balances/recount': {
        body: { recountId: 3, accountOwner: '71', bookedAfter: 1200, reservedAfter: 0 },
      },
    })
    const user = renderApp('/ledger?view=reconciliation')

    expect(await screen.findByText('The ledger and the wallets agree.')).toBeInTheDocument()
    const reserved = within(screen.getByRole('row', { name: /^12 / }))
    expect(reserved.getByText('₩9,000')).toBeInTheDocument()
    await user.click(reserved.getByRole('button', { name: 'Count wallet 12 again' }))
    await user.type(screen.getByLabelText('Reason for wallet 12'), 'Reserved drifted')
    await user.click(screen.getByRole('button', { name: 'Count again' }))
    expect(await screen.findByRole('status')).toHaveTextContent('Wallet 12 reserves ₩5,000, was ₩9,000')

    const account = within(screen.getByRole('row', { name: /^71 / }))
    await user.click(account.getByRole('button', { name: 'Count account 71 again' }))
    await user.type(screen.getByLabelText('Reason for account 71'), 'Booked drifted')
    await user.click(screen.getByRole('button', { name: 'Count again' }))

    await screen.findByText(/Account 71 books ₩1,200/)
    const sent = requests.find((request) => request.url.endsWith('/account-balances/recount'))
    expect(jsonBody(sent)).toEqual({
      accountType: 'MERCHANT_PAYABLES',
      accountOwner: '71',
      currency: 'KRW',
      reasonCode: 'SYSTEM_FAULT',
      reason: 'Booked drifted',
    })
  })

  test('an operator records an adjustment of lines that add up to 0, with the incident, the reason and the evidence', async () => {
    const requests = fakeRoutes({
      ...signedInAs(),
      'POST /api/money/ledger/adjustment-requests': {
        status: 201,
        body: {
          adjustmentId: 4,
          amount: 3000,
          approvalId: 0,
          entryKey: 'adjustment:4',
          incident: 'INC-31',
          lines: [],
          proposedBy: 'operator',
        },
      },
    })
    const user = renderApp('/ledger?view=adjustment')

    await user.type(await screen.findByLabelText('Incident'), 'INC-31')
    expect(screen.queryAllByRole('option', { name: 'Merchant receivables' })).toHaveLength(0)
    expect(screen.queryAllByRole('option', { name: 'Merchant write-off expense' })).toHaveLength(0)
    await user.selectOptions(screen.getByLabelText('Account of line 1'), 'Merchant payables')
    await user.type(screen.getByLabelText('Owner of line 1'), '71')
    await user.type(screen.getByLabelText('Amount of line 1'), '3000')
    await user.selectOptions(screen.getByLabelText('Account of line 2'), 'Adjustments')
    expect(screen.getByLabelText('Owner of line 2')).toBeDisabled()
    await user.type(screen.getByLabelText('Amount of line 2'), '-2000')
    await user.type(screen.getByLabelText('Reason for the adjustment'), 'The fee of payout 9 was taken twice')
    await user.type(screen.getByLabelText('Evidence for the adjustment'), 'INC-31')

    expect(screen.getByText('The lines add up to ₩1,000 and must add up to 0.')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()

    await user.clear(screen.getByLabelText('Amount of line 2'))
    await user.type(screen.getByLabelText('Amount of line 2'), '-3000')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Adjustment 4 is recorded as the entry adjustment:4.')
    await user.type(screen.getByLabelText('Reason for the adjustment'), 'Again')
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()
    await user.click(screen.getByRole('button', { name: 'Start a new adjustment' }))
    expect(screen.getByLabelText('Incident')).toHaveValue('')
    expect(screen.getByLabelText('Amount of line 1')).toHaveValue('')
    expect(screen.queryByRole('status')).not.toBeInTheDocument()
    const sent = requests.find((request) => request.url.endsWith('/ledger/adjustment-requests'))
    const { requestId, ...body } = jsonBody(sent) as { requestId: string }
    expect(requestId).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/)
    expect(body).toEqual({
      incident: 'INC-31',
      lines: [
        { accountType: 'MERCHANT_PAYABLES', accountOwner: '71', amount: 3000 },
        { accountType: 'ADJUSTMENTS', accountOwner: '', amount: -3000 },
      ],
      reasonCode: 'SYSTEM_FAULT',
      reason: 'The fee of payout 9 was taken twice',
      reference: 'INC-31',
    })
  })

  test('an adjustment above the limit waits for a second person, and a third line can be added and taken away', async () => {
    fakeRoutes({
      ...signedInAs(),
      'POST /api/money/ledger/adjustment-requests': {
        status: 202,
        body: {
          approvalId: 12,
          action: 'LEDGER_ADJUSTMENT',
          subject: 'money:adjustment:x',
          amount: 5000000,
          needed: 'SECOND_PERSON',
          why: 'AMOUNT',
          requestedBy: 'operator',
          reasonCode: 'SYSTEM_FAULT',
          reason: 'r',
          reference: 'INC-32',
          status: 'WAITING',
          outcome: null,
          requestedAt: '2026-12-17T00:00:00.000Z',
          decisions: [],
        },
      },
    })
    const user = renderApp('/ledger?view=adjustment')

    await user.click(await screen.findByRole('button', { name: 'Add a line' }))
    expect(screen.getByLabelText('Amount of line 3')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Remove line 3' }))
    expect(screen.queryByLabelText('Amount of line 3')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Remove line 2' })).not.toBeInTheDocument()

    await user.type(screen.getByLabelText('Incident'), 'INC-32')
    await user.selectOptions(screen.getByLabelText('Account of line 1'), 'Bank')
    await user.type(screen.getByLabelText('Amount of line 1'), '5000000')
    await user.selectOptions(screen.getByLabelText('Account of line 2'), 'Adjustments')
    await user.type(screen.getByLabelText('Amount of line 2'), '-5000000')
    await user.type(screen.getByLabelText('Reason for the adjustment'), 'r')
    await user.type(screen.getByLabelText('Evidence for the adjustment'), 'INC-32')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByRole('status')).toHaveTextContent('The action waits for approval 12')
  })

  test('an amount the browser cannot hold exactly is not sent', async () => {
    fakeRoutes({ ...signedInAs() })
    const user = renderApp('/ledger?view=adjustment')

    await user.type(await screen.findByLabelText('Incident'), 'INC-33')
    await user.selectOptions(screen.getByLabelText('Account of line 1'), 'Bank')
    await user.type(screen.getByLabelText('Amount of line 1'), '9007199254740993')
    await user.type(screen.getByLabelText('Amount of line 2'), '-9007199254740992')
    await user.type(screen.getByLabelText('Reason for the adjustment'), 'r')
    await user.type(screen.getByLabelText('Evidence for the adjustment'), 'INC-33')

    expect(screen.getByText('Line 1 needs a whole amount other than 0, at most 9,007,199,254,740,991 either way.')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()
  })

  test('an adjustment whose answer was lost is sent again by the operator with the same request id, and recorded once', async () => {
    const answers = [{ status: 504, body: 'Gateway Timeout' }, recorded(5)]
    const requests = fakeRoutes({
      ...signedInAs(),
      get 'POST /api/money/ledger/adjustment-requests'() {
        return answers.shift()
      },
    })
    const user = await filledAdjustment('INC-34')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(
      await screen.findByText(
        'It is not known whether the adjustment of INC-34 was recorded. Send it again: the same request is recorded once, and its answer says what was recorded. If you leave this page, look for it under Approvals and in the ledger before you enter it again.',
      ),
    ).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()
    expect(screen.getByLabelText('Amount of line 2')).toBeDisabled()
    expect(adjustmentsSent(requests)).toHaveLength(1)

    await user.click(screen.getByRole('button', { name: 'Send again' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Adjustment 5 is recorded as the entry adjustment:req:5.')
    const [first, second] = adjustmentsSent(requests)
    expect(second?.body).toBe(first?.body)
    expect(screen.queryByRole('button', { name: 'Send again' })).not.toBeInTheDocument()
  })

  test('a copy sent again that answers 404 still leaves the outcome unknown', async () => {
    const answers = [{ status: 504, body: 'Gateway Timeout' }, { status: 404 }]
    const requests = fakeRoutes({
      ...signedInAs(),
      get 'POST /api/money/ledger/adjustment-requests'() {
        return answers.shift()
      },
    })
    const user = await filledAdjustment('INC-37')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))
    await user.click(await screen.findByRole('button', { name: 'Send again' }))

    await waitFor(() => {
      expect(adjustmentsSent(requests)).toHaveLength(2)
    })
    expect(await screen.findByRole('button', { name: 'Send again' })).toBeEnabled()
    expect(screen.getByText(/It is not known whether the adjustment of INC-37 was recorded/)).toBeInTheDocument()
    expect(screen.queryByText(/nothing was recorded/)).not.toBeInTheDocument()
    expect(screen.getByLabelText('Incident')).toBeDisabled()
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()
  })

  test('a refusal of a copy sent again is shown, and the operator may start a new adjustment after looking', async () => {
    const answers = [
      { status: 504, body: 'Gateway Timeout' },
      { status: 409, body: { error: 'MERCHANT_MONEY_HELD', message: 'An open hold sets this money aside.' } },
      recorded(9),
    ]
    const requests = fakeRoutes({
      ...signedInAs(),
      get 'POST /api/money/ledger/adjustment-requests'() {
        return answers.shift()
      },
    })
    const user = await filledAdjustment('INC-38')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))
    await user.click(await screen.findByRole('button', { name: 'Send again' }))

    expect(await screen.findByText('An open hold sets this money aside.')).toBeInTheDocument()
    expect(screen.getByText(/It is not known whether the adjustment of INC-38 was recorded/)).toBeInTheDocument()
    expect(screen.getByLabelText('Incident')).toBeDisabled()
    await user.click(
      screen.getByRole('button', { name: 'Start a new adjustment after looking under Approvals and in the ledger' }),
    )
    expect(screen.getByLabelText('Incident')).toBeEnabled()
    await fillAdjustment(user, 'INC-38')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Adjustment 9 is recorded')
    const [first, , third] = adjustmentsSent(requests).map((request) => jsonBody(request) as { requestId: string })
    expect(third?.requestId).not.toBe(first?.requestId)
  })

  test('an adjustment the service does not take yet records nothing and may be sent again', async () => {
    const answers = [{ status: 404 }, recorded(6)]
    const requests = fakeRoutes({
      ...signedInAs(),
      get 'POST /api/money/ledger/adjustment-requests'() {
        return answers.shift()
      },
    })
    const user = await filledAdjustment('INC-35')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(
      await screen.findByText(
        'The service is being updated and does not take adjustments yet, so nothing was recorded. Send it again in a few minutes.',
      ),
    ).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Adjustment 6 is recorded')
    const [first, second] = adjustmentsSent(requests)
    expect(second?.body).toBe(first?.body)
  })

  test('a request id that ended or was used for another adjustment is not sent again, and a new adjustment gets a new one', async () => {
    const answers = [
      {
        status: 409,
        body: { error: 'REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT', message: 'This requestId was sent with another adjustment.' },
      },
      recorded(7),
    ]
    const requests = fakeRoutes({
      ...signedInAs(),
      get 'POST /api/money/ledger/adjustment-requests'() {
        return answers.shift()
      },
    })
    const user = await filledAdjustment('INC-36')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByText('This requestId was sent with another adjustment.')).toBeInTheDocument()
    expect(
      screen.getByText(
        'This request is not sent again. Look for the adjustment under Approvals and in the ledger before you start a new one.',
      ),
    ).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Record the adjustment' })).toBeDisabled()
    expect(screen.queryByRole('button', { name: 'Send again' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Start a new adjustment' }))
    await fillAdjustment(user, 'INC-36')
    await user.click(screen.getByRole('button', { name: 'Record the adjustment' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Adjustment 7 is recorded')
    const [first, second] = adjustmentsSent(requests).map((request) => jsonBody(request) as { requestId: string })
    expect(second?.requestId).not.toBe(first?.requestId)
  })

  test('a viewer reads what an adjustment is and cannot record one', async () => {
    fakeRoutes({ ...signedInAs('VIEWER') })
    renderApp('/ledger?view=adjustment')

    expect(await screen.findByText('Only an operator or an admin records an adjustment.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Record the adjustment' })).not.toBeInTheDocument()
  })

  test('the menu leads to the ledger', async () => {
    fakeRoutes({ ...signedInAs('VIEWER'), [holdsRoute]: { body: { holds: [], more: false } } })
    const user = renderApp('/account')

    await user.click(await screen.findByRole('link', { name: 'Ledger' }))

    expect(await screen.findByText('No hold is open.')).toBeInTheDocument()
  })
})

function recorded(id: number) {
  return {
    status: 201,
    body: { adjustmentId: id, amount: 3000, approvalId: 0, entryKey: `adjustment:req:${String(id)}`, incident: 'INC', lines: [], proposedBy: 'operator' },
  }
}

function adjustmentsSent(requests: ReceivedRequest[]) {
  return requests.filter((request) => request.url.endsWith('/ledger/adjustment-requests'))
}

async function fillAdjustment(user: ReturnType<typeof renderApp>, incident: string) {
  await user.type(await screen.findByLabelText('Incident'), incident)
  await user.selectOptions(screen.getByLabelText('Account of line 1'), 'Bank')
  await user.type(screen.getByLabelText('Amount of line 1'), '3000')
  await user.type(screen.getByLabelText('Amount of line 2'), '-3000')
  await user.type(screen.getByLabelText('Reason for the adjustment'), 'r')
  await user.type(screen.getByLabelText('Evidence for the adjustment'), incident)
}

async function filledAdjustment(incident: string) {
  const user = renderApp('/ledger?view=adjustment')
  await fillAdjustment(user, incident)
  return user
}
