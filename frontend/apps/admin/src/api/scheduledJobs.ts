import { call, postJson, type Service } from '@jaypay/api/client'
import { beforeOf } from '@jaypay/ui/trail'
import { z } from 'zod'
import type { ReasonCode } from './remittanceReview'

export type JobPlace = { service: Service; under: string; label: string }

export const jobPlaces: readonly JobPlace[] = [
  { service: 'wallet', under: '/wallet', label: 'wallet-service' },
  { service: 'remittance', under: '/remittance', label: 'remittance-service' },
  { service: 'payment', under: '/payment', label: 'payment-service' },
  { service: 'money-query', under: '/money/query', label: 'money-query-service' },
  { service: 'banking', under: '/banking', label: 'banking-service' },
  { service: 'money', under: '/money', label: 'money-service' },
]

const changeSchema = z.object({
  changeId: z.number(),
  action: z.string(),
  requestKey: z.string(),
  staff: z.string().nullable(),
  reasonCode: z.string(),
  reason: z.string(),
  reference: z.string().nullable(),
  pausedUntil: z.string().nullable(),
  withdrewChange: z.number().nullable(),
  changedAt: z.string(),
})

const openRunSchema = z.object({
  runId: z.number(),
  startedAt: z.string(),
  startedBy: z.string(),
  movedAt: z.string(),
  stopAskedByChange: z.number().nullable(),
  leasedBy: z.string().nullable(),
  leasedUntil: z.string().nullable(),
})

const lastRunSchema = z.object({
  runId: z.number(),
  startedAt: z.string(),
  endedAt: z.string(),
  startedBy: z.string(),
  result: z.string(),
  stopped: z.boolean(),
  failure: z.string().nullable(),
})

const jobSchema = z.object({
  name: z.string(),
  switchedOn: z.boolean().nullish(),
  periodSeconds: z.number(),
  offsetSeconds: z.number(),
  states: z.array(z.string()),
  readAt: z.string(),
  nextSlotAt: z.string(),
  paused: changeSchema.nullable(),
  runAsked: changeSchema.nullable(),
  openRun: openRunSchema.nullable(),
  lastRun: lastRunSchema.nullish(),
  overdueSlotAt: z.string().nullish(),
})

const jobsSchema = z.object({ jobs: z.array(jobSchema) })
const changesSchema = z.object({ changes: z.array(changeSchema), nextBefore: z.number().nullable() })
const changedSchema = z.object({ change: changeSchema, job: jobSchema })

export type JobChange = z.output<typeof changeSchema>
export type OpenRun = z.output<typeof openRunSchema>
export type LastRun = z.output<typeof lastRunSchema>
export type ScheduledJob = z.output<typeof jobSchema>
export type JobChanged = z.output<typeof changedSchema>

export type JobAsk = { reasonCode: ReasonCode; reason: string; reference: string; requestKey: string }

function pathOf(place: JobPlace, name: string) {
  return `${place.under}/jobs/${encodeURIComponent(name)}`
}

export function findJobs(place: JobPlace) {
  return call(place.service, `${place.under}/jobs`, jobsSchema)
}

export function findJobChanges(place: JobPlace, name: string, before: number | null) {
  return call(place.service, `${pathOf(place, name)}/changes${beforeOf(before)}`, changesSchema)
}

function bodyOf({ reference, ...rest }: JobAsk & { until?: string }) {
  return postJson(reference === '' ? rest : { ...rest, reference })
}

export function pauseJob(place: JobPlace, name: string, ask: JobAsk & { until: string }) {
  return call(place.service, `${pathOf(place, name)}/pause`, changedSchema, bodyOf(ask))
}

export function resumeJob(place: JobPlace, name: string, ask: JobAsk) {
  return call(place.service, `${pathOf(place, name)}/resume`, changedSchema, bodyOf(ask))
}

export function runJobNow(place: JobPlace, name: string, ask: JobAsk) {
  return call(place.service, `${pathOf(place, name)}/run-now`, changedSchema, bodyOf(ask))
}
