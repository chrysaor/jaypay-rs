import { z } from 'zod'

export const memberMoneySchema = z.object({
  memberMoneyId: z.string(),
  membershipId: z.string(),
  balance: z.number(),
})

export const topUpSchema = z.object({
  requestId: z.string(),
  amount: z.number(),
  status: z.enum([
    'PENDING',
    'SUCCEEDED',
    'FAILED',
    'ROLLBACK_UNCONFIRMED',
    'CHARGE_REFUSED_BUT_MOVED',
  ]),
  requestedAt: z.union([z.string(), z.number()]),
  refusalCode: z.string().nullish(),
})

export const topUpHistorySchema = z.object({ topUps: z.array(topUpSchema), nextBefore: z.string().nullable() })

export type TopUp = z.output<typeof topUpSchema>
