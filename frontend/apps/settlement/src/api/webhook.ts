import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { Evidence } from './payout'

const deliverySchema = z.object({
  deliveryId: z.number(),
  eventId: z.string(),
  eventType: z.string(),
  refundId: z.number(),
  endpointId: z.number(),
  merchantId: z.string(),
  url: z.string(),
  deliveryStatus: z.string(),
  attempts: z.number(),
  lastStatusCode: z.number().nullable(),
  lastError: z.string().nullable(),
  lastTriedAt: z.string().nullable(),
  nextAttemptAt: z.string().nullable(),
  deliveredAt: z.string().nullable(),
  failedAt: z.string().nullable(),
  createdAt: z.string(),
})

export type Delivery = z.output<typeof deliverySchema>
export type Resend = Evidence & { deliveryId: number }

export function findFailedDeliveries(before: number | null) {
  const page = before === null ? '' : `&before=${String(before)}`
  return call(
    'payment',
    `/settlement/webhook-deliveries?size=50${page}`,
    z.object({ deliveries: z.array(deliverySchema), nextBefore: z.number().nullable() }),
  )
}

export function resendDelivery({ deliveryId, reasonCode, reason, reference }: Resend) {
  const body = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('payment', `/settlement/webhook-deliveries/${String(deliveryId)}/resend`, deliverySchema, postJson(body))
}
