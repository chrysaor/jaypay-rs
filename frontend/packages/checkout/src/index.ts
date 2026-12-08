import { isSessionId, parsedAddress, under } from './rules'

export class CheckoutError extends Error {
  readonly code: 'INVALID_CHECKOUT_URL' | 'INVALID_SESSION_ID'

  constructor(code: CheckoutError['code'], message: string) {
    super(message)
    this.name = 'CheckoutError'
    this.code = code
  }
}

export type CheckoutTarget = { checkoutUrl: string } | { site: string; sessionId: string }

function addressOf(value: string) {
  const url = parsedAddress(value)
  if (!url) throw new CheckoutError('INVALID_CHECKOUT_URL', 'The checkout address must be an https address, or an http address of this machine.')
  return url
}

export function checkoutUrl(target: CheckoutTarget): string {
  if ('checkoutUrl' in target) return addressOf(target.checkoutUrl).toString()
  const site = addressOf(target.site)
  if (!isSessionId(target.sessionId)) throw new CheckoutError('INVALID_SESSION_ID', 'This is not the id of a checkout session.')
  return under(site, `/checkout/${target.sessionId}`)
}

export function redirectToCheckout(target: CheckoutTarget) {
  window.location.assign(checkoutUrl(target))
}

export function returnedSessionId(url: string = window.location.href): string | null {
  const query = url.includes('?') ? url.slice(url.indexOf('?') + 1).split('#', 1)[0] : ''
  const sessionId = new URLSearchParams(query).get('sessionId')
  return sessionId !== null && isSessionId(sessionId) ? sessionId : null
}
