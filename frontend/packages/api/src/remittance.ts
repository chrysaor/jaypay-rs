import { z } from 'zod'

export const remittanceSchema = z.object({
  remittanceId: z.string(),
  requestId: z.string(),
  fromMembershipId: z.string(),
  remittanceType: z.number(),
  toMembershipId: z.string().nullish(),
  toBankName: z.string().nullish(),
  toBankAccountNumber: z.string().nullish(),
  amount: z.number(),
  remittanceStatus: z.enum(['REQUESTED', 'DEBITED', 'TRANSFERRING', 'COMPLETED', 'FAILED', 'REFUNDING', 'REFUNDED', 'REFUND_CLOSED']),
  requestedAt: z.union([z.string(), z.number()]),
})

export type Remittance = z.output<typeof remittanceSchema>

export const remittanceHistorySchema = z.object({ remittances: z.array(remittanceSchema), nextBefore: z.string().nullable() })
