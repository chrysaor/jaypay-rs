import { z } from 'zod'
import { reasonCodes, type ReasonCode } from '../api/payout'
import { payoutLimitSchema, type LimitCommand, type PayoutLimit } from '../api/payoutLimit'

export type Doubt = 'MAY_HAVE_CHANGED' | 'NOTHING_CHANGED_YET'

export type Attempt = { command: LimitCommand; seen: PayoutLimit; doubt: Doubt | null }

export type Found = { found: 'attempt'; attempt: Attempt } | { found: 'lapsed'; command: LimitCommand } | { found: 'nothing' }

const keptKey = 'jaypay.settlement.payout-limit-change'
const keptFor = 600_000
const won = z.number().int()
const codes = Object.keys(reasonCodes) as [ReasonCode, ...ReasonCode[]]

const keptSchema = z.strictObject({
  staff: z.string(),
  keptAt: z.number(),
  doubt: z.enum(['MAY_HAVE_CHANGED', 'NOTHING_CHANGED_YET']).nullable(),
  command: z.strictObject({
    commandKey: z.string(),
    merchantId: z.string(),
    expectedMaximum: won.nullable(),
    to: z.union([z.strictObject({ maximum: won }), z.strictObject({ toDefault: z.literal(true) })]),
    reasonCode: z.enum(codes),
    reason: z.string(),
    reference: z.string(),
  }),
  seen: payoutLimitSchema,
})

function read() {
  try {
    const parsed = keptSchema.safeParse(JSON.parse(sessionStorage.getItem(keptKey) ?? 'null'))
    return parsed.success ? parsed.data : null
  } catch {
    return null
  }
}

export function keepForTheSignIn(staff: string, attempt: Attempt) {
  sessionStorage.setItem(keptKey, JSON.stringify({ staff, keptAt: Date.now(), ...attempt }))
}

export function forgetKept() {
  sessionStorage.removeItem(keptKey)
}

export function findKept(staff: string, merchantId: string): Found {
  const kept = read()
  if (kept === null || kept.staff !== staff || kept.command.merchantId !== merchantId) return { found: 'nothing' }
  const age = Date.now() - kept.keptAt
  if (age >= 0 && age <= keptFor) return { found: 'attempt', attempt: { command: kept.command, seen: kept.seen, doubt: kept.doubt } }
  return age > keptFor && kept.doubt === 'MAY_HAVE_CHANGED' ? { found: 'lapsed', command: kept.command } : { found: 'nothing' }
}

export function purgeKept(staff: string) {
  if (sessionStorage.getItem(keptKey) === null) return null
  const kept = read()
  const age = kept === null ? -1 : Date.now() - kept.keptAt
  if (kept?.staff === staff && age >= 0 && age <= keptFor) return keptFor - age
  forgetKept()
  return null
}
