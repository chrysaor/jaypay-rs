import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const checkoutSchema = z.object({
  sessionId: z.string(),
  merchantId: z.string(),
  orderId: z.string(),
  orderName: z.string(),
  amount: z.number(),
  returnUrl: z.string(),
  status: z.enum(['OPEN', 'PAID', 'FAILED', 'EXPIRED']),
  paymentId: z.number().nullish(),
  paymentPublicId: z.string().nullish(),
  expiresAt: z.string(),
})

export type Checkout = z.output<typeof checkoutSchema>

const sessionIdShape = /^cs_[0-9a-f]{32}$/

function checkoutPath(sessionId: string) {
  return `/payment/checkout/${encodeURIComponent(sessionId)}`
}

export async function findCheckout(sessionId: string) {
  if (!sessionIdShape.test(sessionId)) return null
  try {
    return parse(await request('payment', checkoutPath(sessionId)), checkoutSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

export function approveCheckout(sessionId: string, membershipId: string) {
  return call('payment', `${checkoutPath(sessionId)}/approve`, checkoutSchema, postJson({ membershipId }))
}
