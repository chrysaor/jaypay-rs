import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'

const merchantSchema = z.object({
  merchantId: z.string(),
  feeRateBasisPoints: z.number(),
  merchantStatus: z.string(),
})

export type Merchant = z.output<typeof merchantSchema>

function merchantPath(merchantId: string) {
  return `/merchants/${encodeURIComponent(merchantId)}`
}

export async function findMerchant(merchantId: string) {
  try {
    return parse(await request('payment', merchantPath(merchantId)), merchantSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

export function changeMerchant(merchant: Merchant) {
  return call('payment', merchantPath(merchant.merchantId), merchantSchema, {
    ...postJson({ feeRateBasisPoints: merchant.feeRateBasisPoints, merchantStatus: merchant.merchantStatus }),
    method: 'PUT',
  })
}
