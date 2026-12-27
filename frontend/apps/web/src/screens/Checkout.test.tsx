import { fakeRoutes, heldReply, jsonBody, type ReceivedRequest } from '@jaypay/api/testing'
import { act, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, test, vi } from 'vitest'
import { leaveFor } from '../leave'
import { pendingKey, region, renderApp, signedInRoutes } from '../test/render'

const sessionId = `cs_${'0a'.repeat(16)}`
const page = `/checkout/${sessionId}`
const sessionRoute = `GET /api/payment/payment/checkout/${sessionId}`
const approveRoute = `POST /api/payment/payment/checkout/${sessionId}/approve`
const merchantRoute = 'GET /api/membership/memberships/7/name'
const balanceRoute = 'POST /api/money/money/member-money'
const shop = `https://shop.example.com/orders/17/done?lang=ko&sessionId=${sessionId}`

const session = {
  sessionId,
  merchantId: '7',
  orderId: 'order-17',
  orderName: 'Two bags of coffee beans',
  amount: 12000,
  returnUrl: 'https://shop.example.com/orders/17/done?lang=ko',
  status: 'OPEN',
  paymentId: null,
  createdAt: '2026-12-06T10:00:00.000Z',
  expiresAt: '2026-12-06T10:15:00.000Z',
}

const paymentPublicId = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'

const paid = { ...session, status: 'PAID', paymentId: 31, paymentPublicId }

function balance(amount: number) {
  return { body: [{ memberMoneyId: '1', membershipId: '1', balance: amount }] }
}

const checkoutRoutes = {
  ...signedInRoutes,
  [sessionRoute]: { body: session },
  [merchantRoute]: { body: { membershipId: '7', name: 'Jay Coffee', corp: true } },
  [balanceRoute]: balance(20000),
}

function approvals(requests: ReceivedRequest[]) {
  return requests.filter((request) => request.url.endsWith('/approve'))
}

function refusal(status: number, error: string, message: string) {
  return { status, body: { error, message } }
}

async function order() {
  const card = await region('Pay Jay Coffee')
  await card.findByText('₩20,000')
  return card
}

afterEach(() => {
  vi.useRealTimers()
})

describe('checkout', () => {
  test('shows the merchant, the order, the amount and the balance of the member', async () => {
    fakeRoutes(checkoutRoutes)
    renderApp(page, { signedIn: true })

    const card = await order()
    expect(card.getByText('Two bags of coffee beans')).toBeInTheDocument()
    expect(card.getByText('₩12,000')).toBeInTheDocument()
    expect(card.getByText('₩20,000')).toBeInTheDocument()
    expect(card.getByRole('button', { name: 'Pay ₩12,000' })).toBeEnabled()
    expect(card.getByRole('link', { name: 'Cancel and return to the shop' })).toHaveAttribute('href', shop)
  })

  test('a field of the session that the screen does not know changes nothing', async () => {
    fakeRoutes({ ...checkoutRoutes, [sessionRoute]: { body: { ...session, paymentStatus: null, later: { any: 'thing' } } } })

    renderApp(page, { signedIn: true })

    const card = await order()
    expect(card.getByText('Two bags of coffee beans')).toBeInTheDocument()
    expect(card.getByRole('button', { name: 'Pay ₩12,000' })).toBeEnabled()
  })

  test('a visitor who is not signed in comes back to the checkout after signing in, and nothing is called before', async () => {
    const requests = fakeRoutes(checkoutRoutes)
    const user = renderApp(page)

    await user.click(await screen.findByRole('button', { name: 'Sign in' }))

    await waitFor(() => {
      expect(leaveFor).toHaveBeenCalledOnce()
    })
    expect((JSON.parse(sessionStorage.getItem(pendingKey) ?? 'null') as { returnTo: string } | null)?.returnTo).toBe(page)
    expect(requests).toEqual([])
  })

  test('paying approves the session as the signed-in member, shows the receipt and a link back to the shop', async () => {
    const requests = fakeRoutes({ ...checkoutRoutes, [approveRoute]: { body: paid } })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    const receipt = await screen.findByRole('status')
    expect(receipt).toHaveTextContent('Payment approved')
    expect(within(receipt).getByText(paymentPublicId)).toHaveClass('public-id-whole')
    expect(receipt).not.toHaveTextContent('#31')
    expect(receipt).toHaveTextContent('₩12,000')
    expect(receipt).toHaveTextContent('Jay Coffee')
    expect(receipt).toHaveTextContent('Two bags of coffee beans')
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
    const [sent] = approvals(requests)
    expect(sent?.contentType).toBe('application/json')
    expect(jsonBody(sent)).toEqual({ membershipId: '1' })
  })

  test('the receipt sends the member back to the shop by itself after five seconds, with the session id', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'], shouldAdvanceTime: true })
    fakeRoutes({ ...checkoutRoutes, [approveRoute]: { body: paid } })
    const user = renderApp(page, { signedIn: true })
    const card = await order()
    vi.mocked(leaveFor).mockClear()

    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))
    await screen.findByRole('status')
    act(() => {
      vi.advanceTimersByTime(4900)
    })
    expect(leaveFor).not.toHaveBeenCalled()
    act(() => {
      vi.advanceTimersByTime(200)
    })

    expect(leaveFor).toHaveBeenCalledExactlyOnceWith(shop, 'push')
  })

  test('two clicks on the pay button send one approval', async () => {
    const held = heldReply()
    const requests = fakeRoutes({ ...checkoutRoutes, [approveRoute]: held.reply })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.dblClick(card.getByRole('button', { name: 'Pay ₩12,000' }))
    await waitFor(() => {
      expect(card.getByRole('button', { name: 'Pay ₩12,000' })).toBeDisabled()
    })
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))
    held.release({ body: paid })

    await screen.findByRole('status')
    expect(approvals(requests)).toHaveLength(1)
  })

  test('a balance below the amount keeps the pay button off and points to the wallet, so the session is not spent on a refusal', async () => {
    const requests = fakeRoutes({ ...checkoutRoutes, [balanceRoute]: balance(11999) })
    const user = renderApp(page, { signedIn: true })

    const card = await region('Pay Jay Coffee')
    expect(await card.findByText(/Your wallet holds less than ₩12,000/)).toBeInTheDocument()
    expect(card.getByRole('button', { name: 'Pay ₩12,000' })).toBeDisabled()
    expect(card.getByRole('link', { name: 'Add money to your wallet' })).toHaveAttribute('href', '/')
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))
    expect(approvals(requests)).toHaveLength(0)
  })

  test('a payment the wallet could not cover says why, ends the session and points to the shop and the wallet', async () => {
    fakeRoutes({ ...checkoutRoutes, [approveRoute]: { body: { ...session, status: 'FAILED', paymentId: 32 } } })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('The payment was declined: your wallet held less than ₩12,000.')
    expect(alert).toHaveTextContent('This checkout is over. Return to the shop and order again.')
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.getByRole('link', { name: 'Add money to your wallet' })).toHaveAttribute('href', '/')
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
    expect(leaveFor).not.toHaveBeenCalled()
  })

  test('a session that already failed says that it is over', async () => {
    fakeRoutes({ ...checkoutRoutes, [sessionRoute]: { body: { ...session, status: 'FAILED', paymentId: 32 } } })
    renderApp(page, { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('A payment of this order was declined. This checkout is over. Return to the shop and order again.')
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
  })

  test('an expired session says so and points back to the shop', async () => {
    fakeRoutes({ ...checkoutRoutes, [sessionRoute]: { body: { ...session, status: 'EXPIRED' } } })
    renderApp(page, { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('This checkout expired before it was paid. Return to the shop and order again.')
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
  })

  test('a session that expires while the member looks at it says so when the member pays', async () => {
    fakeRoutes({
      ...checkoutRoutes,
      [approveRoute]: refusal(409, 'SESSION_EXPIRED', 'The checkout session expired before it was approved. The merchant opens another one.'),
    })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('This checkout expired before it was paid. Return to the shop and order again.')
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
  })

  test('a session that is already paid shows that, offers the way back and neither pays nor leaves by itself', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'], shouldAdvanceTime: true })
    const requests = fakeRoutes({ ...checkoutRoutes, [sessionRoute]: { body: paid } })
    renderApp(page, { signedIn: true })

    expect(await screen.findByRole('status')).toHaveTextContent(`This order is already paid, as payment ${paymentPublicId}.`)
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
    vi.mocked(leaveFor).mockClear()
    act(() => {
      vi.advanceTimersByTime(60_000)
    })
    expect(leaveFor).not.toHaveBeenCalled()
    expect(approvals(requests)).toHaveLength(0)
  })

  test('a session nobody opened shows that it was not found', async () => {
    fakeRoutes({ ...checkoutRoutes, [sessionRoute]: refusal(404, 'SESSION_NOT_FOUND', 'No checkout session has this sessionId.') })
    renderApp(page, { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('This checkout was not found. Return to the shop and order again.')
    expect(screen.queryByRole('link', { name: /shop/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
  })

  test('an address that is not the id of a session is not found without asking the server', async () => {
    const requests = fakeRoutes(checkoutRoutes)
    renderApp('/checkout/cs_not-a-session', { signedIn: true })

    expect(await screen.findByRole('alert')).toHaveTextContent('This checkout was not found.')
    expect(requests.filter((request) => request.url.includes('/checkout/'))).toEqual([])
  })

  test('a member who linked no bank account is told to link one, and the checkout stays open', async () => {
    fakeRoutes({
      ...checkoutRoutes,
      [approveRoute]: refusal(
        400,
        'INVALID_PAYER',
        'The paying member does not exist or is not valid. A member is valid once it has registered a bank account.',
      ),
    })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    expect(await card.findByRole('alert')).toHaveTextContent(
      'Link a bank account first. You can pay once it is linked. Nothing left your wallet.',
    )
    expect(card.getByRole('link', { name: 'Link a bank account' })).toHaveAttribute('href', '/account')
    expect(card.getByRole('button', { name: 'Pay ₩12,000' })).toBeEnabled()
  })

  test('a merchant that is switched off takes no payment, and the screen says so', async () => {
    fakeRoutes({
      ...checkoutRoutes,
      [approveRoute]: refusal(400, 'MERCHANT_SUSPENDED', 'The merchant is switched off and takes no payments.'),
    })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    expect(await screen.findByRole('alert')).toHaveTextContent('Jay Coffee takes no payments right now. Nothing left your wallet.')
    expect(screen.getByRole('link', { name: 'Return to the shop' })).toHaveAttribute('href', shop)
    expect(screen.queryByRole('button', { name: /Pay/ })).not.toBeInTheDocument()
  })

  test('an approval that got no answer can be sent again, and the server takes the amount once by the session id', async () => {
    const requests = fakeRoutes({ ...checkoutRoutes, [approveRoute]: { status: 503 } })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))
    expect(await card.findByRole('alert')).toHaveTextContent('HTTP 503')
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    await waitFor(() => {
      expect(approvals(requests)).toHaveLength(2)
    })
  })

  test('a return address that is no web address gets no link and no visit', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'], shouldAdvanceTime: true })
    const address = 'javascript:alert(document.domain)'
    fakeRoutes({ ...checkoutRoutes, [sessionRoute]: { body: { ...session, returnUrl: address } }, [approveRoute]: { body: { ...paid, returnUrl: address } } })
    const user = renderApp(page, { signedIn: true })

    const card = await order()
    expect(card.queryByRole('link', { name: 'Cancel and return to the shop' })).not.toBeInTheDocument()
    vi.mocked(leaveFor).mockClear()
    await user.click(card.getByRole('button', { name: 'Pay ₩12,000' }))

    expect(await screen.findByRole('status')).toHaveTextContent('Payment approved')
    act(() => {
      vi.advanceTimersByTime(60_000)
    })
    expect(leaveFor).not.toHaveBeenCalled()
    expect(screen.queryByRole('link', { name: 'Return to the shop' })).not.toBeInTheDocument()
    expect(document.querySelector('a[href^="javascript"]')).toBeNull()
  })
})
