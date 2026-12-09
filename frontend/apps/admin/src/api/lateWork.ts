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

const setAsideSchema = z.object({
  messageId: z.string(),
  requestId: z.string(),
  membershipId: z.string(),
  attempts: z.number(),
  lastError: z.string().nullable(),
  setAsideAt: z.string(),
  ageSeconds: z.number(),
})

const lateWorkSchema = z.object({
  deadlines: z.array(lateDeadlineSchema),
  messages: z.array(lateMessageSchema),
  setAside: z.array(setAsideSchema),
})

export type LateDeadline = z.output<typeof lateDeadlineSchema>
export type LateMessage = z.output<typeof lateMessageSchema>

export function findLateWork() {
  return call('money', '/money/late-work', lateWorkSchema)
}

const actedSchema = z.object({ requestId: z.string(), outcome: z.string() })

export type LateWorkAction = {
  work: { deadlineId: string } | { messageId: string } | { noticeId: string } | { setAsideId: string }
  reasonCode: ReasonCode
  reason: string
  reference: string
}

function pathOf(work: LateWorkAction['work']) {
  if ('deadlineId' in work) return `/money/late-work/deadlines/${encodeURIComponent(work.deadlineId)}/run-again`
  if ('messageId' in work) return `/money/late-work/messages/${encodeURIComponent(work.messageId)}/cancel`
  if ('noticeId' in work) return `/money/late-work/messages/${encodeURIComponent(work.noticeId)}/set-aside`
  return `/money/late-work/set-aside/${encodeURIComponent(work.setAsideId)}/send-again`
}

export function actOnLateWork({ work, reasonCode, reason, reference }: LateWorkAction) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call('money', pathOf(work), actedSchema, postJson(evidence))
}
