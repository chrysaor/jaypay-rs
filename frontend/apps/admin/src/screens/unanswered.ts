import { useSyncExternalStore } from 'react'
import { z } from 'zod'
import { stepSchema, whole } from '../api/checkpoint'

const keptSchema = z.object({
  label: z.string(),
  step: stepSchema,
  asked: z.object({ requestId: z.string(), revision: whole, reason: z.string() }),
  unanswered: z.string().nullable(),
})

export type Kept = z.output<typeof keptSchema>

export type Unanswered = Kept & { sending: boolean }

const notSeen = 'The answer of this step was not seen. Send it again: the same request is taken once.'

const listeners = new Set<() => void>()
const sending = new Set<string>()
let shown: { key: string; value: Unanswered | null } = { key: '', value: null }

function keyOf(username: string) {
  return `jaypay.checkpoint.unanswered.${username}`
}

function keptOf(username: string): Kept | null {
  const raw = sessionStorage.getItem(keyOf(username))
  if (raw === null) return null
  try {
    const parsed = keptSchema.safeParse(JSON.parse(raw))
    return parsed.success ? parsed.data : null
  } catch {
    return null
  }
}

function write(username: string, kept: Kept | null) {
  if (kept === null) sessionStorage.removeItem(keyOf(username))
  else sessionStorage.setItem(keyOf(username), JSON.stringify(kept))
  for (const listener of listeners) listener()
}

function snapshot(username: string): Unanswered | null {
  const raw = sessionStorage.getItem(keyOf(username)) ?? ''
  const kept = keptOf(username)
  const inFlight = kept !== null && sending.has(kept.asked.requestId)
  const key = `${username}|${raw}|${String(inFlight)}`
  if (shown.key !== key) {
    shown = {
      key,
      value:
        kept === null
          ? null
          : { ...kept, sending: inFlight, unanswered: kept.unanswered ?? (inFlight ? null : notSeen) },
    }
  }
  return shown.value
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export function useUnanswered(username: string) {
  return useSyncExternalStore(subscribe, () => snapshot(username))
}

export function sent(username: string, kept: Kept) {
  sending.add(kept.asked.requestId)
  write(username, { label: kept.label, step: kept.step, asked: kept.asked, unanswered: null })
}

export function answered(username: string, requestId: string, unanswered: string | null) {
  sending.delete(requestId)
  const kept = keptOf(username)
  if (kept?.asked.requestId !== requestId) {
    for (const listener of listeners) listener()
    return false
  }
  write(username, unanswered === null ? null : { ...kept, unanswered })
  return true
}
