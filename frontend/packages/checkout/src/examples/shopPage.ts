import { redirectToCheckout, returnedSessionId } from '../index'

export async function pay(items: { productId: string; quantity: number }[]) {
  const response = await fetch('/api/orders', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ items }),
  })
  const { checkoutUrl } = (await response.json()) as { checkoutUrl: string }
  redirectToCheckout({ checkoutUrl })
}

export async function confirmReturn() {
  const sessionId = returnedSessionId()
  const orderId = new URLSearchParams(window.location.search).get('orderId')
  if (!sessionId || !orderId) return null
  const response = await fetch(`/api/orders/${encodeURIComponent(orderId)}/confirm`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ sessionId }),
  })
  return (await response.json()) as { status: 'PENDING' | 'PAID' | 'FAILED' | 'EXPIRED' }
}
