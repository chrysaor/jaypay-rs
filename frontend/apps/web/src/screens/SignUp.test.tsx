import { fakeRoutes, jsonBody } from '@jaypay/api/testing'
import { screen, waitFor } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { leaveFor } from '../leave'
import { member, pendingKey, renderApp } from '../test/render'

function generated() {
  return ['a', 'A', crypto.randomUUID()].join('!')
}

const password = generated()

async function fillSignUp(user: ReturnType<typeof renderApp>, typed = password) {
  await user.type(await screen.findByLabelText('Name'), 'Hong Gildong')
  await user.type(screen.getByLabelText('Email'), 'hong@example.com')
  await user.type(screen.getByLabelText('Password'), typed)
  await user.type(screen.getByLabelText('Address'), 'Seoul')
  await user.click(screen.getByRole('button', { name: 'Create account' }))
}

describe('sign up', () => {
  test('offers no corporate account, because the staff makes a member corporate', async () => {
    renderApp('/sign-up')

    await screen.findByLabelText('Name')

    expect(screen.queryByLabelText('Corporate account')).not.toBeInTheDocument()
  })

  test('creates the membership with a password, shows the membership ID and leads to the bank account after the sign-in', async () => {
    const requests = fakeRoutes({ 'POST /api/membership/memberships': { body: member } })
    const user = renderApp('/sign-up')

    await fillSignUp(user)

    expect(await screen.findByRole('status')).toHaveTextContent(
      'Your account is created. Your membership ID is 1. Sign in with hong@example.com and your password, then link a bank account. You can add, send, receive and pay money once it is linked.',
    )
    expect(requests.map((r) => `${r.method} ${r.url} ${String(r.contentType)}`)).toEqual([
      'POST /api/membership/memberships application/json',
    ])
    expect(jsonBody(requests[0])).toEqual({
      name: 'Hong Gildong',
      email: 'hong@example.com',
      address: 'Seoul',
      corp: false,
      password,
    })
    expect(requests[0]?.authorization).toBeUndefined()
    expect(JSON.stringify(sessionStorage) + JSON.stringify(localStorage)).not.toContain(password)

    await user.click(screen.getByRole('button', { name: 'Sign in' }))
    await waitFor(() => {
      expect(vi.mocked(leaveFor).mock.lastCall?.[0]).toMatch(/^\/realms\/customer\/protocol\/openid-connect\/auth\?/)
    })
    expect(JSON.parse(sessionStorage.getItem(pendingKey) ?? 'null')).toMatchObject({ returnTo: '/account' })
  })

  test('sends the password as typed, with the spaces at its ends', async () => {
    const requests = fakeRoutes({ 'POST /api/membership/memberships': { body: member } })
    const user = renderApp('/sign-up')

    const typed = [' ', password, ' '].join('')

    await fillSignUp(user, typed)

    await screen.findByRole('status')
    expect(jsonBody(requests[0])).toMatchObject({ password: typed })
  })

  test('the password field hides what is typed and names the rule', async () => {
    fakeRoutes({})
    renderApp('/sign-up')

    const field = await screen.findByLabelText('Password')
    expect(field).toHaveAttribute('type', 'password')
    expect(field).toHaveAttribute('autocomplete', 'new-password')
    expect(field).toHaveAccessibleDescription(
      'At least 12 characters, with an upper-case letter, a lower-case letter, a digit and a symbol.',
    )
  })

  test('a sign up the server refuses shows the reason the server gave', async () => {
    fakeRoutes({
      'POST /api/membership/memberships': {
        status: 409,
        body: { error: 'EMAIL_TAKEN', message: 'An account with this email address already exists.' },
      },
    })
    const user = renderApp('/sign-up')

    await fillSignUp(user)

    expect(await screen.findByRole('alert')).toHaveTextContent('An account with this email address already exists.')
    expect(screen.getByLabelText('Email')).toHaveValue('hong@example.com')
  })

  test('a rejected sign up shows the server error', async () => {
    fakeRoutes({ 'POST /api/membership/memberships': { status: 500 } })
    const user = renderApp('/sign-up')

    await fillSignUp(user)

    expect(await screen.findByRole('alert')).toHaveTextContent('HTTP 500')
  })

  test('the sign-in page links to sign up', async () => {
    fakeRoutes({})
    renderApp('/sign-in')

    expect(await screen.findByRole('link', { name: 'Create an account' })).toHaveAttribute('href', '/sign-up')
  })
})
