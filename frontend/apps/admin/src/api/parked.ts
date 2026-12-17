import { call, postJson } from '@jaypay/api/client'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

export const parkedPlaces = {
  'money-query': { path: '/money/query/parked-records', reader: 'money-query-service' },
  'event-flow': { path: '/flows/parked-records', reader: 'event-flow-service' },
} as const

export type ParkedPlace = keyof typeof parkedPlaces

const parkedRecordSchema = z.object({
  topic: z.string(),
  partition: z.number(),
  offset: z.number(),
  value: z.string(),
  error: z.string(),
  tries: z.number(),
  parkedAt: z.string(),
})

export type ParkedRecord = z.infer<typeof parkedRecordSchema>

export function findParkedRecords(place: ParkedPlace, after: string | null) {
  const from = after === null ? '' : `&after=${encodeURIComponent(after)}`
  return call(
    place,
    `${parkedPlaces[place].path}?size=50${from}`,
    z.object({ records: z.array(parkedRecordSchema), nextAfter: z.string().nullable(), total: z.number() }),
  )
}

export type ParkedRecordEnding = {
  place: ParkedPlace
  ending: 'process-again' | 'close'
  topic: string
  partition: number
  offset: number
  reasonCode: ReasonCode
  reason: string
  reference: string
}

export function endParkedRecord({ place, ending, topic, partition, offset, reasonCode, reason, reference }: ParkedRecordEnding) {
  const evidence = reference === '' ? { reasonCode, reason } : { reasonCode, reason, reference }
  return call(
    place,
    `${parkedPlaces[place].path}/${encodeURIComponent(topic)}/${String(partition)}/${String(offset)}/${ending}`,
    z.object({ topic: z.string(), partition: z.number(), offset: z.number(), endedHow: z.string(), endedBy: z.string() }),
    postJson(evidence),
  )
}
