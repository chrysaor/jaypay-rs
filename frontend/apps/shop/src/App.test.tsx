import { redirectToCheckout } from '@jaypay/checkout'
import { screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { renderApp } from './test/render'
import { shopServer, type Reply } from './test/shopServer'

const sessionId = `cs_${'0123456789abcdef'.repeat(2)}`
const checkoutUrl = `https://jaypay.example/checkout/${sessionId}`

const products = [
  { productId: 'house-blend', name: 'House blend, 200 g', description: 'Whole beans, roasted on Tuesdays.', price: 14000 },
  { productId: 'paper-filters', name: 'Paper filters, 100 sheets', description: 'Fits a cone dripper for one or two cups.', price: 4500 },
  { productId: 'cone-dripper', name: 'Ceramic cone dripper', description: 'White glaze, with a handle.', price: 26000 },
]

function order(status: string, orderId = 'order-1') {
  return {
    orderId,
    orderName: 'House blend, 200 g and 1 more',
    amount: 32500,
    status,
    items: [
      { productId: 'house-blend', name: 'House blend, 200 g', unitPrice: 14000, quantity: 2 },
      { productId: 'paper-filters', name: 'Paper filters, 100 sheets', unitPrice: 4500, quantity: 1 },
    ],
    createdAt: '2026-12-06T01:00:00.000Z',
  }
}

const returned = `/orders/return?orderId=order-1&sessionId=${sessionId}`
const confirmRoute = 'POST /api/orders/order-1/confirm'

function went() {
  return vi.mocked(redirectToCheckout).mock.calls.map(([target]) => target)
}

describe('the shelf and the basket', () => {
  test('shows the products of the shop with their prices and an empty basket', async () => {
    shopServer({ 'GET /api/products': { body: products } })
    renderApp('/')

    expect(await screen.findByRole('heading', { name: 'House blend, 200 g' })).toBeInTheDocument()
    expect(screen.getByText('₩14,000')).toBeInTheDocument()
    expect(screen.getByText('₩26,000')).toBeInTheDocument()
    expect(screen.getByText('Your basket is empty.')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Pay with JayPay' })).toBeDisabled()
  })

  test('adds up the basket as products go in and out', async () => {
    shopServer({ 'GET /api/products': { body: products } })
    const user = renderApp('/')
    const basket = within(await screen.findByRole('region', { name: 'Basket' }))

    await user.click(screen.getByRole('button', { name: 'Add House blend, 200 g' }))
    await user.click(screen.getByRole('button', { name: 'Add House blend, 200 g' }))
    await user.click(screen.getByRole('button', { name: 'Add Paper filters, 100 sheets' }))

    expect(basket.getByLabelText('Quantity of House blend, 200 g')).toHaveTextContent('2')
    expect(basket.getByText('₩32,500')).toBeInTheDocument()

    await user.click(basket.getByRole('button', { name: 'One less Paper filters, 100 sheets' }))
    await user.click(basket.getByRole('button', { name: 'One more House blend, 200 g' }))

    expect(basket.queryByText('Paper filters, 100 sheets')).not.toBeInTheDocument()
    expect(basket.getByText('₩42,000', { selector: 'strong' })).toBeInTheDocument()
  })

  test('paying sends what is in the basket without a price and goes to the checkout the shop answers', async () => {
    const received = shopServer({
      'GET /api/products': { body: products },
      'POST /api/orders': { body: { order: order('PENDING'), checkoutUrl } },
    })
    const user = renderApp('/')

    await user.click(await screen.findByRole('button', { name: 'Add House blend, 200 g' }))
    await user.click(screen.getByRole('button', { name: 'Add House blend, 200 g' }))
    await user.click(screen.getByRole('button', { name: 'Add Paper filters, 100 sheets' }))
    await user.click(screen.getByRole('button', { name: 'Pay with JayPay' }))

    await waitFor(() => {
      expect(went()).toEqual([{ checkoutUrl }])
    })
    expect(received.at(-1)).toEqual({
      route: 'POST /api/orders',
      body: { items: [{ productId: 'house-blend', quantity: 2 }, { productId: 'paper-filters', quantity: 1 }] },
    })
  })

  test('stays in the shop and says why when the order is refused', async () => {
    shopServer({
      'GET /api/products': { body: products },
      'POST /api/orders': { status: 502, body: { error: 'CHECKOUT_NOT_OPENED', message: 'JayPay did not open a checkout for the order. Nothing was ordered, try again.' } },
    })
    const user = renderApp('/')

    await user.click(await screen.findByRole('button', { name: 'Add Ceramic cone dripper' }))
    await user.click(screen.getByRole('button', { name: 'Pay with JayPay' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('JayPay did not open a checkout for the order.')
    expect(went()).toEqual([])
    expect(screen.getByRole('button', { name: 'Pay with JayPay' })).toBeEnabled()
  })

  test('says so when a checkout address is not one a browser may be sent to', async () => {
    shopServer({
      'GET /api/products': { body: products },
      'POST /api/orders': { body: { order: order('PENDING'), checkoutUrl: 'javascript:alert(1)' } },
    })
    const user = renderApp('/')

    await user.click(await screen.findByRole('button', { name: 'Add Ceramic cone dripper' }))
    await user.click(screen.getByRole('button', { name: 'Pay with JayPay' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('The checkout address must be an https address')
  })

  test('says so when the shop cannot be reached', async () => {
    shopServer({ 'GET /api/products': 'unreachable' })
    renderApp('/')

    expect(await screen.findByRole('alert')).toHaveTextContent('Could not reach the shop.')
  })
})

describe('the return from JayPay', () => {
  test('asks the shop to confirm the order with the session id of the address and shows a paid order as complete', async () => {
    const received = shopServer({ [confirmRoute]: { body: order('PAID') } })
    renderApp(returned)

    expect(await screen.findByRole('heading', { name: 'Order complete' })).toBeInTheDocument()
    expect(screen.getByRole('status')).toHaveTextContent('JayPay confirmed the payment of order order-1.')
    expect(screen.getByText('₩32,500')).toBeInTheDocument()
    expect(received).toEqual([{ route: confirmRoute, body: { sessionId } }])
  })

  test.each([
    ['PENDING', 'The order is not paid', 'You came back before approving the payment.'],
    ['FAILED', 'The payment failed', 'JayPay could not take the payment.'],
    ['EXPIRED', 'The checkout expired', 'The payment was not approved in time.'],
  ])('shows a %s order as not complete and pays again with a new order', async (status, title, text) => {
    const next = `https://jaypay.example/checkout/cs_${'f'.repeat(32)}`
    const received = shopServer({
      [confirmRoute]: { body: order(status) },
      'POST /api/orders': { body: { order: order('PENDING', 'order-2'), checkoutUrl: next } },
    })
    const user = renderApp(returned)

    expect(await screen.findByRole('heading', { name: title })).toBeInTheDocument()
    expect(screen.getByText(text, { exact: false })).toBeInTheDocument()
    expect(screen.queryByText('Order complete')).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Pay again' }))

    await waitFor(() => {
      expect(went()).toEqual([{ checkoutUrl: next }])
    })
    expect(received.at(-1)).toEqual({
      route: 'POST /api/orders',
      body: { items: [{ productId: 'house-blend', quantity: 2 }, { productId: 'paper-filters', quantity: 1 }] },
    })
  })

  test('does not call an order complete because the address says so', async () => {
    const received = shopServer({ [confirmRoute]: { body: order('PENDING') } })
    renderApp(`${returned}&status=PAID&paid=true`)

    expect(await screen.findByRole('heading', { name: 'The order is not paid' })).toBeInTheDocument()
    expect(received).toEqual([{ route: confirmRoute, body: { sessionId } }])
  })

  test('shows that the order is not completed when the session is not the one of the order', async () => {
    shopServer({
      [confirmRoute]: { status: 409, body: { error: 'SESSION_MISMATCH', message: 'This is not the checkout session of the order. The order is not completed.' } },
    })
    renderApp(returned)

    expect(await screen.findByRole('heading', { name: 'The order is not completed' })).toBeInTheDocument()
    expect(screen.getByRole('alert')).toHaveTextContent('This is not the checkout session of the order.')
    expect(screen.queryByRole('button', { name: 'Ask again' })).not.toBeInTheDocument()
  })

  test('asks again when JayPay did not answer the shop', async () => {
    let reply: Reply = { status: 503, body: { error: 'PAYMENT_NOT_CONFIRMED', message: 'JayPay did not say whether the order is paid. Ask again.' } }
    shopServer({ [confirmRoute]: () => reply })
    const user = renderApp(returned)

    expect(await screen.findByRole('heading', { name: 'We do not know yet whether the order is paid' })).toBeInTheDocument()

    reply = { body: order('PAID') }
    await user.click(screen.getByRole('button', { name: 'Ask again' }))

    expect(await screen.findByRole('heading', { name: 'Order complete' })).toBeInTheDocument()
  })

  test.each([
    ['/orders/return'],
    ['/orders/return?orderId=order-1'],
    [`/orders/return?sessionId=${sessionId}`],
    ['/orders/return?orderId=order-1&sessionId=PAID'],
  ])('asks nothing for %s, which is no return from a checkout', (path) => {
    const received = shopServer({})
    renderApp(path)

    expect(screen.getByRole('heading', { name: 'Nothing to confirm' })).toBeInTheDocument()
    expect(received).toEqual([])
  })
})

describe('the orders', () => {
  test('lists what the shop remembers with the status of each order', async () => {
    shopServer({ 'GET /api/orders': { body: [order('PAID', 'order-2'), order('PENDING', 'order-1')] } })
    renderApp('/orders')

    const rows = within(await screen.findByRole('table')).getAllByRole('row')
    expect(rows).toHaveLength(3)
    expect(rows[1]).toHaveTextContent('order-2')
    expect(rows[1]).toHaveTextContent('₩32,500')
    expect(rows[1]).toHaveTextContent('Paid')
    expect(rows[1]).toHaveTextContent(/Dec 6, 2026, 1:00\sAM UTC/)
    expect(rows[2]).toHaveTextContent('order-1')
    expect(rows[2]).toHaveTextContent('Not paid')
  })

  test('says so when there are none', async () => {
    shopServer({ 'GET /api/orders': { body: [] } })
    renderApp('/orders')

    expect(await screen.findByText('No orders yet.')).toBeInTheDocument()
  })
})

test('an unknown address leads back to the shop', () => {
  shopServer({})
  renderApp('/nowhere')

  expect(screen.getByRole('heading', { name: 'Page not found' })).toBeInTheDocument()
  expect(screen.getByRole('link', { name: 'Back to the shop' })).toHaveAttribute('href', '/')
})
