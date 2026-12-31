import { ServerError } from '@jaypay/api/client'
import { z } from 'zod'

export const payoutAccountSchema = z.object({
  accountId: z.string(),
  revision: z.number().int(),
  bankName: z.string(),
  bankAccountNumber: z.string(),
  designatedAt: z.string(),
  eligibleAt: z.string(),
})

const keptAccountSchema = z.object({ payoutAccount: payoutAccountSchema })

const switchedOffSchema = z.object({
  error: z.literal('Not Found'),
  path: z.string().regex(/^\/banking\/payout-accounts\/[0-9]+$/),
})

export type PayoutAccountDetail = z.output<typeof payoutAccountSchema>

export function keptAccountOf(error: ServerError): PayoutAccountDetail | null {
  const told = keptAccountSchema.safeParse(error.body)
  return told.success ? told.data.payoutAccount : null
}

export function payoutAccountsAreSwitchedOff(error: unknown) {
  return error instanceof ServerError && error.status === 404 && switchedOffSchema.safeParse(error.body).success
}
