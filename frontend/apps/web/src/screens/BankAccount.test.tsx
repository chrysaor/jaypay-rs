import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { member, region, renderApp, signedInRoutes } from '../test/render'

const accountRoute = 'GET /api/banking/banking/account/1'
const registerRoute = 'POST /api/banking/banking/account/register'

const account = {
  registeredBankAccountId: '7',
  membershipId: '1',
  bankName: 'Kookmin Bank',
  bankAccountNumber: '123-456',
  linkedStatusIsValid: true,
  aggregateIdentifier: '',
  changeId: 31,
}

describe('bank account', () => {
  test('shows the linked bank account', async () => {
    fakeRoutes({ ...signedInRoutes, [accountRoute]: { body: account } })
    renderApp('/account', { signedIn: true })

    const linked = await region('Linked account')
    expect(await linked.findByText('Kookmin Bank')).toBeInTheDocument()
    expect(linked.getByText('123-456')).toBeInTheDocument()
    expect(linked.getByText('Linked')).toBeInTheDocument()
  })

  test('a member without an account links one', async () => {
    const routes = { ...signedInRoutes, [accountRoute]: { status: 404 }, [registerRoute]: { body: account } }
    const requests = fakeRoutes(routes)
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link a bank account')
    await user.type(form.getByLabelText('Bank name'), 'Kookmin Bank')
    await user.type(form.getByLabelText('Account number'), '123-456')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await (await region('Linked account')).findByText('123-456')).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'Link a bank account' })).not.toBeInTheDocument()
    expect(jsonBody(requests.find((r) => r.url.endsWith('/register')))).toEqual({
      membershipId: '1',
      bankName: 'Kookmin Bank',
      bankAccountNumber: '123-456',
      expectedChangeId: null,
    })
  })

  test('a member who linked no account yet is told to link one to start, until the account is linked', async () => {
    const membershipRoute = 'GET /api/membership/memberships/1'
    const routes: Record<string, { status?: number; body?: unknown }> = {
      ...signedInRoutes,
      [membershipRoute]: { body: { ...member, valid: false } },
      [accountRoute]: { status: 404 },
      [registerRoute]: { body: account },
    }
    fakeRoutes(routes)
    const user = renderApp('/account', { signedIn: true })
    const notice = 'Link a bank account to start. You can add, send, receive and pay money once it is linked.'

    expect(await screen.findByText(notice)).toBeInTheDocument()
    expect(screen.queryByRole('link', { name: 'Link a bank account' })).not.toBeInTheDocument()

    routes[membershipRoute] = { body: member }
    const form = await region('Link a bank account')
    await user.type(form.getByLabelText('Bank name'), 'Kookmin Bank')
    await user.type(form.getByLabelText('Account number'), '123-456')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    await (await region('Linked account')).findByText('123-456')
    await waitFor(() => {
      expect(screen.queryByText(notice)).not.toBeInTheDocument()
    })
  })

  test('a member with an account links another one in its place', async () => {
    const other = { ...account, registeredBankAccountId: '8', bankName: 'Shinhan Bank', bankAccountNumber: '987-654' }
    const requests = fakeRoutes({ ...signedInRoutes, [accountRoute]: { body: account }, [registerRoute]: { body: other } })
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link another account')
    expect(form.getByText('It replaces the account linked now. Money you add comes from the new one.')).toBeInTheDocument()
    await user.type(form.getByLabelText('Bank name'), 'Shinhan Bank')
    await user.type(form.getByLabelText('Account number'), '987-654')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    const linked = await region('Linked account')
    expect(await linked.findByText('987-654')).toBeInTheDocument()
    expect(linked.queryByText('123-456')).not.toBeInTheDocument()
    expect((await region('Link another account')).getByLabelText('Account number')).toHaveValue('')
    expect(jsonBody(requests.find((r) => r.url.endsWith('/register')))).toEqual({
      membershipId: '1',
      bankName: 'Shinhan Bank',
      bankAccountNumber: '987-654',
      expectedChangeId: 31,
    })
  })

  test('an account that changed since the page read it is shown, and the next link names that change', async () => {
    const meanwhile = { ...account, registeredBankAccountId: '9', bankName: 'Woori Bank', bankAccountNumber: '555-000', changeId: 32 }
    const changed = {
      error: 'BANK_ACCOUNT_CHANGED',
      message: 'The bank account of the member changed after this request read it, so nothing was registered. Read the account again.',
      changeId: 32,
      account: meanwhile,
    }
    const routes: Record<string, { status?: number; body?: unknown }> = {
      ...signedInRoutes,
      [accountRoute]: { body: account },
      [registerRoute]: { status: 409, body: changed },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link another account')
    await user.type(form.getByLabelText('Bank name'), 'Shinhan Bank')
    await user.type(form.getByLabelText('Account number'), '987-654')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await (await region('Linked account')).findByText('555-000')).toBeInTheDocument()
    expect(await screen.findByRole('alert')).toHaveTextContent(changed.message)
    routes[registerRoute] = { body: { ...account, registeredBankAccountId: '8', bankAccountNumber: '987-654', changeId: 33 } }
    const again = await region('Link another account')
    await user.type(again.getByLabelText('Bank name'), 'Shinhan Bank')
    await user.type(again.getByLabelText('Account number'), '987-654')
    await user.click(again.getByRole('button', { name: 'Link account' }))

    expect(await (await region('Linked account')).findByText('987-654')).toBeInTheDocument()
    expect(requests.filter((r) => r.url.endsWith('/register')).map((r) => jsonBody(r))).toEqual([
      { membershipId: '1', bankName: 'Shinhan Bank', bankAccountNumber: '987-654', expectedChangeId: 31 },
      { membershipId: '1', bankName: 'Shinhan Bank', bankAccountNumber: '987-654', expectedChangeId: 32 },
    ])
  })

  test('a member whose last account can no longer be used links one with the change the refusal names', async () => {
    const changed = {
      error: 'BANK_ACCOUNT_CHANGED',
      message: 'The bank account of the member changed after this request read it, so nothing was registered. Read the account again.',
      changeId: -60,
      account: null,
    }
    const routes: Record<string, { status?: number; body?: unknown }> = {
      ...signedInRoutes,
      [accountRoute]: { status: 404 },
      [registerRoute]: { status: 409, body: changed },
    }
    const requests = fakeRoutes(routes)
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link a bank account')
    await user.type(form.getByLabelText('Bank name'), 'Kookmin Bank')
    await user.type(form.getByLabelText('Account number'), '123-456')
    await user.click(form.getByRole('button', { name: 'Link account' }))
    expect(await form.findByRole('alert')).toHaveTextContent(changed.message)
    routes[registerRoute] = { body: account }
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await (await region('Linked account')).findByText('123-456')).toBeInTheDocument()
    expect(requests.filter((r) => r.url.endsWith('/register')).map((r) => jsonBody(r))).toEqual([
      { membershipId: '1', bankName: 'Kookmin Bank', bankAccountNumber: '123-456', expectedChangeId: null },
      { membershipId: '1', bankName: 'Kookmin Bank', bankAccountNumber: '123-456', expectedChangeId: -60 },
    ])
  })

  test('another account the bank refuses leaves the linked one as it is', async () => {
    const refused = { error: 'BANK_ACCOUNT_SUSPENDED', message: 'The bank has suspended this account, so nothing was registered.' }
    fakeRoutes({ ...signedInRoutes, [accountRoute]: { body: account }, [registerRoute]: { status: 400, body: refused } })
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link another account')
    await user.type(form.getByLabelText('Bank name'), 'Shinhan Bank')
    await user.type(form.getByLabelText('Account number'), '987-654')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await form.findByRole('alert')).toHaveTextContent(refused.message)
    expect((await region('Linked account')).getByText('123-456')).toBeInTheDocument()
  })

  test('a link the bank refuses shows why', async () => {
    const refused = {
      error: 'BANK_ACCOUNT_HOLDER_MISMATCH',
      message: 'The bank says that someone else holds this account, so nothing was registered.',
    }
    fakeRoutes({ ...signedInRoutes, [accountRoute]: { status: 404 }, [registerRoute]: { status: 400, body: refused } })
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link a bank account')
    await user.type(form.getByLabelText('Bank name'), 'Kookmin Bank')
    await user.type(form.getByLabelText('Account number'), '123-456')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await form.findByRole('alert')).toHaveTextContent(refused.message)
    expect(screen.queryByRole('region', { name: 'Linked account' })).not.toBeInTheDocument()
  })

  test('a rejected link shows the server error', async () => {
    fakeRoutes({ ...signedInRoutes, [accountRoute]: { status: 404 }, [registerRoute]: { status: 500 } })
    const user = renderApp('/account', { signedIn: true })

    const form = await region('Link a bank account')
    await user.type(form.getByLabelText('Bank name'), 'Kookmin Bank')
    await user.type(form.getByLabelText('Account number'), '123-456')
    await user.click(form.getByRole('button', { name: 'Link account' }))

    expect(await form.findByRole('alert')).toHaveTextContent('HTTP 500')
  })

  test('a failed lookup shows the error and still offers to link an account', async () => {
    fakeRoutes({ ...signedInRoutes, [accountRoute]: { status: 500 } })
    renderApp('/account', { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 500')
    expect(await region('Link a bank account')).toBeTruthy()
  })
})
