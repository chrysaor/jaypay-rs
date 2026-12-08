import { z } from 'zod'
import { isSessionId, parsedAddress, under } from './rules'

export type JayPay = { apiUrl: string; apiKey: string }

export type NewSession = { orderId: string; amount: number; orderName: string; returnUrl: string }

export const sessionSchema = z.object({
  sessionId: z.string(),
  merchantId: z.string(),
  orderId: z.string(),
  orderName: z.string(),
  amount: z.number().int(),
  returnUrl: z.string(),
  status: z.enum(['OPEN', 'PAID', 'FAILED', 'EXPIRED']),
  paymentId: z.number().nullish(),
  paymentStatus: z.string().nullish(),
  createdAt: z.string(),
  expiresAt: z.string(),
})

export type CheckoutSession = z.output<typeof sessionSchema>

const problemSchema = z.object({ error: z.string(), message: z.string() })

const REQUEST_TIMEOUT_MS = 10_000

export class JayPayError extends Error {
  readonly code: string
  readonly status: number | null

  constructor(code: string, message: string, status: number | null) {
    super(message)
    this.name = 'JayPayError'
    this.code = code
    this.status = status
  }
}

function json(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

async function call(jaypay: JayPay, method: 'GET' | 'POST', path: string, body?: unknown): Promise<CheckoutSession> {
  const key = jaypay.apiKey
  if (key.trim() === '') throw new JayPayError('MISSING_API_KEY', 'Pass the API key of the merchant as apiKey.', null)
  const base = parsedAddress(jaypay.apiUrl)
  if (!base) throw new JayPayError('INVALID_API_URL', 'apiUrl must be an https address, or an http address of this machine.', null)
  const withoutKey = (text: string) => text.replaceAll(key, '[key]')
  let status: number
  let text: string
  try {
    const response = await fetch(under(base, path), {
      method,
      headers: { Authorization: `Bearer ${key}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: 'error',
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    })
    status = response.status
    text = await response.text()
  } catch {
    throw new JayPayError('UNREACHABLE', 'JayPay did not answer.', null)
  }
  const answer = json(text)
  if (status < 200 || status > 299) {
    const problem = problemSchema.safeParse(answer)
    if (!problem.success) throw new JayPayError('HTTP_ERROR', `JayPay answered HTTP ${String(status)}.`, status)
    throw new JayPayError(withoutKey(problem.data.error), withoutKey(problem.data.message), status)
  }
  const session = sessionSchema.safeParse(answer)
  if (!session.success) throw new JayPayError('INVALID_RESPONSE', 'JayPay answered something that is not a checkout session.', status)
  return session.data
}

export async function createSession(jaypay: JayPay, order: NewSession): Promise<CheckoutSession> {
  const session = await call(jaypay, 'POST', '/checkout/sessions', {
    orderId: order.orderId,
    amount: order.amount,
    orderName: order.orderName,
    returnUrl: order.returnUrl,
  })
  if (session.orderId !== order.orderId || session.amount !== order.amount) {
    throw new JayPayError('INVALID_RESPONSE', 'JayPay answered a checkout session of another order or amount.', 200)
  }
  return session
}

export async function findSession(jaypay: JayPay, sessionId: string): Promise<CheckoutSession> {
  if (!isSessionId(sessionId)) throw new JayPayError('INVALID_SESSION_ID', 'This is not the id of a checkout session.', null)
  const session = await call(jaypay, 'GET', `/checkout/sessions/${sessionId}`)
  if (session.sessionId !== sessionId) throw new JayPayError('INVALID_RESPONSE', 'JayPay answered another checkout session.', 200)
  return session
}

export function paidFor(session: CheckoutSession, order: { orderId: string; amount: number }): boolean {
  return session.status === 'PAID' && session.orderId === order.orderId && session.amount === order.amount
}

export { webhookIsGenuine, type ReceivedWebhook } from './webhook'
