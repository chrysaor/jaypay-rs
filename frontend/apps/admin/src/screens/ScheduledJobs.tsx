import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime } from '@jaypay/ui/format'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import type { Tone } from '@jaypay/ui/tones'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link } from 'react-router'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import {
  findJobChanges,
  findJobs,
  jobPlaces,
  pauseJob,
  resumeJob,
  runJobNow,
  type JobAsk,
  type JobChange,
  type JobChanged,
  type JobPlace,
  type LastRun,
  type ScheduledJob,
} from '../api/scheduledJobs'
import { useAccess } from '../permissions'

const key = 'scheduled-jobs'
const readEvery = 15_000

type Known = {
  title: string
  subject: string
  passes: string | null
  job: string
  again: string
  startsARun: string
  beforeARun: string | null
  whenStalled: string
  whenOverdue: string
  beforeAPause: readonly string[]
}

function checkOf(title: string, subject: string, compared: string, passes: string | null): Known {
  return {
    title,
    subject,
    passes,
    job: 'the check',
    again: 'compare',
    startsARun: 'The next look of a worker starts it, a minute later at most',
    beforeARun: null,
    whenStalled: 'A pass that waits for the ledger reads the same: read the passes of this check and the log of its worker.',
    whenOverdue: 'Read the log of the worker of this check. Run now asks for a pass.',
    beforeAPause: [
      `While the check is paused, nothing compares ${compared} with the ledger, so a difference stays unseen until a pass runs again.`,
      'After two hours without a pass that ended, the alert of this check fires, and the pause does not silence it. Name the pause in the incident.',
      'The pause holds no payout to a merchant, no top-up and no payment back. It stops this check and nothing else.',
      'A pass the pause stopped does not come back with the resume. The next pass goes on from where it got to.',
    ],
  }
}

const known: Record<string, Known> = {
  'check-top-ups-against-the-ledger': checkOf('Check of the top-ups against the ledger', 'the check of the top-ups', 'the top-ups', '/top-up-ledger-check'),
  'check-remittances-against-the-ledger': checkOf(
    'Check of the remittances against the ledger',
    'the check of the remittances',
    'the remittances',
    '/remittance-ledger-check',
  ),
  'check-payments-against-the-ledger': checkOf(
    'Check of the payments against the ledger',
    'the check of the payments',
    'the payments and the refunds',
    '/payment-ledger-check',
  ),
  'forget-handled-recharges': {
    title: 'Deletion of the old records of counted top-ups',
    subject: 'the deletion of the old records of counted top-ups',
    passes: null,
    job: 'the job',
    again: 'delete',
    startsARun: 'The next wake of its CronJob starts it, up to an hour later, or the service within a minute where it starts the job itself',
    beforeARun:
      'In a cluster the CronJob of this job starts the run at its next wake, minute 5 of the next hour at the latest, so up to an hour from now. Where the service starts the job itself, as in Compose, it begins within a minute.',
    whenStalled: 'The next start of the job takes it up: read the log of the last pod of its CronJob, or of the service where no CronJob runs.',
    whenOverdue: 'In a cluster read the CronJob of this job and the events of its last Job. Where the service starts the job itself, read its log.',
    beforeAPause: [
      'While the deletion is paused, the records that say which top-ups were counted stay past their 30 days, and the table grows. No total changes.',
      'No alert fires for a deletion that is paused. This page shows the pause until it ends.',
      'The pause holds no payout to a merchant, no top-up and no payment back. It stops this deletion and nothing else.',
      'A pass the pause stopped does not come back with the resume. The pass of the next hour deletes what it left.',
    ],
  },
  'tell-of-confirmed-bank-accounts': {
    title: 'Notices of confirmed bank accounts',
    subject: 'the notices of confirmed bank accounts',
    passes: null,
    job: 'the job',
    again: 'tell membership-service',
    startsARun: 'The next look of banking-service starts it, a minute later at most',
    beforeARun: null,
    whenStalled: 'Read the log of banking-service, and whether membership-service answers.',
    whenOverdue: 'Read the log of banking-service. Run now asks for a pass.',
    beforeAPause: [
      'A registration of a bank account still tells membership-service by itself. While the job is paused, a member whose notice was lost stays not valid and can use nothing until the job runs again.',
      'The job tells of the last 24 hours. After a longer pause it does not tell of the registrations before that, and a member whose notice was lost registers the account again.',
      'No alert fires for a job that is paused. This page shows the pause until it ends.',
      'The pause holds no registration, no payout to a merchant, no top-up and no payment back. It stops this job and nothing else.',
    ],
  },
  'post-the-payments-of-batches': {
    title: 'Payments of the payout batches',
    subject: 'the payments of the payout batches',
    passes: null,
    job: 'the job',
    again: 'post the payments',
    startsARun: 'The next look of a worker starts it, a few seconds later',
    beforeARun: null,
    whenStalled: 'Read the log of money-service-jobs. The next look of a worker takes the run up.',
    whenOverdue: 'Read the log of money-service-jobs. Run now asks for a run.',
    beforeAPause: [
      'The money the bank moved is booked all the same. While the job is paused, no payment of a batch is confirmed, taken back or released for the next one.',
      'A merchant whose batch waits gets no next payout until the job ran again and its batch is done. Each other merchant is paid as before.',
      'No alert fires for a job that is paused. This page shows the pause until it ends.',
      'A run the pause stopped does not come back with the resume. The next run goes on after the last payment that was written.',
    ],
  },
  'pay-merchants-by-batch': {
    title: 'Payouts of the merchants by batch',
    subject: 'the payouts of the merchants by batch',
    passes: '/payout-batches',
    job: 'the job',
    again: 'pay',
    startsARun: 'The next look of payment-service starts it, a few seconds later',
    beforeARun: 'A run before 9:00 on a banking day, or on a day the banks are closed, only follows the batches there are. It sends no money twice.',
    whenStalled: 'Read the log of payment-service. Another instance takes the run up, 6 minutes later at most.',
    whenOverdue: 'Read the log of payment-service. Run now asks for a run.',
    beforeAPause: [
      'While the job is paused, no merchant is paid, and no payment of a batch the bank paid is settled.',
      'A transfer that is at the bank already goes on. The ledger still books what the bank did with it.',
      'Merchants that were not paid stay on the Payout batches page with the reason of the last run. The first run after the pause pays what waited.',
      'No alert fires for a job that is paused. This page shows the pause until it ends.',
    ],
  },
}

function knownOf(name: string): Known {
  return known[name] ?? checkOf(name, `the job ${name}`, 'its records', null)
}

const states: Record<string, { label: string; tone: Tone }> = {
  PAUSED: { label: 'Paused', tone: 'warn' },
  STOPPING: { label: 'Stopping', tone: 'warn' },
  RUNNING: { label: 'Running', tone: 'ok' },
  WAITING: { label: 'Between two turns', tone: 'ok' },
  STALLED: { label: 'Not moving', tone: 'danger' },
  RUN_ASKED: { label: 'Run asked for', tone: 'ok' },
  OVERDUE: { label: 'Overdue', tone: 'danger' },
  IDLE: { label: 'Waits for its slot', tone: 'off' },
}

const stoppedBeforeItsEnd = { label: 'Stopped before its end', tone: 'warn' } as const

const results: Record<string, { label: string; tone: Tone }> = {
  PASS: { label: 'Agreed with the ledger', tone: 'ok' },
  MISMATCH: { label: 'Found a difference', tone: 'danger' },
  INCOMPLETE: { label: 'Not complete', tone: 'warn' },
  DONE: { label: 'Done', tone: 'ok' },
  STOPPED: stoppedBeforeItsEnd,
  FAILED: { label: 'Failed', tone: 'danger' },
}

function many(count: number, unit: string) {
  return `${String(count)} ${unit}${count === 1 ? '' : 's'}`
}

function lateAfter({ periodSeconds }: ScheduledJob) {
  const seconds = Math.min(600, periodSeconds / 2)
  return seconds < 60 ? many(seconds, 'second') : many(Math.floor(seconds / 60), 'minute')
}

function tookOf(run: LastRun) {
  const seconds = Math.floor((Date.parse(run.endedAt) - Date.parse(run.startedAt)) / 1000)
  if (!Number.isFinite(seconds) || seconds < 0) return null
  if (seconds < 1) return 'less than a second'
  if (seconds < 60) return many(seconds, 'second')
  const [hours, minutes] = [Math.floor(seconds / 3600), Math.floor((seconds % 3600) / 60)]
  const parts = hours === 0 ? [many(minutes, 'minute'), many(seconds % 60, 'second')] : [many(hours, 'hour'), many(minutes, 'minute')]
  return parts.filter((part) => !part.startsWith('0 ')).join(' ')
}

function lastOf(run: LastRun) {
  const took = tookOf(run)
  const by = run.startedBy === 'STAFF' ? 'a staff member' : 'the timer'
  const stopped = run.stopped ? ' A pause or the end of its process stopped it, and it is not complete.' : ''
  const failed = run.failure === null ? '' : ` It failed: ${run.failure}`
  return `Pass ${String(run.runId)}, started ${formatDateTime(run.startedAt)} by ${by}, ended ${formatDateTime(run.endedAt)}${took === null ? '' : ` after ${took}`}.${stopped}${failed}`
}

function scheduleOf(job: ScheduledJob) {
  if (job.periodSeconds === 3600 && job.offsetSeconds % 60 === 0) return `every hour at minute ${String(job.offsetSeconds / 60)}`
  if (job.periodSeconds % 60 === 0 && job.offsetSeconds === 0) return `every ${many(job.periodSeconds / 60, 'minute')}`
  return `every ${String(job.periodSeconds)} seconds, ${String(job.offsetSeconds)} seconds into each`
}

function whyOf(change: JobChange) {
  const reference = change.reference === null ? '' : `, reference ${change.reference}`
  return `${wordsOf(reasonCodes, change.reasonCode)}: ${change.reason}${reference}`
}

function whoOf(change: JobChange) {
  return change.staff ?? 'A staff member who is not named'
}

function saidOf(job: ScheduledJob, state: string) {
  const { openRun: run, paused, runAsked } = job
  const pass =
    run === null ? '' : `Pass ${String(run.runId)}, started ${formatDateTime(run.startedAt)} by ${run.startedBy === 'STAFF' ? 'a staff member' : 'the timer'},`
  switch (state) {
    case 'IDLE':
      return `The next pass starts in the slot that begins ${formatDateTime(job.nextSlotAt)}.`
    case 'RUN_ASKED':
      return runAsked === null
        ? null
        : `${whoOf(runAsked)} asked for a pass ${formatDateTime(runAsked.changedAt)}: ${whyOf(runAsked)}. ${knownOf(job.name).startsARun}.`
    case 'OVERDUE':
      return `No pass started in the slot ${
        job.overdueSlotAt == null ? 'of now' : `that began ${formatDateTime(job.overdueSlotAt)}`
      }, and a pass starts within ${lateAfter(job)} of its slot. ${knownOf(job.name).whenOverdue}`
    case 'RUNNING':
      return run === null ? null : `${pass} runs. ${run.leasedBy ?? 'An instance'} holds it until ${formatDateTime(run.leasedUntil)}.`
    case 'WAITING':
      return run === null ? null : `${pass} is open and no instance holds it now, as between two turns. It last moved ${formatDateTime(run.movedAt)}.`
    case 'STALLED':
      return run === null
        ? null
        : `${pass} has not moved since ${formatDateTime(run.movedAt)}. ${knownOf(job.name).whenStalled}`
    case 'STOPPING':
      return run === null
        ? null
        : `${pass} was asked to stop. It ends as not complete after the step it is in.${paused === null ? ' No run can be asked for before it ended.' : ''}`
    case 'PAUSED':
      return paused === null
        ? null
        : `Paused until ${formatDateTime(paused.pausedUntil)} by ${paused.staff ?? 'a staff member who is not named'}, ${formatDateTime(paused.changedAt)}: ${whyOf(paused)}. No pass starts before then, and the pause ends by itself.`
    default:
      return null
  }
}

type Action = 'PAUSE' | 'RESUME' | 'RUN_NOW'

type Sent = JobAsk & { until?: string }

const acts: Record<Action, { button: string; noun: string; send: string; sends: (place: JobPlace, name: string, sent: Sent) => Promise<JobChanged> }> = {
  PAUSE: {
    button: 'Pause',
    noun: 'the pause',
    send: 'Send the pause',
    sends: (place, name, sent) => pauseJob(place, name, { ...sent, until: sent.until ?? '' }),
  },
  RESUME: { button: 'Resume', noun: 'the resume', send: 'Send the resume', sends: resumeJob },
  RUN_NOW: { button: 'Run now', noun: 'the run', send: 'Ask for the run', sends: runJobNow },
}

function doneOf(action: Action, { subject, job, again, startsARun }: Known, { change }: JobChanged) {
  const as = `as change ${String(change.changeId)}`
  const now = `What ${job} does now is shown above.`
  switch (action) {
    case 'PAUSE':
      return `The server kept the pause of ${subject} until ${formatDateTime(change.pausedUntil)} ${as}. A pass that was open ends as not complete after the step it is in.${
        change.withdrewChange === null ? '' : ` The run asked for by change ${String(change.withdrewChange)} is withdrawn.`
      } ${now}`
    case 'RESUME':
      return `The server kept the resume of ${subject} ${as}. A pass the pause stopped does not come back, and its slot gets no second pass by the timer. Press Run now to ${again} now. ${now}`
    case 'RUN_NOW':
      return `The server kept the request for a run of ${subject} ${as}. ${startsARun}, unless a pause withdraws it. ${now}`
  }
}

const refusals: Record<string, string> = {
  PAUSE_TOO_LONG:
    'The end of a pause has to be later than now and at most seven days from now, by the clock of the server, so nothing was paused. Give another end.',
  INVALID_PAUSE_UNTIL: 'The server could not read the end of the pause, so nothing was paused. Give a date and a time.',
  JOB_PAUSED: 'A pause is in force, so nothing changed. The page shows who paused the job and until when. Resume it before you ask for a run.',
  JOB_RUNNING: 'A pass is open, so no run was asked for. A pass a pause stopped stays open until its step ended: ask again a minute later.',
  JOB_NOT_PAUSED: 'No pause is in force, also when its end has passed, so there was nothing to resume.',
  REQUEST_KEY_REUSED: 'The server keeps another request under the key of this one, so nothing changed. Send it again: it goes with a new key.',
}

const notKnown =
  'No answer says what happened, so it is not known whether the server kept this. Send the same request again: the server keeps it once and answers what it kept.'

function refused(error: Error): error is ServerError {
  return error instanceof ServerError && error.status < 500
}

function meaningOf(error: Error, place: JobPlace) {
  if (!refused(error)) return notKnown
  const said = refusals[error.code ?? '']
  if (said !== undefined) return said
  if (error.code === 'JOB_NOT_FOUND') return `${place.label} does not know this job, so nothing changed. Refresh the page.`
  if (error.status === 403) return 'Your account may not do this, so nothing changed. Sign in again, or ask an admin.'
  return `Nothing changed. ${error.message}`
}

function utcOf(until: string) {
  return until.length === 16 ? `${until}:00Z` : `${until}Z`
}

type ActProps = { place: JobPlace; job: ScheduledJob; action: Action; onDone: (message: string) => void; onClosed: () => void }

function JobAct({ place, job, action, onDone, onClosed }: ActProps) {
  const queryClient = useQueryClient()
  const about = knownOf(job.name)
  const { subject } = about
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT')
  const [until, setUntil] = useState('')
  const [unanswered, setUnanswered] = useState<Sent | null>(null)
  const [refusal, setRefusal] = useState<Error | null>(null)
  const act = acts[action]
  const send = useMutation({
    mutationFn: (sent: Sent) => act.sends(place, job.name, sent),
    onMutate: () => {
      setRefusal(null)
    },
    onSuccess: (changed) => {
      onDone(doneOf(action, about, changed))
    },
    onError: (error, sent) => {
      setUnanswered(refused(error) ? null : sent)
      setRefusal(new Error(meaningOf(error, place)))
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: [key, place.service] })
    },
  })
  const complete = evidence.given && (action !== 'PAUSE' || until !== '')
  return (
    <div className="stack">
      {action === 'PAUSE' && job.paused !== null ? (
        <p>
          {`${about.job === 'the check' ? 'The check' : 'The job'} is paused until ${formatDateTime(job.paused.pausedUntil)}. The end you give takes the place of that one, and ${about.job} stays paused in between.`}
        </p>
      ) : null}
      {action === 'RUN_NOW' && about.beforeARun !== null ? <p className="notice notice-info">{about.beforeARun}</p> : null}
      {action === 'PAUSE' ? (
        <div className="notice notice-info">
          Before you pause {subject}:
          <ul>
            {about.beforeAPause.map((said) => (
              <li key={said}>{said}</li>
            ))}
          </ul>
        </div>
      ) : null}
      <fieldset className="stack" disabled={unanswered !== null || send.isPending}>
        <EvidenceFields subject={`${act.noun} of ${subject}`} codes={reasonCodes} evidence={evidence} />
        {action === 'PAUSE' ? (
          <label>
            Pause {subject} until (UTC)
            <input
              type="datetime-local"
              value={until}
              onChange={(event) => {
                setUntil(event.target.value)
              }}
            />
          </label>
        ) : null}
      </fieldset>
      {action === 'PAUSE' && until !== '' ? <p className="summary">The pause would end {formatDateTime(utcOf(until))}.</p> : null}
      <div className="toolbar">
        <button
          type="button"
          disabled={send.isPending || (unanswered === null && !complete)}
          onClick={() => {
            send.mutate(
              unanswered ?? {
                ...evidence.taken(),
                requestKey: crypto.randomUUID(),
                ...(action === 'PAUSE' ? { until: utcOf(until) } : {}),
              },
            )
          }}
        >
          {unanswered === null ? act.send : 'Send the same request again'}
        </button>
        <button type="button" disabled={send.isPending} onClick={onClosed}>
          Cancel
        </button>
      </div>
      <ErrorNotice error={refusal} />
    </div>
  )
}

const changed: Record<string, string> = { RESUME: 'Resumed', RUN_NOW: 'Asked for a run' }

function whatOf(change: JobChange) {
  if (change.action !== 'PAUSE') return wordsOf(changed, change.action)
  const withdrew = change.withdrewChange === null ? '' : `, and withdrew the run asked for by change ${String(change.withdrewChange)}`
  return `Paused until ${formatDateTime(change.pausedUntil)}${withdrew}`
}

function Changes({ place, job }: { place: JobPlace; job: ScheduledJob }) {
  const trail = useTrail(`${place.service}.${job.name}`)
  const listed = useQuery({
    queryKey: [key, place.service, 'changes', job.name, trail.before],
    queryFn: () => findJobChanges(place, job.name, trail.before),
    placeholderData: keepPreviousData,
    refetchInterval: readEvery,
  })
  const changes = listed.data?.changes ?? []
  const { subject } = knownOf(job.name)
  return (
    <>
      <h3>What staff did</h3>
      <ErrorNotice error={listed.error} />
      {listed.data && changes.length === 0 ? <p className="empty">No staff member paused, resumed or asked for a run yet.</p> : null}
      {changes.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Change</th>
                <th>When</th>
                <th>What</th>
                <th>Staff</th>
                <th>Reason</th>
              </tr>
            </thead>
            <tbody>
              {changes.map((change) => (
                <tr key={change.changeId}>
                  <td>{change.changeId}</td>
                  <td>{formatDateTime(change.changedAt)}</td>
                  <td>{whatOf(change)}</td>
                  <td>{change.staff ?? 'Not named'}</td>
                  <td className="evidence">{whyOf(change)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <CursorPager trail={trail} nextBefore={listed.data?.nextBefore} busy={listed.isFetching} label={`Pages of what staff did with ${subject}`} />
    </>
  )
}

function JobCard({ place, job }: { place: JobPlace; job: ScheduledJob }) {
  const access = useAccess()
  const [open, setOpen] = useState<Action | null>(null)
  const [done, setDone] = useState<string | null>(null)
  const { title, subject, passes } = knownOf(job.name)
  const paused = job.paused !== null
  const last = job.lastRun
  const ended = last?.stopped === true ? stoppedBeforeItsEnd : results[last?.result ?? '']
  const offered: Action[] = [
    ...(access.runJobs && paused ? (['RESUME'] as const) : []),
    ...(access.pauseJobs ? (['PAUSE'] as const) : []),
    ...(access.runJobs && !paused && job.openRun === null && job.runAsked === null ? (['RUN_NOW'] as const) : []),
  ]
  return (
    <section aria-label={title} className="card job">
      <h2>{title}</h2>
      <p className="summary">{`${place.label}, ${scheduleOf(job)}`}</p>
      <ul className="badges" aria-label={`States of ${subject}`}>
        {job.switchedOn === false ? (
          <li>
            <StatusBadge tone="off">Switched off</StatusBadge>
          </li>
        ) : null}
        {job.states.map((state) => (
          <li key={state}>
            <StatusBadge tone={states[state]?.tone}>{states[state]?.label ?? state}</StatusBadge>
          </li>
        ))}
      </ul>
      {job.switchedOn === false ? (
        <p className="notice notice-info">
          {`The configuration of ${place.label} switches this job off. Its runs still follow the batches that were made before, and they pay no merchant. Run now does not change that.`}
        </p>
      ) : null}
      {job.states.map((state) => {
        const said = saidOf(job, state)
        return said === null ? null : <p key={state}>{said}</p>
      })}
      <dl className="facts">
        <dt>Next slot begins</dt>
        <dd>{formatDateTime(job.nextSlotAt)}</dd>
        {last === undefined ? null : (
          <>
            <dt>Last pass that ended</dt>
            <dd>
              {last === null ? (
                'No pass has ended yet.'
              ) : (
                <>
                  <StatusBadge tone={ended?.tone}>{ended?.label ?? last.result}</StatusBadge> {lastOf(last)}
                </>
              )}
            </dd>
          </>
        )}
        <dt>Read at</dt>
        <dd>{formatDateTime(job.readAt)}</dd>
      </dl>
      {passes === null ? null : (
        <p>
          <Link to={passes}>{passes === '/payout-batches' ? 'Payout batches' : 'Passes of this check'}</Link>
        </p>
      )}
      {done === null ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      {open === null ? (
        offered.length === 0 ? null : (
          <div className="toolbar">
            {offered.map((action) => (
              <button
                key={action}
                type="button"
                onClick={() => {
                  setDone(null)
                  setOpen(action)
                }}
              >
                {action === 'PAUSE' && paused ? 'Change the end' : acts[action].button}
              </button>
            ))}
          </div>
        )
      ) : (
        <JobAct
          place={place}
          job={job}
          action={open}
          onDone={(message) => {
            setOpen(null)
            setDone(message)
          }}
          onClosed={() => {
            setOpen(null)
          }}
        />
      )}
      <Changes place={place} job={job} />
    </section>
  )
}

function JobsOf({ place }: { place: JobPlace }) {
  const listed = useQuery({ queryKey: [key, place.service, 'jobs'], queryFn: () => findJobs(place), refetchInterval: readEvery })
  return (
    <>
      {listed.error ? (
        <section aria-label={`Jobs of ${place.label}`}>
          <h2>Jobs of {place.label}</h2>
          <ErrorNotice error={listed.error} />
          <p className="summary">
            {`The jobs of ${place.label} could not be read. What the other services answered is shown, and this page asks again every ${String(readEvery / 1000)} seconds.`}
          </p>
        </section>
      ) : null}
      {(listed.data?.jobs ?? []).map((job) => (
        <JobCard key={job.name} place={place} job={job} />
      ))}
    </>
  )
}

export function ScheduledJobs() {
  return (
    <>
      <h1>Scheduled jobs</h1>
      <p className="summary">
        The jobs that a timer starts in each service: what each does now, when its next slot begins, and what staff did with it. A pause
        stops a job until a time an admin gives, at most seven days later. An operator resumes it or asks for a pass now. Each needs a
        reason, and the service keeps who did it.
      </p>
      {jobPlaces.map((place) => (
        <JobsOf key={place.service} place={place} />
      ))}
    </>
  )
}
