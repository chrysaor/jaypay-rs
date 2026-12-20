import { z } from 'zod'
import { stepSchema, whole } from '../api/checkpoint'

const unansweredSchema = z.object({
  label: z.string(),
  step: stepSchema,
  asked: z.object({ requestId: z.string(), revision: whole, reason: z.string() }),
})

export type UnansweredStep = z.output<typeof unansweredSchema>

function unansweredKey(username: string) {
  return `jaypay.checkpoint.unanswered.${username}`
}

export function unansweredOf(username: string): UnansweredStep | null {
  const parsed = unansweredSchema.safeParse(JSON.parse(sessionStorage.getItem(unansweredKey(username)) ?? 'null'))
  return parsed.success ? parsed.data : null
}

export function keepUnanswered(username: string, step: UnansweredStep | null) {
  if (step === null) sessionStorage.removeItem(unansweredKey(username))
  else sessionStorage.setItem(unansweredKey(username), JSON.stringify(step))
}
