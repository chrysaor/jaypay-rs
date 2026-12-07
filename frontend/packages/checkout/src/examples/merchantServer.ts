import { checkoutUrl } from '../index'
import { createSession, findSession, paidFor, type JayPay } from '../server'

export type ShopOrder = { orderId: string; amount: number; orderName: string }

export function jaypayFromEnvironment(): JayPay {
  const apiUrl = process.env.JAYPAY_API_URL
  const apiKey = process.env.JAYPAY_API_KEY
  if (!apiUrl || !apiKey) throw new Error('Set JAYPAY_API_URL and JAYPAY_API_KEY.')
  return { apiUrl, apiKey }
}

export async function openCheckout(jaypay: JayPay, order: ShopOrder, shopUrl: string, jaypaySite: string) {
  const session = await createSession(jaypay, {
    orderId: order.orderId,
    amount: order.amount,
    orderName: order.orderName,
    returnUrl: `${shopUrl}/orders/return?orderId=${order.orderId}`,
  })
  return {
    sessionId: session.sessionId,
    checkoutUrl: checkoutUrl({ site: jaypaySite, sessionId: session.sessionId }),
  }
}

export async function orderIsPaid(jaypay: JayPay, order: ShopOrder & { sessionId: string }, returnedSessionId: string) {
  if (returnedSessionId !== order.sessionId) return false
  const session = await findSession(jaypay, order.sessionId)
  return paidFor(session, order)
}
