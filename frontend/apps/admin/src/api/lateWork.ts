import { call } from '@jaypay/api/client'
import { z } from 'zod'

const lateDeadlineSchema = z.object({
  deadlineId: z.string(),
  requestId: z.string().nullable(),
  kind: z.string(),
  attempts: z.number(),
  lastError: z.string().nullable(),
  dueAt: z.string(),
  ageSeconds: z.number(),
  failed: z.boolean(),
})

const lateMessageSchema = z.object({
  messageId: z.string(),
  requestId: z.string().nullable(),
  kind: z.string(),
  attempts: z.number(),
  lastError: z.string().nullable(),
  publishedAt: z.string(),
  ageSeconds: z.number(),
})

const lateWorkSchema = z.object({
  deadlines: z.array(lateDeadlineSchema),
  messages: z.array(lateMessageSchema),
})

export type LateDeadline = z.output<typeof lateDeadlineSchema>
export type LateMessage = z.output<typeof lateMessageSchema>

export function findLateWork() {
  return call('money', '/money/late-work', lateWorkSchema)
}
