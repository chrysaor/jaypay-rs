import { fakeServer, jsonBody, type ReceivedRequest, type Reply } from '@jaypay/api/testing'
import { cleanup, screen, waitFor, within } from '@testing-library/react'
import { describe, expect, test, vi } from 'vitest'
import { member, region, renderApp, signedInRoutes } from '../test/render'

const merchant = { merchantId: '1', feeRateBasisPoints: 300, merchantStatus: 'ACTIVE' }

function figures(overrides: object = {}) {
  return {
    count: 3,
    sales: 37000,
    refunds: 3000,
    fees: 1020,
    grossFees: 1110,
    paidOut: 29100,
    notPaidOut: 4790,
    receivable: 0,
    payments: 5,
    failed: 1,
    waitingForPayout: 1,
    timedPayouts: 2,
    secondsToPayout: 7200,
    ...overrides,
  }
}

const statistics = {
  merchantId: '1',
  unit: 'DAY',
  timeZone: 'UTC',
  buckets: [
    { start: '2026-11-01T00:00:00Z', ...figures({ count: 2, sales: 30000, fees: 900, paidOut: 29100, payments: 2, failed: 0, waitingForPayout: 0 }) },
    { start: '2026-11-03T00:00:00Z', ...figures({ count: 1, sales: 7000, fees: 120, paidOut: 0, payments: 3, failed: 1, waitingForPayout: 1 }) },
  ],
  total: figures(),
}

const statement = {
  merchantId: '1',
  from: '2026-11-01T00:00:00Z',
  to: '2026-12-01T00:00:00Z',
  lines: [
    { kind: 'SALE', paymentId: 1, refundId: null, at: '2026-11-02T01:00:00Z', amount: 10000, fee: 300, feeBack: null, net: 9700, orderId: 'order-290' },
    { kind: 'REFUND', paymentId: 1, refundId: 4, at: '2026-11-03T01:00:00Z', amount: 1000, fee: null, feeBack: 30, net: -970, orderId: 'order-290' },
  ],
  sales: 10000,
  fees: 300,
  refunds: 1000,
  feesBack: 30,
  net: 8730,
}

type Routes = Record<string, Reply>

const PAYMENT = 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'
const PAYOUT = 'po_019b2f6c7d8e7a1b9c3d4e5f0a0b0c0d'
const REFUND = 'rfd_019b2f6c7d8e7a1b9c3d4e5f11223344'

function refundOf(refundId: number, paymentId: number, publicId: string | null, paymentPublicId: string | null) {
  return {
    refundId,
    publicId,
    paymentId,
    paymentPublicId,
    orderId: null,
    amount: 1000,
    reason: 'DUPLICATE',
    memo: null,
    requesterKind: 'MEMBER',
    refundStatus: 'SUCCEEDED',
    refusalReason: null,
    approvalReason: null,
    requestedAt: '2026-11-04T00:00:00Z',
    concludedAt: '2026-11-04T00:00:01Z',
  }
}

function serve(routes: Routes | (() => Routes), corp = true) {
  return fakeServer((request: ReceivedRequest) => {
    const all: Routes = {
      ...signedInRoutes,
      'GET /api/membership/memberships/1': { body: { ...member, corp } },
      'GET /api/payment/merchants/1': { body: merchant },
      'GET /api/payment/merchants/1/payments/summary': { body: { merchantId: '1', ...figures() } },
      'GET /api/payment/merchants/1/statistics': { body: statistics },
      'GET /api/payment/merchants/1/reconciliation': { body: { status: 'RECONCILED', checkedAt: '2026-11-04T00:00:00Z', since: null } },
      ...(typeof routes === 'function' ? routes() : routes),
    }
    return all[`${request.method} ${request.url}`] ?? all[`${request.method} ${request.url.split('?')[0] ?? ''}`] ?? { status: 404 }
  })
}

function headersOf(url: string) {
  return vi
    .mocked(fetch)
    .mock.calls.filter(([called]) => (called as string).startsWith(url))
    .map(([, init]) => new Headers((init as RequestInit).headers))
}

describe('the merchant console', () => {
  test('opens from the menu of a corporate member', async () => {
    serve({})
    const user = renderApp('/', { signedIn: true })
    await user.click(await screen.findByRole('link', { name: 'Merchant' }))
    expect(await screen.findByRole('heading', { name: 'Merchant console' })).toBeInTheDocument()
  })

  test('opens in a console shell with its menu on the left and a way back to the wallet', async () => {
    serve({ 'GET /api/payment/merchants/1/statement': { body: statement } })
    const user = renderApp('/merchant', { signedIn: true })
    const menu = await screen.findByRole('navigation', { name: 'Merchant menu' })
    expect(within(menu).getAllByRole('link').map((link) => link.textContent)).toEqual([
      'Overview',
      'Payments and payouts',
      'Statement',
      'Refunds',
      'Webhooks',
      'API keys',
    ])
    expect(menu.closest('aside')).not.toBeNull()
    expect(screen.queryByRole('navigation', { name: 'Main menu' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Sign out' })).toBeInTheDocument()
    await user.click(within(menu).getByRole('link', { name: 'Statement' }))
    expect(await region('Statement')).toBeTruthy()
    await user.click(screen.getByRole('link', { name: 'Back to wallet' }))
    expect(await screen.findByRole('heading', { name: 'Wallet' })).toBeInTheDocument()
    expect(screen.getByRole('navigation', { name: 'Main menu' })).toBeInTheDocument()
  })

  test('tells a member that is not a merchant so', async () => {
    serve({ 'GET /api/payment/merchants/1': { status: 404, body: { error: 'MERCHANT_NOT_FOUND', message: 'No merchant.' } } }, false)
    renderApp('/merchant', { signedIn: true })
    expect(await region('Not a merchant')).toBeTruthy()
    expect(screen.queryByRole('navigation', { name: 'Merchant menu' })).not.toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'Back to wallet' })).toBeInTheDocument()
  })

  test('shows the summary against the period before, and the statistics as a chart and as a table with the same numbers', async () => {
    const requests = serve({})
    renderApp('/merchant', { signedIn: true })
    const summary = await region('Summary')
    const sales = await summary.findByRole('row', { name: /^Sales/ })
    expect(within(sales).getAllByRole('cell').map((cell) => cell.textContent)).toEqual(['₩37,000', '₩37,000', '+0.0%'])
    expect(summary.getByRole('row', { name: /Failed payments/ })).toHaveTextContent('20.0%')
    expect(summary.getByRole('row', { name: /Average time/ })).toHaveTextContent('1.0 h')
    const stats = await region('Statistics')
    expect(await stats.findByRole('img', { name: /Sales by day/ })).toBeInTheDocument()
    const table = stats.getByRole('table', { name: 'Statistics by day' })
    const rows = within(table).getAllByRole('row')
    expect(rows).toHaveLength(4)
    expect(rows[3]).toHaveTextContent('Total₩37,0003')
    expect(stats.getByRole('img', { name: /Sales by day/ }).querySelectorAll('rect')).toHaveLength(2)
    expect((await region('Reconciliation')).getByText(/agree/)).toBeInTheDocument()
    const asked = requests.filter((request) => request.url.includes('/summary')).map((request) => new URL(request.url, 'http://x').searchParams)
    expect(asked).toHaveLength(2)
    expect(asked[1]?.get('to')).toBe(asked[0]?.get('from'))
    expect(requests.find((request) => request.url.includes('/statistics'))?.url).toMatch(/unit=DAY&timeZone=UTC/)
  })

  test('downloads a statement whose lines add up, and refuses one that does not', async () => {
    const created: Blob[] = []
    vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: (blob: Blob) => (created.push(blob), 'blob:statement'), revokeObjectURL: () => undefined }))
    let answer: object = statement
    serve(() => ({ 'GET /api/payment/merchants/1/statement': { body: answer } }))
    const user = renderApp('/merchant/statement', { signedIn: true })
    const card = await region('Statement')
    await user.click(card.getByRole('button', { name: 'Download CSV' }))
    await waitFor(() => { expect(created).toHaveLength(1); })
    const csv = await created[0]?.text()
    expect(csv).toContain('SALE,1,,2026-11-02T01:00:00Z,10000,300,,9700,order-290')
    expect(csv).toContain('REFUND,1,4,2026-11-03T01:00:00Z,1000,,30,-970,order-290')
    expect(csv).toContain('net,8730')
    expect(card.getByLabelText('Downloaded statement')).toHaveTextContent('Lines2')
    answer = { ...statement, net: 9999 }
    await user.click(card.getByRole('button', { name: 'Download CSV' }))
    expect(await card.findByRole('alert')).toHaveTextContent('does not add up')
    expect(created).toHaveLength(1)
  })

  test('finds a payment by the order id of the shop and names a payment that has none', async () => {
    const received = (orderId: string | null, paymentId: number) => ({
      paymentId,
      orderId,
      amount: 3000,
      fee: 75,
      payout: 2925,
      paymentStatus: 'PAID',
      unpaidReason: null,
      requestedAt: '2026-11-02T01:00:00Z',
      refundedAmount: 0,
      refundableAmount: 3000,
    })
    const requests = fakeServer((request: ReceivedRequest) => {
      const [path, search] = request.url.split('?')
      if (request.method === 'GET' && path === '/api/payment/merchants/1/payments') {
        const asked = new URLSearchParams(search).get('orderId')
        const all = [received(null, 8), received('order-290', 7)]
        return { body: { payments: asked === null ? all : all.filter((payment) => payment.orderId === asked), nextBefore: null } }
      }
      const others: Routes = {
        ...signedInRoutes,
        'GET /api/membership/memberships/1': { body: { ...member, corp: true } },
        'GET /api/payment/merchants/1': { body: merchant },
        'GET /api/payment/merchants/1/payouts': { body: { payouts: [], nextBefore: null } },
      }
      return others[`${request.method} ${path ?? ''}`] ?? { status: 404 }
    })
    const user = renderApp('/merchant/payments', { signedIn: true })
    const card = await region('Payments')
    const orders = () =>
      card
        .getAllByRole('row')
        .slice(1)
        .map((row) => within(row).getAllByRole('cell')[0]?.textContent)
    await waitFor(() => { expect(orders()).toEqual(['No order id', 'order-290']) })
    await user.type(card.getByLabelText('Order id'), 'order-290')
    await user.click(card.getByRole('button', { name: 'Find' }))
    await waitFor(() => { expect(orders()).toEqual(['order-290']) })
    expect(requests.filter((request) => request.url.includes('/payments?')).at(-1)?.url).toContain('orderId=order-290')
    await user.clear(card.getByLabelText('Order id'))
    await user.click(card.getByRole('button', { name: 'Find' }))
    await waitFor(() => { expect(orders()).toEqual(['No order id', 'order-290']) })
  })

  test('shows a returned payout separately from the settled payment status', async () => {
    const settled = {
      amount: 3000,
      fee: 75,
      payout: 2925,
      paymentStatus: 'SETTLED',
      unpaidReason: null,
      requestedAt: '2026-11-02T01:00:00Z',
      refundedAmount: 0,
      refundableAmount: 3000,
    }
    const payments = [
      { ...settled, paymentId: 9, orderId: 'order-9', payoutReturned: true },
      { ...settled, paymentId: 8, orderId: 'order-8', payoutReturned: false },
      { ...settled, paymentId: 7, orderId: 'order-7' },
    ]
    serve({
      'GET /api/payment/merchants/1/payments': { body: { payments, nextBefore: null } },
      'GET /api/payment/merchants/1/payouts': { body: { payouts: [], nextBefore: null } },
    })
    renderApp('/merchant/payments', { signedIn: true })
    const card = await region('Payments')
    const returned = within(await card.findByRole('row', { name: /order-9/ }))
    expect(returned.getByRole('cell', { name: 'SETTLED' })).toBeInTheDocument()
    expect(returned.getByRole('cell', { name: 'Payout returned' })).toBeInTheDocument()
    expect(card.getAllByRole('cell', { name: 'Payout returned' })).toHaveLength(1)
    expect(card.getAllByRole('cell', { name: 'SETTLED' })).toHaveLength(3)
  })

  test('shows the public id of each payment and payout, and the internal id of a row made before public ids', async () => {
    const payment = (paymentId: number, publicId: string | null) => ({
      paymentId,
      publicId,
      orderId: null,
      amount: 3000,
      fee: 75,
      payout: 2925,
      paymentStatus: 'PAID',
      unpaidReason: null,
      requestedAt: '2026-11-02T01:00:00Z',
      refundedAmount: 0,
      refundableAmount: 3000,
    })
    serve({
      'GET /api/payment/merchants/1/payments': { body: { payments: [payment(8, PAYMENT), payment(7, null)], nextBefore: null } },
      'GET /api/payment/merchants/1/payouts': {
        body: {
          payouts: [
            {
              payoutId: 3,
              publicId: PAYOUT,
              amount: 2925,
              bankName: 'jaybank',
              bankAccountNumber: '100-1',
              payoutStatus: 'PAID',
              notPaidReason: null,
              refusalCode: null,
              requestedAt: '2026-11-03T01:00:00Z',
              answeredAt: '2026-11-03T01:00:01Z',
              payments: [{ paymentId: 8, publicId: PAYMENT, attempt: 1 }],
            },
          ],
          nextBefore: null,
        },
      },
    })
    renderApp('/merchant/payments', { signedIn: true })
    const payments = await region('Payments')
    const heads = (await payments.findAllByRole('rowheader')).map((head) => head.textContent)
    expect(heads).toEqual([expect.stringContaining('pay_019b…3f9c2e1b'), '7'])
    expect(payments.getByRole('button', { name: PAYMENT })).toBeInTheDocument()
    expect(payments.getByRole('link', { name: `Open payment ${PAYMENT}` })).toHaveAttribute('href', `/merchant/payments/${PAYMENT}`)
    expect(heads[0]).not.toContain('8')
    const payouts = await region('Payouts')
    const payout = (await payouts.findAllByRole('row'))[1]
    if (!payout) throw new Error('no payout row')
    expect(within(payout).getByRole('button', { name: PAYOUT })).toBeInTheDocument()
    expect(within(payout).getByRole('button', { name: PAYMENT })).toBeInTheDocument()
    expect(within(payout).getByRole('rowheader').textContent).not.toContain('3')
  })

  test('opens a payment at its public id from a pasted id with the spaces around it trimmed', async () => {
    const requests = serve({
      'GET /api/payment/merchants/1/payouts': { body: { payouts: [], nextBefore: null } },
      [`GET /api/payment/merchants/1/payments?publicId=${PAYMENT}`]: {
        body: {
          payments: [
            {
              paymentId: 8,
              publicId: PAYMENT,
              orderId: 'order-290',
              amount: 3000,
              fee: 75,
              payout: 2925,
              paymentStatus: 'PAID',
              unpaidReason: null,
              requestedAt: '2026-11-02T01:00:00Z',
              refundedAmount: 1000,
              refundableAmount: 2000,
            },
          ],
          nextBefore: null,
        },
      },
      'GET /api/payment/merchants/1/payments': { body: { payments: [], nextBefore: null } },
      'GET /api/payment/payments/8/refunds': { body: { refunds: [refundOf(4, 8, REFUND, PAYMENT)], nextBefore: null } },
    })
    const user = renderApp('/merchant/payments', { signedIn: true })
    const writeText = vi.fn(() => Promise.resolve())
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    const card = await region('Payments')
    await user.click(card.getByLabelText('Payment id'))
    await user.paste(`  ${PAYMENT}\n`)
    await user.click(card.getByRole('button', { name: 'Open the payment' }))
    const page = await region('Payment')
    expect(await page.findByText(PAYMENT)).toHaveClass('public-id-whole')
    expect(page.getByText('order-290')).toBeInTheDocument()
    const refunds = await region('Refunds of this payment')
    expect(await refunds.findByRole('button', { name: REFUND })).toBeInTheDocument()
    expect(requests.some((request) => request.url === `/api/payment/merchants/1/payments?publicId=${PAYMENT}`)).toBe(true)
    await user.keyboard('{Control>}i{/Control}')
    expect(writeText).toHaveBeenCalledWith(PAYMENT)
  })

  test('says that no payment of the merchant has an id it does not know', async () => {
    serve({ 'GET /api/payment/merchants/1/payments': { body: { payments: [], nextBefore: null } } })
    renderApp(`/merchant/payments/${PAYMENT}`, { signedIn: true })
    const page = await region('Payment')
    expect(await page.findByText('No payment of yours has this id.')).toBeInTheDocument()
  })

  test('shows the public ids of a refund and of its payment, and opens the payment at its public id', async () => {
    serve({
      'GET /api/payment/merchants/1/refund-controls': { body: { refundsEnabled: true, dailyAmountLimit: null, dailyCountLimit: null } },
      'GET /api/payment/merchants/1/refunds': { body: { refunds: [refundOf(4, 8, REFUND, PAYMENT), refundOf(2, 6, null, null)], nextBefore: null } },
    })
    renderApp('/merchant/refunds', { signedIn: true })
    const card = await region('Refunds')
    const rows = (await card.findAllByRole('row')).slice(1)
    const [first, second] = rows
    if (!first || !second) throw new Error('two rows expected')
    expect(within(first).getByRole('button', { name: REFUND })).toBeInTheDocument()
    expect(within(first).getByRole('button', { name: PAYMENT })).toBeInTheDocument()
    expect(within(first).getByRole('link', { name: `Open payment ${PAYMENT}` })).toHaveAttribute('href', `/merchant/payments/${PAYMENT}`)
    expect(within(second).getByRole('rowheader')).toHaveTextContent('2')
    expect(within(second).getAllByRole('cell')[0]).toHaveTextContent('6')
    expect(within(second).getByRole('link', { name: 'Open payment 6' })).toHaveAttribute('href', '/merchant/payments/6')
  })

  test('opens a payment made before public ids at its internal id, with its refunds', async () => {
    const old = { paymentId: 6, publicId: null, orderId: null, amount: 3000, fee: 75, payout: 2925, paymentStatus: 'PAID', unpaidReason: null, requestedAt: '2026-11-01T01:00:00Z', refundedAmount: 1000, refundableAmount: 2000 }
    serve({
      'GET /api/payment/merchants/1/payments?before=7&size=1': { body: { payments: [old], nextBefore: null } },
      'GET /api/payment/merchants/1/payments?before=8&size=1': { body: { payments: [old], nextBefore: null } },
      'GET /api/payment/payments/6/refunds': { body: { refunds: [refundOf(2, 6, null, null)], nextBefore: null } },
    })
    renderApp('/merchant/payments/6', { signedIn: true })
    const page = await region('Payment')
    expect(await page.findByText('₩2,000')).toBeInTheDocument()
    const refunds = await region('Refunds of this payment')
    expect(await refunds.findByText('1 refunds', { exact: false })).toBeInTheDocument()
  })

  test('finds no payment at an internal id the merchant does not have', async () => {
    serve({
      'GET /api/payment/merchants/1/payments?before=8&size=1': {
        body: { payments: [{ paymentId: 6, publicId: null, orderId: null, amount: 3000, fee: 75, payout: 2925, paymentStatus: 'PAID', unpaidReason: null, requestedAt: '2026-11-01T01:00:00Z', refundedAmount: 0, refundableAmount: 3000 }], nextBefore: null },
      },
    })
    renderApp('/merchant/payments/7', { signedIn: true })
    const page = await region('Payment')
    expect(await page.findByText('No payment of yours has this id.')).toBeInTheDocument()
  })

  test('asks for a refund of a payment named by its pasted public id', async () => {
    serve({
      'GET /api/payment/merchants/1/refund-controls': { body: { refundsEnabled: true, dailyAmountLimit: null, dailyCountLimit: null } },
      'GET /api/payment/merchants/1/refunds': { body: { refunds: [], nextBefore: null } },
      [`GET /api/payment/merchants/1/payments?publicId=${PAYMENT}`]: { body: { payments: [{ paymentId: 12, publicId: PAYMENT, orderId: null, amount: 5000, fee: 125, payout: 4875, paymentStatus: 'PAID', unpaidReason: null, requestedAt: '2026-11-02T01:00:00Z', refundedAmount: 0, refundableAmount: 5000 }], nextBefore: null } },
      'POST /api/payment/payments/12/refunds': { body: { ...refundOf(9, 12, REFUND, PAYMENT), amount: 4000, refundStatus: 'REQUESTED' } },
    })
    const user = renderApp('/merchant/refunds', { signedIn: true })
    const card = await region('Ask for a refund')
    await user.click(card.getByLabelText('Payment'))
    await user.paste(` ${PAYMENT} `)
    await user.type(card.getByLabelText('Amount'), '4000')
    await user.click(card.getByRole('button', { name: 'Ask for the refund' }))
    expect(await card.findByRole('status')).toHaveTextContent(`Refund ${REFUND} of payment ${PAYMENT}: In progress`)
  })

  test('shows the order of each refund', async () => {
    const refund = (refundId: number, orderId: string | null) => ({
      refundId,
      paymentId: refundId + 10,
      orderId,
      amount: 1000,
      reason: 'DUPLICATE',
      memo: null,
      requesterKind: 'MEMBER',
      refundStatus: 'SUCCEEDED',
      refusalReason: null,
      approvalReason: null,
      requestedAt: '2026-11-04T00:00:00Z',
      concludedAt: '2026-11-04T00:00:01Z',
    })
    serve({
      'GET /api/payment/merchants/1/refund-controls': { body: { refundsEnabled: true, dailyAmountLimit: null, dailyCountLimit: null } },
      'GET /api/payment/merchants/1/refunds': { body: { refunds: [refund(2, null), refund(1, 'order-290')], nextBefore: null } },
    })
    renderApp('/merchant/refunds', { signedIn: true })
    const card = await region('Refunds')
    const rows = (await card.findAllByRole('row')).slice(1)
    expect(rows.map((row) => within(row).getAllByRole('cell')[1]?.textContent)).toEqual(['No order id', 'order-290'])
  })

  test('asks for a refund with an idempotency key and sends the same key when the same refund is asked again', async () => {
    const reply = { status: 503, body: { error: 'UNAVAILABLE', message: 'Try again.' } }
    let answer: Reply = reply
    serve(() => ({
      'GET /api/payment/merchants/1/refund-controls': { body: { refundsEnabled: true, dailyAmountLimit: 500000, dailyCountLimit: null } },
      'GET /api/payment/merchants/1/refunds': { body: { refunds: [], nextBefore: null } },
      'POST /api/payment/payments/12/refunds': answer,
    }))
    const user = renderApp('/merchant/refunds', { signedIn: true })
    const card = await region('Ask for a refund')
    expect((await region('Refund settings')).getByText('₩500,000')).toBeInTheDocument()
    await user.type(card.getByLabelText('Payment'), '12')
    await user.type(card.getByLabelText('Amount'), '4000')
    await user.click(card.getByRole('button', { name: 'Ask for the refund' }))
    expect(await card.findByRole('alert')).toHaveTextContent('Try again.')
    answer = {
      body: {
        refundId: 9,
        paymentId: 12,
        amount: 4000,
        reason: 'REQUESTED_BY_CUSTOMER',
        memo: null,
        requesterKind: 'MEMBER',
        refundStatus: 'AWAITING_APPROVAL',
        refusalReason: null,
        approvalReason: 'DAILY_AMOUNT_LIMIT',
        requestedAt: '2026-11-04T00:00:00Z',
        concludedAt: null,
      },
    }
    await user.click(card.getByRole('button', { name: 'Ask for the refund' }))
    expect(await card.findByRole('status')).toHaveTextContent('Waits for JayPay to approve it')
    const keys = headersOf('/api/payment/payments/12/refunds').map((headers) => headers.get('Idempotency-Key'))
    expect(keys).toHaveLength(2)
    expect(keys[0]).toBeTruthy()
    expect(keys[1]).toBe(keys[0])
  })

  test('shows the signing secret of a new endpoint once and says it cannot be shown again', async () => {
    const requests = serve({
      'GET /api/payment/merchants/1/webhook-endpoints': { body: { endpoints: [] } },
      'GET /api/payment/merchants/1/webhook-deliveries': { body: { deliveries: [], nextBefore: null } },
      'POST /api/payment/merchants/1/webhook-endpoints': {
        status: 201,
        body: {
          endpointId: 3,
          url: 'https://shop.example/hooks',
          endpointStatus: 'ENABLED',
          createdAt: '2026-11-04T00:00:00Z',
          disabledAt: null,
          previousSigningSecretValidUntil: null,
          signingSecret: `whsec_${crypto.randomUUID()}`,
        },
      },
    })
    const user = renderApp('/merchant/webhooks', { signedIn: true })
    const card = await region('Add a webhook endpoint')
    await user.type(card.getByLabelText('URL'), 'https://shop.example/hooks')
    await user.type(card.getByLabelText('Reason'), 'Our new shop')
    await user.click(card.getByRole('button', { name: 'Add endpoint' }))
    const secret = await region('Signing secret')
    expect(secret.getByRole('alert')).toHaveTextContent('only this once and cannot show it again')
    expect(jsonBody(requests.find((request) => request.method === 'POST' && request.url.endsWith('/webhook-endpoints')))).toEqual({
      url: 'https://shop.example/hooks',
      reasonCode: 'CUSTOMER_REQUEST',
      reason: 'Our new shop',
    })
    await user.click(secret.getByRole('button', { name: 'I copied it' }))
    expect(screen.queryByRole('region', { name: 'Signing secret' })).not.toBeInTheDocument()
  })

  test('issues an API key with the scopes chosen and shows it once', async () => {
    const shownKey = `jp_${crypto.randomUUID()}`
    const requests = serve({
      'GET /api/payment/merchants/1/api-keys?size=50': { body: { keys: [], nextBefore: null } },
      'GET /api/payment/merchants/1/api-key-changes': { body: { changes: [] } },
      'POST /api/payment/merchants/1/api-keys': { body: { keyId: 5, key: shownKey, prefix: 'jp_abc', scopes: ['READ', 'WEBHOOK'], createdAt: '2026-11-04T00:00:00Z' } },
    })
    const user = renderApp('/merchant/api-keys', { signedIn: true })
    const card = await region('Issue an API key')
    await user.click(card.getByLabelText('Open checkout sessions'))
    await user.click(card.getByLabelText('Ask for refunds'))
    await user.click(card.getByLabelText('Manage webhook endpoints'))
    await user.click(card.getByRole('button', { name: 'Issue key' }))
    expect(await card.findByRole('alert')).toHaveTextContent('only this once')
    expect(card.getByText(shownKey)).toBeInTheDocument()
    expect(jsonBody(requests.find((request) => request.method === 'POST' && request.url.endsWith('/api-keys')))).toEqual({ scopes: ['READ', 'WEBHOOK'] })
  })
  test('pages the refunds, the webhook deliveries and the changes of the keys from a cursor kept in the address', async () => {
    const refund = (refundId: number) => ({
      refundId,
      paymentId: 12,
      orderId: null,
      amount: 4000,
      feeBack: 120,
      merchantShare: 3880,
      afterPayout: false,
      reason: 'DUPLICATE',
      memo: null,
      requesterKind: 'MEMBER',
      refundStatus: 'SUCCEEDED',
      refusalReason: null,
      approvalReason: null,
      requestedAt: '2026-11-04T00:00:00Z',
      concludedAt: '2026-11-04T00:00:01Z',
    })
    const delivery = (deliveryId: number) => ({
      deliveryId,
      eventId: `event-${String(deliveryId)}`,
      eventType: 'refund.succeeded',
      refundId: 31,
      endpointId: 2,
      url: 'https://shop.example/hooks',
      deliveryStatus: 'FAILED',
      attempts: 8,
      lastStatusCode: 500,
      lastError: null,
      lastTriedAt: '2026-11-04T00:00:00Z',
      nextAttemptAt: null,
      deliveredAt: null,
      failedAt: '2026-11-04T00:00:00Z',
      createdAt: '2026-11-04T00:00:00Z',
    })
    const change = (changeId: number, prefix: string) => ({ changeId, prefix, action: 'ISSUED', changedBy: 'MERCHANT', changedAt: '2026-11-04T00:00:00Z' })
    serve({
      'GET /api/payment/merchants/1/refund-controls': { body: { refundsEnabled: true, dailyAmountLimit: null, dailyCountLimit: null } },
      'GET /api/payment/merchants/1/refunds': { body: { refunds: [refund(2)], nextBefore: 2 } },
      'GET /api/payment/merchants/1/refunds?before=2': { body: { refunds: [refund(1)], nextBefore: null } },
      'GET /api/payment/merchants/1/webhook-endpoints': { body: { endpoints: [] } },
      'GET /api/payment/merchants/1/webhook-deliveries': { body: { deliveries: [delivery(8)], nextBefore: 8 } },
      'GET /api/payment/merchants/1/webhook-deliveries?before=8': { body: { deliveries: [delivery(7)], nextBefore: null } },
      'GET /api/payment/merchants/1/api-keys?size=50': { body: { keys: [], nextBefore: null } },
      'GET /api/payment/merchants/1/api-key-changes': { body: { changes: [change(6, 'jp_new')], nextBefore: 6 } },
      'GET /api/payment/merchants/1/api-key-changes?before=6': { body: { changes: [change(5, 'jp_old')], nextBefore: null } },
    })
    const older = async (name: string, pages = 'Pages') => {
      const card = await region(name)
      await user.click(within(card.getByRole('navigation', { name: pages })).getByRole('button', { name: 'Older' }))
      return card
    }
    const user = renderApp('/merchant/refunds', { signedIn: true })

    expect(await (await region('Refunds')).findByRole('rowheader', { name: '2' })).toBeInTheDocument()
    expect(await (await older('Refunds')).findByRole('rowheader', { name: '1' })).toBeInTheDocument()
    expect(screen.getByText('Page 2')).toBeInTheDocument()
    cleanup()

    renderApp('/merchant/webhooks', { signedIn: true })
    expect(await (await region('Deliveries')).findByRole('rowheader', { name: '8' })).toBeInTheDocument()
    expect(await (await older('Deliveries')).findByRole('rowheader', { name: '7' })).toBeInTheDocument()
    cleanup()

    renderApp('/merchant/api-keys', { signedIn: true })
    expect(await (await region('Changes of the keys')).findByText(/jp_new/)).toBeInTheDocument()
    expect(await (await older('Changes of the keys', 'Pages of the changes')).findByText(/jp_old/)).toBeInTheDocument()
  })
  test('pages the api keys newest first, apart from the changes of the keys', async () => {
    const key = (keyId: number, prefix: string) => ({ keyId, prefix, scopes: ['READ'], createdAt: '2026-11-04T00:00:00Z', revokedAt: null })
    serve({
      'GET /api/payment/merchants/1/api-keys?size=50': { body: { keys: [key(9, 'jp_new')], nextBefore: 9 } },
      'GET /api/payment/merchants/1/api-keys?size=50&before=9': { body: { keys: [key(8, 'jp_old')], nextBefore: null } },
      'GET /api/payment/merchants/1/api-key-changes': { body: { changes: [], nextBefore: null } },
    })
    const user = renderApp('/merchant/api-keys', { signedIn: true })
    const card = await region('API keys')
    expect(await card.findByRole('rowheader', { name: 'jp_new...' })).toBeInTheDocument()
    await user.click(within(card.getByRole('navigation', { name: 'Pages of the keys' })).getByRole('button', { name: 'Older' }))
    expect(await card.findByRole('rowheader', { name: 'jp_old...' })).toBeInTheDocument()
    expect(within(card.getByRole('navigation', { name: 'Pages of the keys' })).getByText('Page 2')).toBeInTheDocument()
    expect(screen.queryByRole('navigation', { name: 'Pages of the changes' })).not.toBeInTheDocument()
  })
  test('an older page of the keys left empty does not say that the merchant has no keys', async () => {
    serve({
      'GET /api/payment/merchants/1/api-keys?size=50&before=4': { body: { keys: [], nextBefore: null } },
      'GET /api/payment/merchants/1/api-key-changes': { body: { changes: [], nextBefore: null } },
    })
    renderApp('/merchant/api-keys?keysTrail=4', { signedIn: true })
    const card = await region('API keys')
    expect(await card.findByText('No key is left on this page. Newer pages may still hold some.')).toBeInTheDocument()
    expect(card.queryByText('No keys yet.')).not.toBeInTheDocument()
  })
})
