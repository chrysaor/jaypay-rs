import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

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

const actedSchema = z.object({ requestId: z.string(), outcome: z.string() })

export type LateWorkAction = {
  work: { deadlineId: string } | { messageId: string }
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function actOnLateWork({ work, reasonCode, reason, reference }: LateWorkAction) {
  const path =
    'deadlineId' in work
      ? `/money/late-work/deadlines/${encodeURIComponent(work.deadlineId)}/run-again`
      : `/money/late-work/messages/${encodeURIComponent(work.messageId)}/cancel`
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('money', path, actedSchema, postJson(evidence))
}
