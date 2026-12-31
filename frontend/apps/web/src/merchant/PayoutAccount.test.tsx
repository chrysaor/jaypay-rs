import { fakeServer, jsonBody, type Reply } from '@jaypay/api/testing'
import { formatDateTime } from '@jaypay/ui/format'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { MemoryRouter, Outlet, Route, Routes } from 'react-router'
import { describe, expect, test } from 'vitest'
import { region } from '../test/render'
import { PayoutAccount } from './PayoutAccount'

const accountRoute = 'GET /api/banking/banking/payout-accounts/1'
const changeRoute = 'PUT /api/banking/banking/payout-accounts/1'
const merchantRoute = 'GET /api/payment/merchants/1'
const firstRoute = 'PUT /api/payment/merchants/1/payout-account'

const merchant = {
  merchantId: '1',
  feeRateBasisPoints: 300,
  merchantStatus: 'ACTIVE',
  businessNumber: '1234567891',
  representativeName: 'Kim Daepyo',
  admittedAt: '2026-12-28T01:02:03Z',
}

const account = {
  merchantId: '1',
  accountId: '7',
  revision: 3,
  bankCode: '004',
  bankName: 'KB Kookmin Bank',
  bankAccountNumber: '****3456',
  source: 'MERCHANT',
  designatedAt: '2026-12-28T01:02:03Z',
  eligibleAt: '2026-12-30T00:00:00Z',
}

const other = { ...account, accountId: '8', revision: 4, bankCode: '088', bankName: 'Shinhan Bank', bankAccountNumber: '****7654', eligibleAt: '2099-01-05T00:00:00Z' }
const meanwhile = { ...account, accountId: '9', revision: 5, bankCode: '020', bankName: 'Woori Bank', bankAccountNumber: '****5000' }

const noAccount = { status: 404, body: { error: 'PAYOUT_ACCOUNT_NOT_DESIGNATED', message: 'This merchant has no payout account.' } }
const switchedOff = (path = '/banking/payout-accounts/1') => ({
  status: 404,
  body: { timestamp: '2026-12-31T00:00:00.000Z', status: 404, error: 'Not Found', path },
})
const refusedFor = (reason?: string) => ({ body: { ...merchant, payoutAccount: { state: 'REFUSED', reason } } })
const refusal = (status: number, error: string, more: object = {}) => ({ status, body: { error, message: 'The words of the server.', ...more } })

type Served = Record<string, Reply | Promise<Reply>>

function open(routes: Served) {
  const requests = fakeServer((request) => routes[`${request.method} ${request.url}`] ?? { status: 500 })
  const user = userEvent.setup()
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <Routes>
          <Route element={<Outlet context={{ membershipId: '1' }} />}>
            <Route index element={<PayoutAccount />} />
          </Route>
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  )
  return { user, sent: () => requests.filter((request) => request.method === 'PUT').map((request) => jsonBody(request)) }
}

async function enter(user: ReturnType<typeof userEvent.setup>, title: string) {
  const form = await region(title)
  await user.selectOptions(form.getByLabelText('Bank'), 'Shinhan Bank')
  await user.type(form.getByLabelText('Account number'), '987-654')
  return form
}

const naming = 'Name your payout account'
const changing = 'Change the payout account'
const confirmation = /^I checked the payout account above/
const entered = { bankCode: '088', bankAccountNumber: '987-654' }

function noForm() {
  expect(screen.queryByLabelText('Account number')).not.toBeInTheDocument()
  expect(screen.queryByRole('button')).not.toBeInTheDocument()
}

describe('the payout account of a merchant', () => {
  test('shows the bank, the end of the number and when it was named, and no wait that is over', async () => {
    open({ [accountRoute]: { body: account }, [merchantRoute]: { body: merchant } })

    const now = await region('Payout account')
    expect(await now.findByText('KB Kookmin Bank')).toBeInTheDocument()
    expect(now.getByText('****3456')).toBeInTheDocument()
    expect(now.getByText(formatDateTime(account.designatedAt))).toBeInTheDocument()
    expect(now.queryByText(/Nothing is paid out/)).not.toBeInTheDocument()
  })

  test('says until when nothing is paid out to an account that still waits', async () => {
    open({ [accountRoute]: { body: other }, [merchantRoute]: { body: merchant } })

    const now = await region('Payout account')
    expect(await now.findByText(`Nothing is paid out to you until ${formatDateTime(other.eligibleAt)}.`)).toBeInTheDocument()
  })

  test.each([
    ['still waits for the decision', { state: 'WAITING' }, /is deciding your payout account/],
    ['has no decision to read', undefined, /not decided yet/],
    ['has a state a later version adds', { state: 'SOMETHING_NEW' }, /not decided yet/],
    ['was given an account that does not show yet', { state: 'DESIGNATED' }, /Reload this page/],
  ])('a merchant that %s reads so and gets no form', async (_, payoutAccount, words) => {
    open({ [accountRoute]: noAccount, [merchantRoute]: { body: { ...merchant, payoutAccount } } })

    expect(await (await region('Payout account')).findByText(words)).toBeInTheDocument()
    noForm()
  })

  test.each([accountRoute, merchantRoute])('offers no form when %s fails', async (failed) => {
    open({ [accountRoute]: noAccount, [merchantRoute]: refusedFor('NO_FUNDING_ACCOUNT'), [failed]: { status: 500 } })

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 500')
    noForm()
  })

  test('a 404 that does not say the merchant has no payout account is an error', async () => {
    open({ [accountRoute]: { status: 404 }, [merchantRoute]: refusedFor('NO_FUNDING_ACCOUNT') })

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 404')
    noForm()
  })

  test.each([
    ['has no decision', merchant],
    ['still waits for the decision', { ...merchant, payoutAccount: { state: 'WAITING' } }],
    ['was refused', { ...merchant, payoutAccount: { state: 'REFUSED', reason: 'NO_FUNDING_ACCOUNT' } }],
  ])('while banking-service keeps no payout accounts, a merchant that %s reads that they are not open, and no error', async (_, body) => {
    open({ [accountRoute]: switchedOff(), [merchantRoute]: { body } })

    expect(await (await region('Payout account')).findByText(/Payout accounts are not open yet/)).toBeInTheDocument()
    await waitFor(() => {
      expect(screen.queryByText('Loading...')).not.toBeInTheDocument()
    })
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    noForm()
  })

  test.each<[string, Reply]>([
    ['the site, because the gateway has no route', { status: 404, text: '<html><h1>404 Not Found</h1></html>' }],
    ['a service, about another path', switchedOff('/banking/something-else')],
    ['a service, with a code', refusal(404, 'SOMETHING_NEW')],
  ])('a 404 of %s, is an error and not that payout accounts are not open', async (_, reply) => {
    open({ [accountRoute]: reply, [merchantRoute]: { body: merchant } })

    expect(await screen.findByRole('alert')).toBeInTheDocument()
    expect(screen.queryByText(/not open yet/)).not.toBeInTheDocument()
    noForm()
  })

  test.each([
    ['BANK_ACCOUNT_HOLDER_MISMATCH', /someone other than your business/],
    ['BANK_ACCOUNT_SUSPENDED', /suspended/],
    ['BANK_ACCOUNT_UNKNOWN_TO_THE_BANK', /does not know/],
    ['BANK_NAME_NOT_LISTED', /could not tell which bank/],
    ['INVALID_BANK_ACCOUNT', /belongs to JayPay/],
    ['REGISTERED_ACCOUNT_NOT_FOUND', /could not be found/],
    ['NO_FUNDING_ACCOUNT', /no usable bank account/],
    ['SOMETHING_NEW', /could not be used for payouts/],
    [undefined, /could not be used for payouts/],
  ])('a merchant refused for %s reads why and is asked for its account', async (reason, words) => {
    open({ [accountRoute]: noAccount, [merchantRoute]: refusedFor(reason) })

    const form = await region(naming)
    expect(form.getByText(words)).toBeInTheDocument()
    expect(form.queryByText(/[A-Z]_[A-Z]/)).not.toBeInTheDocument()
    expect(form.getByText(/^Enter the account/)).toBeInTheDocument()
    expect(form.getByLabelText('Bank')).toBeRequired()
    expect(form.getByLabelText('Account number')).toBeRequired()
  })

  test('a refused merchant names its first account', async () => {
    const { user, sent } = open({ [accountRoute]: noAccount, [merchantRoute]: refusedFor('BANK_ACCOUNT_SUSPENDED'), [firstRoute]: { body: other } })

    const form = await enter(user, naming)
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await (await region('Payout account')).findByText('****7654')).toBeInTheDocument()
    expect((await region(changing)).getByLabelText('Account number')).toHaveValue('')
    expect(sent()).toEqual([entered])
  })

  test('a change says what it costs before it is sent, and names the revision on the screen', async () => {
    const { user, sent } = open({ [accountRoute]: { body: account }, [merchantRoute]: { body: merchant }, [changeRoute]: { body: other } })

    const form = await enter(user, changing)
    expect(form.getByText(/two banking days/)).toBeInTheDocument()
    await user.click(form.getByRole('button', { name: 'Change account' }))
    expect(sent()).toEqual([])
    await user.click(form.getByLabelText(confirmation))
    await user.click(form.getByRole('button', { name: 'Change account' }))

    expect(await (await region('Payout account')).findByText('****7654')).toBeInTheDocument()
    expect(sent()).toEqual([{ ...entered, expectedRevision: 3 }])
    expect((await region(changing)).getByLabelText('Account number')).toHaveValue('')
  })

  test('an account that changed meanwhile is shown, what was entered stays, and only the merchant sends it again', async () => {
    const routes: Served = {
      [accountRoute]: { body: account },
      [merchantRoute]: { body: merchant },
      [changeRoute]: refusal(409, 'PAYOUT_ACCOUNT_CHANGED', { payoutAccount: meanwhile }),
    }
    const { user, sent } = open(routes)

    const form = await enter(user, changing)
    await user.click(form.getByLabelText(confirmation))
    await user.click(form.getByRole('button', { name: 'Change account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/changed since this page read it/)
    expect((await region('Payout account')).getByText('****5000')).toBeInTheDocument()
    const again = await region(changing)
    expect(again.getByLabelText('Bank')).toHaveValue('088')
    expect(again.getByLabelText('Account number')).toHaveValue('987-654')
    expect(again.getByLabelText(confirmation)).not.toBeChecked()
    expect(sent()).toHaveLength(1)

    routes[changeRoute] = { body: { ...other, revision: 6 } }
    await user.click(again.getByLabelText(confirmation))
    await user.click(again.getByRole('button', { name: 'Change account' }))
    expect(await (await region('Payout account')).findByText('****7654')).toBeInTheDocument()
    expect(sent()).toEqual([
      { ...entered, expectedRevision: 3 },
      { ...entered, expectedRevision: 5 },
    ])
  })

  test.each([
    ['names the account that is kept', { payoutAccount: meanwhile }],
    ['names no account, so the page reads it', {}],
  ])('a first account sent when one exists shows that one and keeps what was entered: the answer %s', async (_, more) => {
    const routes: Served = {
      [accountRoute]: noAccount,
      [merchantRoute]: refusedFor('BANK_ACCOUNT_SUSPENDED'),
      [firstRoute]: refusal(409, 'PAYOUT_ACCOUNT_ALREADY_DESIGNATED', more),
    }
    const { user, sent } = open(routes)

    const form = await enter(user, naming)
    routes[accountRoute] = { body: meanwhile }
    routes[merchantRoute] = { body: { ...merchant, payoutAccount: { state: 'DESIGNATED' } } }
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/already have a payout account/)
    expect((await region('Payout account')).getByText('****5000')).toBeInTheDocument()
    const change = await region(changing)
    expect(change.getByLabelText('Bank')).toHaveValue('088')
    expect(change.getByLabelText('Account number')).toHaveValue('987-654')
    expect(sent()).toEqual([entered])
  })

  test('a first account sent while the registered one is being decided leaves the form and says why', async () => {
    const routes: Served = {
      [accountRoute]: noAccount,
      [merchantRoute]: refusedFor('BANK_ACCOUNT_SUSPENDED'),
      [firstRoute]: refusal(409, 'PAYOUT_ACCOUNT_BEING_DESIGNATED'),
    }
    const { user } = open(routes)

    const form = await enter(user, naming)
    routes[merchantRoute] = { body: { ...merchant, payoutAccount: { state: 'WAITING' } } }
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/still deciding/)
    await waitFor(noForm)
  })

  test.each<[string, Reply]>([
    ['banking-service did not answer', refusal(503, 'PAYOUT_ACCOUNT_NOT_ANSWERED')],
    ['the answer was lost', 'unreachable'],
    ['the server failed without a reason', { status: 500 }],
  ])('when %s, the merchant is told to send the same account again', async (_, reply) => {
    const routes: Served = { [accountRoute]: noAccount, [merchantRoute]: refusedFor('BANK_ACCOUNT_SUSPENDED'), [firstRoute]: reply }
    const { user, sent } = open(routes)

    const form = await enter(user, naming)
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/not known whether the account was saved. Send the same account again/)
    expect(form.getByLabelText('Account number')).toHaveValue('987-654')

    routes[firstRoute] = { body: other }
    await user.click(form.getByRole('button', { name: 'Save payout account' }))
    expect(await (await region('Payout account')).findByText('****7654')).toBeInTheDocument()
    expect(sent()).toEqual([entered, entered])
  })

  test.each([
    [403, 'PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT', /could not confirm that this request came from you/],
    [409, 'OLD_PAYOUT_SENDER_NOT_CLOSED', /does not take payout accounts yet/],
    [400, 'BANK_ACCOUNT_HOLDER_MISMATCH', /in the name of your business/],
    [400, 'BANK_ACCOUNT_SUSPENDED', /suspended/],
    [400, 'BANK_ACCOUNT_UNKNOWN_TO_THE_BANK', /Check the bank and the number/],
    [400, 'INVALID_BANK_ACCOUNT', /belongs to JayPay/],
    [400, 'INVALID_PAYOUT_ACCOUNT', /at least one digit/],
    [503, 'BANK_ACCOUNT_NOT_CONFIRMED', /could not check the account/],
    [503, 'BANK_HOLIDAYS_NOT_LISTED', /contact JayPay/],
    [400, 'SOMETHING_NEW', /The words of the server/],
  ])('a change answered %i %s says what to do and leaves the account and the entry', async (status, code, words) => {
    const { user } = open({ [accountRoute]: { body: account }, [merchantRoute]: { body: merchant }, [changeRoute]: refusal(status, code) })

    const form = await enter(user, changing)
    await user.click(form.getByLabelText(confirmation))
    await user.click(form.getByRole('button', { name: 'Change account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(words)
    expect((await region('Payout account')).getByText('****3456')).toBeInTheDocument()
    expect(form.getByLabelText('Account number')).toHaveValue('987-654')
  })

  test('a change sent after payout accounts were switched off says that nothing was saved', async () => {
    const { user } = open({ [accountRoute]: { body: account }, [merchantRoute]: { body: merchant }, [changeRoute]: switchedOff() })

    const form = await enter(user, changing)
    await user.click(form.getByLabelText(confirmation))
    await user.click(form.getByRole('button', { name: 'Change account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/does not take payout accounts yet, so nothing was saved/)
    expect(form.getByLabelText('Account number')).toHaveValue('987-654')
  })

  test('a first account the service cannot tell is from its merchant says that nothing was saved and whom to ask', async () => {
    const { user } = open({
      [accountRoute]: noAccount,
      [merchantRoute]: refusedFor('NO_FUNDING_ACCOUNT'),
      [firstRoute]: refusal(403, 'PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT'),
    })

    const form = await enter(user, naming)
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/could not confirm that this request came from you.*nothing was saved.*contact JayPay/)
  })

  test('a first account sent before payout accounts are open says to send it later', async () => {
    const { user } = open({ [accountRoute]: noAccount, [merchantRoute]: refusedFor('NO_FUNDING_ACCOUNT'), [firstRoute]: refusal(409, 'PAYOUT_ACCOUNTS_NOT_OPEN') })

    const form = await enter(user, naming)
    await user.click(form.getByRole('button', { name: 'Save payout account' }))

    expect(await screen.findByRole('alert')).toHaveTextContent(/does not take payout accounts yet/)
    expect(form.getByLabelText('Account number')).toHaveValue('987-654')
  })
  const needed = (accountId: string) => ({ body: { ...merchant, newPayoutAccountNeeded: { accountId, since: '2026-12-29T00:10:00Z' } } })
  const refusedByTheBank = /The bank did not take the payouts JayPay sent to this account/

  test('an account the bank takes no payout to says so, and that nothing is paid out until it is changed', async () => {
    open({ [accountRoute]: { body: account }, [merchantRoute]: needed('7') })

    const now = await region('Payout account')
    expect(await now.findByText(refusedByTheBank)).toHaveTextContent(/Nothing is paid out to you until you change to another account below/)
    expect((await region(changing)).getByLabelText('Account number')).toBeRequired()
  })

  test('a refusal that is about another account than the one shown says nothing', async () => {
    open({ [accountRoute]: { body: account }, [merchantRoute]: needed('6') })

    const now = await region('Payout account')
    expect(await now.findByText('****3456')).toBeInTheDocument()
    await screen.findByText(/top up from stays as it is/)
    expect(now.queryByText(refusedByTheBank)).not.toBeInTheDocument()
    expect(now.queryByText(/could not check/)).not.toBeInTheDocument()
  })

  test('the refusal is gone once the merchant changed to another account, without another read', async () => {
    const { user } = open({ [accountRoute]: { body: account }, [merchantRoute]: needed('7'), [changeRoute]: { body: other } })

    const form = await enter(user, changing)
    expect(await (await region('Payout account')).findByText(refusedByTheBank)).toBeInTheDocument()
    await user.click(form.getByLabelText(confirmation))
    await user.click(form.getByRole('button', { name: 'Change account' }))

    const now = await region('Payout account')
    expect(await now.findByText('****7654')).toBeInTheDocument()
    expect(now.queryByText(refusedByTheBank)).not.toBeInTheDocument()
  })

  test('when the refusals cannot be read, the account and the form stay and the page says that it does not know', async () => {
    open({ [accountRoute]: { body: account }, [merchantRoute]: { status: 500 } })

    const now = await region('Payout account')
    expect(await now.findByText('****3456')).toBeInTheDocument()
    expect(await now.findByText(/JayPay could not check whether the bank takes payouts to this account/)).toBeInTheDocument()
    expect(now.queryByText(refusedByTheBank)).not.toBeInTheDocument()
    expect((await region(changing)).getByLabelText('Account number')).toBeRequired()
  })

  test('while the refusals are still being read, the page says that it is loading and not that there is none', async () => {
    open({ [accountRoute]: { body: account }, [merchantRoute]: new Promise<Reply>(() => {}) })

    const now = await region('Payout account')
    expect(await now.findByText('****3456')).toBeInTheDocument()
    expect(screen.getByText('Loading...')).toBeInTheDocument()
    expect(now.queryByText(refusedByTheBank)).not.toBeInTheDocument()
  })
})
