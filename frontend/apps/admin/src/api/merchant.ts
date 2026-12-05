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

const apiKeySchema = z.object({
  keyId: z.number(),
  prefix: z.string(),
  createdAt: z.string(),
  revokedAt: z.string().nullish(),
})

const issuedApiKeySchema = z.object({ keyId: z.number(), key: z.string(), prefix: z.string() })

export type ApiKey = z.output<typeof apiKeySchema>

export type IssuedApiKey = z.output<typeof issuedApiKeySchema>

function apiKeysPath(merchantId: string) {
  return `${merchantPath(merchantId)}/api-keys`
}

export function findApiKeys(merchantId: string) {
  return call('payment', apiKeysPath(merchantId), z.array(apiKeySchema))
}

export function issueApiKey(merchantId: string) {
  return call('payment', apiKeysPath(merchantId), issuedApiKeySchema, { method: 'POST' })
}

export function revokeApiKey(merchantId: string, keyId: number) {
  return call('payment', `${apiKeysPath(merchantId)}/${String(keyId)}`, apiKeySchema, { method: 'DELETE' })
}
