import { call, parse, postJson, request, ServerError } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

const merchantSchema = z.object({
  merchantId: z.string(),
  feeRateBasisPoints: z.number(),
  merchantStatus: z.string(),
  suspendedAt: z.string().nullish(),
  suspensionReasonCode: z.string().nullish(),
  suspensionReason: z.string().nullish(),
})

const changesSchema = z.object({
  changes: z.array(
    z.object({
      changeId: z.number(),
      term: z.string(),
      valueBefore: z.string().nullable(),
      valueAfter: z.string(),
      reasonCode: z.string(),
      reason: z.string(),
      reference: z.string().nullable(),
      changedBy: z.string(),
      staff: z.string().nullable(),
      changedAt: z.string(),
    }),
  ),
  nextBefore: z.number().nullable(),
})

export type Merchant = z.output<typeof merchantSchema>
export type MerchantChange = z.output<typeof changesSchema>['changes'][number]
export type MerchantTermsChange = {
  merchantId: string
  feeRateBasisPoints: number
  merchantStatus: string
  reasonCode: ReasonCode
  reason: string
  reference: string
}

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

export async function findMerchantChanges(merchantId: string) {
  try {
    return parse(await request('payment', `${merchantPath(merchantId)}/changes`), changesSchema)
  } catch (error) {
    if (error instanceof ServerError && error.status === 404) return null
    throw error
  }
}

export function changeMerchant({ merchantId, feeRateBasisPoints, merchantStatus, reasonCode, reason, reference }: MerchantTermsChange) {
  const terms = { feeRateBasisPoints, merchantStatus, reasonCode, reason }
  return call('payment', merchantPath(merchantId), merchantSchema, {
    ...postJson(reference === '' ? terms : { ...terms, reference }),
    method: 'PUT',
  })
}
