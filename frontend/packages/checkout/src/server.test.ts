import { afterEach, beforeEach, describe, expect, test } from 'vitest'
import { JayPayError, createSession, findSession, paidFor, type JayPay } from './server'
import { fakeJayPay, generatedCredential, type FakeJayPay } from './testing/fakeJayPay'

const order = { orderId: 'order-1001', amount: 18500, orderName: 'Two bags of beans', returnUrl: 'https://shop.example/orders/return' }

let credential: string
let server: FakeJayPay
let jaypay: JayPay

beforeEach(async () => {
  credential = generatedCredential()
  server = await fakeJayPay(credential)
  jaypay = { apiUrl: server.apiUrl, apiKey: credential }
})

afterEach(() => server.close())

async function refusal(work: Promise<unknown>) {
  const error: unknown = await work.then(
    () => null,
    (thrown: unknown) => thrown,
  )
  if (!(error instanceof JayPayError)) throw new Error(`expected a JayPayError, got ${String(error)}`)
  return error
}

describe('createSession', () => {
  test('sends the order with the key as a bearer token and answers the session', async () => {
    const session = await createSession(jaypay, order)

    expect(session).toMatchObject({ ...order, status: 'OPEN', merchantId: '7', paymentId: null })
    expect(session.sessionId).toMatch(/^cs_[0-9a-f]{32}$/)
    expect(server.received).toEqual([
      { method: 'POST', path: '/checkout/sessions', authorization: `Bearer ${credential}`, body: order },
    ])
  })

  test('answers the same session for the same order and amount', async () => {
    const first = await createSession(jaypay, order)
    const second = await createSession(jaypay, order)

    expect(second.sessionId).toBe(first.sessionId)
  })

  test('throws ORDER_ID_REUSED when the order id returns with another amount', async () => {
    await createSession(jaypay, order)

    const error = await refusal(createSession(jaypay, { ...order, amount: 1 }))

    expect(error).toMatchObject({ code: 'ORDER_ID_REUSED', status: 409 })
    expect(error.message).toBe('This orderId already has a checkout session with another amount.')
  })

  test('keeps the path of the API address', async () => {
    await refusal(createSession({ ...jaypay, apiUrl: `${server.apiUrl}/api/payment/` }, order))

    expect(server.received.map((request) => request.path)).toEqual(['/api/payment/checkout/sessions'])
  })

  test('refuses an answer that is for another order or amount', async () => {
    const answered = await createSession(jaypay, order)
    for (const change of [{ orderId: 'order-9' }, { amount: 1 }]) {
      server.answers(200, JSON.stringify({ ...answered, ...change }))

      expect(await refusal(createSession(jaypay, order))).toMatchObject({ code: 'INVALID_RESPONSE', status: 200 })
    }
  })
})

describe('findSession', () => {
  test('answers the session by its id', async () => {
    const created = await createSession(jaypay, order)
    server.change(created.sessionId, { status: 'PAID', paymentId: 41 })

    const found = await findSession(jaypay, created.sessionId)

    expect(found).toEqual({ ...created, status: 'PAID', paymentId: 41 })
    expect(server.received.at(-1)).toEqual({
      method: 'GET',
      path: `/checkout/sessions/${created.sessionId}`,
      authorization: `Bearer ${credential}`,
      body: null,
    })
  })

  test('throws SESSION_NOT_FOUND for a session JayPay does not hold', async () => {
    const error = await refusal(findSession(jaypay, `cs_${'0'.repeat(32)}`))

    expect(error).toMatchObject({ code: 'SESSION_NOT_FOUND', status: 404 })
  })

  test('sends no request for what is not a session id', async () => {
    for (const sessionId of ['', 'cs_1', '../merchants/7/api-keys', `cs_${'g'.repeat(32)}`, `cs_${'0'.repeat(32)}?x=1`]) {
      expect(await refusal(findSession(jaypay, sessionId))).toMatchObject({ code: 'INVALID_SESSION_ID', status: null })
    }
    expect(server.received).toEqual([])
  })

  test('refuses an answer that is another session', async () => {
    const created = await createSession(jaypay, order)
    const other = await createSession(jaypay, { ...order, orderId: 'order-1002' })
    server.answers(200, JSON.stringify(other))

    expect(await refusal(findSession(jaypay, created.sessionId))).toMatchObject({ code: 'INVALID_RESPONSE' })
  })
})

describe('a field the package does not know', () => {
  test('does not break createSession or findSession, whatever it holds', async () => {
    const created = await createSession(jaypay, order)
    for (const settlement of [null, 'text', 7, { settledAt: '2026-12-07T01:00:00Z' }]) {
      server.answers(200, JSON.stringify({ ...created, settlement, refunds: [{ refundId: 1 }], links: { self: '/x' } }))
      expect(await createSession(jaypay, order)).toEqual(created)

      server.answers(200, JSON.stringify({ ...created, settlement, refunds: [{ refundId: 1 }], links: { self: '/x' } }))
      expect(await findSession(jaypay, created.sessionId)).toEqual(created)
    }
  })
})

describe('the status of the payment', () => {
  const paymentStatuses = [null, 'REQUESTED', 'PAID', 'SETTLED', 'FAILED', 'A_STATUS_OF_A_LATER_RELEASE']

  test('is handed on by createSession and findSession, also one a later release adds', async () => {
    const created = await createSession(jaypay, order)
    for (const paymentStatus of paymentStatuses) {
      server.answers(200, JSON.stringify({ ...created, paymentStatus }))
      expect((await createSession(jaypay, order)).paymentStatus).toBe(paymentStatus)

      server.answers(200, JSON.stringify({ ...created, paymentStatus }))
      expect((await findSession(jaypay, created.sessionId)).paymentStatus).toBe(paymentStatus)
    }
  })

  test('is not there when an older JayPay leaves it out', async () => {
    const created = await createSession(jaypay, order)
    const older = Object.fromEntries(Object.entries(created).filter(([name]) => name !== 'paymentStatus'))
    server.answers(200, JSON.stringify(older))

    expect(await findSession(jaypay, created.sessionId)).toStrictEqual(older)
  })

  test('is refused when it is not text', async () => {
    const created = await createSession(jaypay, order)
    server.answers(200, JSON.stringify({ ...created, paymentStatus: 7 }))

    expect(await refusal(findSession(jaypay, created.sessionId))).toMatchObject({ code: 'INVALID_RESPONSE' })
  })

  test('does not change whether the order is paid', async () => {
    const created = await createSession(jaypay, order)
    server.answers(200, JSON.stringify({ ...created, status: 'PAID', paymentId: 5, paymentStatus: 'SETTLED' }))

    expect(paidFor(await findSession(jaypay, created.sessionId), order)).toBe(true)
  })
})

describe('what goes wrong', () => {
  test('throws INVALID_API_KEY when JayPay does not know the key', async () => {
    const error = await refusal(createSession({ ...jaypay, apiKey: generatedCredential() }, order))

    expect(error).toMatchObject({ code: 'INVALID_API_KEY', status: 401 })
  })

  test('sends no request without a key', async () => {
    expect(await refusal(createSession({ ...jaypay, apiKey: ' ' }, order))).toMatchObject({ code: 'MISSING_API_KEY' })
    expect(server.received).toEqual([])
  })

  test('sends the key only over https or to this machine', async () => {
    for (const apiUrl of ['http://jaypay.example', 'ftp://jaypay.example', 'not a url', 'https://user:pass@jaypay.example']) {
      expect(await refusal(createSession({ ...jaypay, apiUrl }, order))).toMatchObject({ code: 'INVALID_API_URL', status: null })
    }
  })

  test('throws UNREACHABLE when JayPay does not answer', async () => {
    await server.close()

    expect(await refusal(findSession(jaypay, `cs_${'0'.repeat(32)}`))).toMatchObject({ code: 'UNREACHABLE', status: null })
  })

  test('throws HTTP_ERROR for an error without a code', async () => {
    server.answers(502, '<html>Bad Gateway</html>')

    const error = await refusal(createSession(jaypay, order))

    expect(error).toMatchObject({ code: 'HTTP_ERROR', status: 502 })
    expect(error.message).toBe('JayPay answered HTTP 502.')
  })

  test('throws INVALID_RESPONSE for an answer that is not a session', async () => {
    for (const body of ['', 'not json', '{}', JSON.stringify({ sessionId: 'cs_1', status: 'DONE' })]) {
      server.answers(200, body)

      expect(await refusal(createSession(jaypay, order))).toMatchObject({ code: 'INVALID_RESPONSE', status: 200 })
    }
  })

  test('never puts the key into an error, not even when the server repeats it', async () => {
    server.answers(400, JSON.stringify({ error: `ECHO_${credential}`, message: `You sent Bearer ${credential}.` }))
    const repeated = await refusal(createSession(jaypay, order))
    await server.close()
    const unreachable = await refusal(createSession(jaypay, order))
    const badAddress = await refusal(createSession({ ...jaypay, apiUrl: `http://${credential}.example` }, order))

    for (const error of [repeated, unreachable, badAddress]) {
      const shown = [error.message, error.code, error.stack, String(error), JSON.stringify(error), String(error.cause)].join('\n')
      expect(shown).not.toContain(credential)
    }
    expect(repeated.message).toBe('You sent Bearer [key].')
  })
})

describe('paidFor', () => {
  test('is true only for a paid session of this order and amount', async () => {
    const created = await createSession(jaypay, order)
    const paid = { ...created, status: 'PAID' as const }

    expect(paidFor(paid, order)).toBe(true)
    expect(paidFor(created, order)).toBe(false)
    expect(paidFor({ ...created, status: 'FAILED' }, order)).toBe(false)
    expect(paidFor({ ...created, status: 'EXPIRED' }, order)).toBe(false)
    expect(paidFor(paid, { ...order, amount: order.amount + 1 })).toBe(false)
    expect(paidFor(paid, { ...order, orderId: 'order-1002' })).toBe(false)
  })
})
