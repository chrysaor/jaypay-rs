import { createHmac, randomBytes } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { fakeJayPay, generatedCredential, type FakeJayPay } from '../testing/fakeJayPay'
import { jaypayFromEnvironment, openCheckout, orderIsPaid } from './merchantServer'
import { confirmReturn, pay } from './shopPage'
import { takeWebhook, type WebhookEvent } from './webhookReceiver'

const order = { orderId: 'order-2001', amount: 26000, orderName: 'A kettle' }
const shopUrl = 'https://shop.example'
const jaypaySite = 'https://jaypay.example'

let credential: string
let server: FakeJayPay

beforeEach(async () => {
  credential = generatedCredential()
  server = await fakeJayPay(credential)
  vi.stubEnv('JAYPAY_API_URL', server.apiUrl)
  vi.stubEnv('JAYPAY_API_KEY', credential)
})

afterEach(async () => {
  vi.unstubAllEnvs()
  await server.close()
})

describe('the server of a shop', () => {
  test('opens a checkout and completes the order only after JayPay says it is paid', async () => {
    const jaypay = jaypayFromEnvironment()

    const { sessionId, checkoutUrl } = await openCheckout(jaypay, order, shopUrl, jaypaySite)

    expect(checkoutUrl).toBe(`${jaypaySite}/checkout/${sessionId}`)
    expect(server.received[0]?.body).toEqual({ ...order, returnUrl: `${shopUrl}/orders/return?orderId=order-2001` })
    expect(await orderIsPaid(jaypay, { ...order, sessionId }, sessionId)).toBe(false)

    server.change(sessionId, { status: 'PAID', paymentId: 9 })

    expect(await orderIsPaid(jaypay, { ...order, sessionId }, sessionId)).toBe(true)
  })

  test('does not complete an order with the paid session of another order', async () => {
    const jaypay = jaypayFromEnvironment()
    const mine = await openCheckout(jaypay, order, shopUrl, jaypaySite)
    const cheap = await openCheckout(jaypay, { orderId: 'order-2002', amount: 100, orderName: 'A filter' }, shopUrl, jaypaySite)
    server.change(cheap.sessionId, { status: 'PAID', paymentId: 10 })

    expect(await orderIsPaid(jaypay, { ...order, sessionId: mine.sessionId }, cheap.sessionId)).toBe(false)
    expect(await orderIsPaid(jaypay, { ...order, sessionId: cheap.sessionId }, cheap.sessionId)).toBe(false)
  })

  test('does not start without the key in the environment', () => {
    vi.stubEnv('JAYPAY_API_KEY', '')

    expect(jaypayFromEnvironment).toThrow('Set JAYPAY_API_URL and JAYPAY_API_KEY.')
  })
})

describe('the page of a shop', () => {
  const sessionId = `cs_${'ab'.repeat(16)}`
  const assign = vi.fn()

  function shopAnswers(body: unknown) {
    const fetched = vi.fn<(url: string, init: RequestInit) => Promise<Response>>(() => Promise.resolve(new Response(JSON.stringify(body))))
    vi.stubGlobal('fetch', fetched)
    return fetched
  }

  beforeEach(() => {
    assign.mockClear()
    vi.stubGlobal('window', {
      location: { assign, href: `${shopUrl}/orders/return?orderId=order-2001&sessionId=${sessionId}`, search: `?orderId=order-2001&sessionId=${sessionId}` },
    })
  })

  test('asks its server for an order and goes to the checkout address it answers', async () => {
    const fetched = shopAnswers({ checkoutUrl: `${jaypaySite}/checkout/${sessionId}` })

    await pay([{ productId: 'kettle', quantity: 1 }])

    expect(fetched.mock.lastCall?.[0]).toBe('/api/orders')
    expect(fetched.mock.lastCall?.[1].body).toBe('{"items":[{"productId":"kettle","quantity":1}]}')
    expect(assign).toHaveBeenCalledExactlyOnceWith(`${jaypaySite}/checkout/${sessionId}`)
  })

  test('asks its server whether the order it returned for is paid', async () => {
    const fetched = shopAnswers({ status: 'PAID' })

    expect(await confirmReturn()).toEqual({ status: 'PAID' })
    expect(fetched.mock.lastCall?.[0]).toBe('/api/orders/order-2001/confirm')
    expect(fetched.mock.lastCall?.[1].body).toBe(JSON.stringify({ sessionId }))
  })
})

describe('the webhook receiver of a shop', () => {
  const rawBody = '{"id":"evt_7","type":"refund.succeeded","createdAt":"2026-12-07T01:00:00Z","data":{"refund":{"refundId":3}}}'

  function headersBy(signingSecret: string, eventId: string) {
    const time = String(Math.floor(Date.now() / 1000))
    const signature = createHmac('sha256', signingSecret).update(`${time}.${rawBody}`).digest('hex')
    return { 'jaypay-signature': `t=${time},v1=${signature}`, 'jaypay-event-id': eventId }
  }

  test('handles a signed event once and answers 200 when it arrives again', () => {
    const signingSecret = `whsec_${randomBytes(32).toString('hex')}`
    vi.stubEnv('JAYPAY_WEBHOOK_SIGNING_SECRET', signingSecret)
    const handled: WebhookEvent[] = []
    const handle = (event: WebhookEvent) => handled.push(event)

    expect(takeWebhook(headersBy(signingSecret, 'evt_7'), rawBody, handle)).toBe(200)
    expect(takeWebhook(headersBy(signingSecret, 'evt_7'), rawBody, handle)).toBe(200)

    expect(handled.map((event) => event.type)).toEqual(['refund.succeeded'])
  })

  test('answers 400 and handles nothing when the signature is of another secret', () => {
    vi.stubEnv('JAYPAY_WEBHOOK_SIGNING_SECRET', `whsec_${randomBytes(32).toString('hex')}`)
    const handle = vi.fn()

    expect(takeWebhook(headersBy(`whsec_${randomBytes(32).toString('hex')}`, 'evt_8'), rawBody, handle)).toBe(400)
    expect(handle).not.toHaveBeenCalled()
  })
})

describe('README.md', () => {
  const examples = ['merchantServer.ts', 'shopPage.ts', 'webhookReceiver.ts']
    .map((file) => readFileSync(new URL(file, import.meta.url), 'utf8'))
    .join('\n')
    .replaceAll("'../index'", "'@jaypay/checkout'")
    .replaceAll("'../server'", "'@jaypay/checkout/server'")
  const blocks = [...readFileSync(new URL('../../README.md', import.meta.url), 'utf8').matchAll(/```ts\n([\s\S]*?)```/g)].map((match) => match[1] ?? '')

  test('shows only code of the examples these tests run', () => {
    expect(blocks.length).toBeGreaterThanOrEqual(5)
    for (const block of blocks) {
      for (const part of block.split('\n\n')) expect(examples, part).toContain(part.trim())
    }
  })

  test('names no key', () => {
    expect(readFileSync(new URL('../../README.md', import.meta.url), 'utf8')).not.toMatch(/(jp|whsec)_[0-9a-zA-Z]/)
  })
})
