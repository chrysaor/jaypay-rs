import { z } from 'zod'

export const paymentSchema = z.object({
  paymentId: z.number(),
  publicId: z.string().nullish(),
  requestId: z.string(),
  requestMembershipId: z.string(),
  franchiseId: z.string(),
  requestPrice: z.number(),
  feeRateBasisPoints: z.number(),
  fee: z.number(),
  payout: z.number(),
  paymentStatus: z.enum(['REQUESTED', 'PAID', 'FAILED', 'SETTLED']),
  confirmation: z.enum(['CONFIRMING', 'RETRYING', 'IN_REVIEW']).nullish(),
  sweepAttempts: z.number().nullish(),
  approvedAt: z.union([z.string(), z.number()]).nullish(),
})

export type Payment = z.output<typeof paymentSchema>

export const madePaymentSchema = paymentSchema.extend({ requestedAt: z.union([z.string(), z.number()]) })

export const paymentHistorySchema = z.object({ payments: z.array(madePaymentSchema), nextBefore: z.string().nullable() })

export type MadePayment = z.output<typeof madePaymentSchema>

export function formatFeeRate(basisPoints: number) {
  return `${String(basisPoints / 100)}%`
}
