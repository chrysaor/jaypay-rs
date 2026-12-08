import { beforeEach, describe, expect, test, vi } from 'vitest'
import { CheckoutError, checkoutUrl, redirectToCheckout, returnedSessionId } from './index'

const sessionId = `cs_${'0123456789abcdef'.repeat(2)}`

function codeOf(work: () => unknown) {
  try {
    work()
  } catch (error) {
    if (error instanceof CheckoutError) return error.code
    throw error
  }
  return null
}

describe('checkoutUrl', () => {
  test('is the checkout screen of the session on the JayPay site', () => {
    expect(checkoutUrl({ site: 'https://jaypay.example', sessionId })).toBe(`https://jaypay.example/checkout/${sessionId}`)
    expect(checkoutUrl({ site: 'https://jaypay.example/pay/', sessionId })).toBe(`https://jaypay.example/pay/checkout/${sessionId}`)
    expect(checkoutUrl({ site: 'http://localhost:8090', sessionId })).toBe(`http://localhost:8090/checkout/${sessionId}`)
  })

  test('accepts an address the server of the shop answered', () => {
    const url = `https://jaypay.example/checkout/${sessionId}`

    expect(checkoutUrl({ checkoutUrl: url })).toBe(url)
    expect(checkoutUrl({ checkoutUrl: `http://127.0.0.1:8090/checkout/${sessionId}` })).toBe(`http://127.0.0.1:8090/checkout/${sessionId}`)
  })

  test('refuses an address that is not https, except on this machine', () => {
    for (const url of [
      'javascript:alert(1)',
      'data:text/html,<p>pay</p>',
      'http://jaypay.example/checkout/1',
      'http://localhost.evil.example/checkout/1',
      '//jaypay.example/checkout/1',
      '/checkout/1',
      'https://user:pass@jaypay.example/checkout/1',
      'not a url',
      '',
    ]) {
      expect(codeOf(() => checkoutUrl({ checkoutUrl: url })), url).toBe('INVALID_CHECKOUT_URL')
      expect(codeOf(() => checkoutUrl({ site: url, sessionId })), url).toBe('INVALID_CHECKOUT_URL')
    }
  })

  test('refuses what is not a session id', () => {
    for (const id of ['', 'cs_1', '../admin', `cs_${'G'.repeat(32)}`, `${sessionId}/../x`]) {
      expect(codeOf(() => checkoutUrl({ site: 'https://jaypay.example', sessionId: id })), id).toBe('INVALID_SESSION_ID')
    }
  })
})

describe('in a browser', () => {
  const assign = vi.fn()

  beforeEach(() => {
    assign.mockClear()
    vi.stubGlobal('window', { location: { assign, href: `https://shop.example/orders/return?orderId=order-1&sessionId=${sessionId}` } })
  })

  test('redirectToCheckout sends the browser to the checkout screen', () => {
    redirectToCheckout({ site: 'https://jaypay.example', sessionId })

    expect(assign).toHaveBeenCalledExactlyOnceWith(`https://jaypay.example/checkout/${sessionId}`)
  })

  test('redirectToCheckout goes nowhere when the address is refused', () => {
    expect(
      codeOf(() => {
        redirectToCheckout({ checkoutUrl: 'javascript:alert(1)' })
      }),
    ).toBe('INVALID_CHECKOUT_URL')
    expect(assign).not.toHaveBeenCalled()
  })

  test('returnedSessionId reads the session id of the address the browser returned to', () => {
    expect(returnedSessionId()).toBe(sessionId)
  })

  test('returnedSessionId reads an address it is given', () => {
    expect(returnedSessionId(`https://shop.example/done?sessionId=${sessionId}#top`)).toBe(sessionId)
    expect(returnedSessionId(`/orders/return?sessionId=${sessionId}`)).toBe(sessionId)
    expect(returnedSessionId(`?sessionId=${sessionId}`)).toBe(sessionId)
  })

  test('returnedSessionId is null without a session id or with something else in its place', () => {
    for (const url of ['https://shop.example/done', 'https://shop.example/done?sessionId=', 'https://shop.example/done?sessionId=<script>', `https://shop.example/done?session=${sessionId}`]) {
      expect(returnedSessionId(url), url).toBeNull()
    }
  })
})
