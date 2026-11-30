import { z } from 'zod'

export const registeredBankAccountSchema = z.object({
  registeredBankAccountId: z.string(),
  membershipId: z.string().nullish(),
  bankName: z.string().nullish(),
  bankAccountNumber: z.string().nullish(),
  linkedStatusIsValid: z.boolean(),
})
