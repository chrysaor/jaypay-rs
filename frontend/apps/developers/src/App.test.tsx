import { cleanup, screen, within } from '@testing-library/react'
import { describe, expect, test } from 'vitest'
import { errors, merchantLimitPerMinute, sessionFields } from './reference'
import { renderApp } from './test/render'

const pages = [
  ['/', 'Take a payment'],
  ['/api-keys', 'API keys'],
  ['/checkout-sessions', 'Checkout sessions'],
  ['/webhooks', 'Webhooks'],
  ['/errors', 'Errors'],
  ['/sdk', 'The SDK'],
  ['/account', 'Your keys and payments'],
] as const

describe('the developer site', () => {
  test('opens every page from the navigation', async () => {
    const user = renderApp('/')

    for (const [, title] of pages) {
      await user.click(within(screen.getByRole('navigation', { name: 'Documentation' })).getByRole('link', { name: title }))

      expect(screen.getByRole('heading', { level: 1, name: title })).toBeInTheDocument()
    }
  })

  test.each(['/', '/errors'])('explains which gateway limits checkout requests on %s', (path) => {
    renderApp(path)

    const page = screen.getByRole('article')
    expect(page).toHaveTextContent(/Compose has no rate limit/i)
    expect(page).toHaveTextContent(/In Kubernetes, both checkout endpoints share/i)
    expect(page).toHaveTextContent(`${String(merchantLimitPerMinute)} requests per minute per client address`)
  })

  test('distinguishes the documentation and API addresses and the credential the merchant sends', () => {
    renderApp('/')

    const page = screen.getByRole('article')
    expect(page).toHaveTextContent('localhost:8099')
    expect(page).toHaveTextContent('localhost:8090/api/payment')
    expect(page).toHaveTextContent('app.<zone>/api/payment')
    expect(page).toHaveTextContent(/a customer token cannot replace the API key/i)
  })

  test.each(['/checkout-sessions', '/errors'])('names every field to keep on a checkout retry on %s', (path) => {
    renderApp(path)

    expect(screen.getByRole('article')).toHaveTextContent('same orderId, amount, orderName and returnUrl')
  })

  test('shows no key and no signing secret on any page', () => {
    for (const [path] of pages) {
      renderApp(path)

      expect(document.body.textContent).not.toMatch(/jp_[0-9a-f]{8}|whsec_[0-9a-f]{8}/)
      cleanup()
    }
  })

  test('sends the merchant to the console for keys, payments and webhooks, and holds no screen of its own for them', () => {
    renderApp('/account')

    for (const [name, path] of [
      ['Open API keys', '/merchant/api-keys'],
      ['Open payments', '/merchant/payments'],
      ['Open webhooks', '/merchant/webhooks'],
      ['Open refunds', '/merchant/refunds'],
      ['Open the statement', '/merchant/statement'],
    ] as const) {
      expect(screen.getByRole('link', { name })).toHaveAttribute('href', `http://localhost:8090${path}`)
    }
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument()
  })

  test('lists every field of a session and every error code', () => {
    renderApp('/checkout-sessions')
    for (const field of sessionFields) expect(screen.getAllByText(field.name, { selector: 'code' }).length).toBeGreaterThan(0)

    cleanup()
    renderApp('/errors')
    for (const error of errors) expect(screen.getByText(error.code, { selector: 'code' })).toBeInTheDocument()
  })

  test('shows the examples of the SDK that its own tests run', () => {
    renderApp('/sdk')

    expect(document.body.textContent).toContain("import { createSession, findSession, paidFor, type JayPay } from '@jaypay/checkout/server'")
    expect(document.body.textContent).toContain('export function takeWebhook(')
    expect(document.body.textContent).not.toContain("'../server'")
  })

  test('says that the result is read by the server and not from the return address', () => {
    renderApp('/')

    expect(screen.getByText(/Anyone can type the return address/)).toBeInTheDocument()
  })

  test('shows a page that says so for an address it does not know', () => {
    renderApp('/nothing-here')

    expect(screen.getByRole('heading', { level: 1, name: 'Page not found' })).toBeInTheDocument()
  })
})
