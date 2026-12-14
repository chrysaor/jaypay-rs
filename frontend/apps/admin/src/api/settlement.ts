import { call } from '@jaypay/api/client'
import { paymentSchema } from '@jaypay/api/payment'
import { z } from 'zod'

const awaitingSchema = z.object({ payments: z.array(paymentSchema), nextAfter: z.string().nullable(), total: z.number() })

export function findAwaitingSettlement(after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call('payment', `/payment/normal-status?size=50${from}`, awaitingSchema)
}
