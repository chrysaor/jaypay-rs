import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { createContext, useContext, useState, type ReactNode } from 'react'
import {
  findCheckpoint,
  findOwedWorks,
  takeCheckpointStep,
  type CheckpointStep,
  type Finding,
  type OwedWork,
  type Sums,
} from '../api/checkpoint'
import { useStaff } from '../session'
import { answered, sent, useUnanswered, type Kept } from './unanswered'
import { useAccess } from '../permissions'

const queryKey = ['bank-statement', 'balance', 'checkpoint']

const eligibilities: Record<string, string> = {
  VERIFIED: 'Verified',
  UNVERIFIED: 'Not verified yet',
  VERIFICATION_FAILED: 'Verification failed',
  SUM_MISMATCH: 'Quarantined: its sums did not match the ledger',
  REBUILD_PENDING: 'Waiting for its first root',
  INTEGRITY_FINDING: 'An integrity incident is open',
  WATERMARK_REGRESSED: 'History stopped: the ledger went back past the checkpoint',
  GENERATION_UNKNOWN: 'History stopped: the writer of the ledger could not be told',
}

const blockerLabels: Record<string, string> = {
  HISTORY_STOPPED: 'The history is stopped. An admin restarts it.',
  FINDINGS_UNSETTLED: 'Integrity findings wait for a person.',
  LINES_UNSEEN: 'Lines changed after posting were not all read yet.',
  READS_DIFFER: 'Two complete reads of the candidate differ. An admin disposes of them.',
  QUARANTINED: 'The head is quarantined and is being repaired.',
  CANDIDATE_WAITS_FOR_APPROVAL: 'A confirmed candidate waits for an operator to approve it.',
  VERIFICATION_OWED: 'The head owes a verification, which runs on its own.',
  HEAD_NOT_VERIFIED: 'The head is not verified yet.',
  VERIFICATION_FAILED: 'The last verification of the head failed.',
}

const categories: [keyof Sums, string, boolean][] = [
  ['openings', 'Openings', true],
  ['remittances', 'Remittances', true],
  ['payouts', 'Payouts', true],
  ['other', 'Other', true],
  ['rechargesHeld', 'Recharges held', true],
  ['entries', 'Entries', false],
  ['lines', 'Lines', false],
]

const refusals: Record<string, string> = {
  STATE_MOVED: 'The state moved since you read it. It is shown again: read it and decide again.',
  CHECKPOINT_SUPERSEDED: 'The payout control took over the checkpoint. Nothing changed.',
}

function figure(sums: Sums | null | undefined, key: keyof Sums, money: boolean) {
  if (sums === null || sums === undefined) return '-'
  return money ? formatWon(sums[key]) : String(sums[key])
}


type Steps = { take: (label: string, step: CheckpointStep, revision: number, reason: string) => void; blocked: boolean }

const StepsOfTheSection = createContext<Steps>({ take: () => undefined, blocked: true })

function StepForm({
  label,
  subject,
  revision,
  step,
  ready,
  children,
}: {
  label: string
  subject: string
  revision: number
  step: CheckpointStep | null
  ready: boolean
  children?: ReactNode
}) {
  const { take, blocked } = useContext(StepsOfTheSection)
  const [reason, setReason] = useState('')
  return (
    <form
      className="card stack"
      onSubmit={(event) => {
        event.preventDefault()
        if (step !== null && reason.trim() !== '') take(label, step, revision, reason.trim())
      }}
    >
      <fieldset className="stack" disabled={blocked}>
        {children}
        <label>
          Reason for {subject}
          <textarea
            value={reason}
            maxLength={1000}
            onChange={(event) => {
              setReason(event.target.value)
            }}
          />
        </label>
      </fieldset>
      <div className="toolbar">
        <button className="primary" disabled={blocked || !ready || reason.trim() === '' || step === null}>
          {label}
        </button>
      </div>
    </form>
  )
}

function Values({ state }: { state: NonNullable<Awaited<ReturnType<typeof findCheckpoint>>> }) {
  const reads = state.repair?.reads ?? []
  const candidate = state.repair?.candidate ?? null
  return (
    <table>
      <thead>
        <tr>
          <th>Category</th>
          <th>Head {state.head === null ? '' : String(state.head.checkpointId)}</th>
          {reads.map((read) => (
            <th key={read.ordinal}>Read {read.ordinal}</th>
          ))}
          <th>Proposed</th>
        </tr>
      </thead>
      <tbody>
        {categories.map(([key, name, money]) => (
          <tr key={key}>
            <td>{name}</td>
            <td>{figure(state.head?.summed, key, money)}</td>
            {reads.map((read) => (
              <td key={read.ordinal}>{figure(read.summed, key, money)}</td>
            ))}
            <td>{figure(candidate?.summed, key, money)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}

function Scans({ state }: { state: NonNullable<Awaited<ReturnType<typeof findCheckpoint>>> }) {
  const repair = state.repair
  if (repair === null) return <p className="empty">No repair is open.</p>
  return (
    <>
      <p>
        Repair {repair.repairId} is {repair.state.toLowerCase().replaceAll('_', ' ')}
        {repair.scope === null ? '' : `, from ${repair.scope === 'ROOT' ? 'the root' : `step ${String(repair.earliestInvalidCheckpointId ?? '-')}`}`}
        {repair.lastFailure === null ? '' : `. Last failure: ${repair.lastFailure}`}.
      </p>
      {repair.reads.length === 0 ? null : (
        <table>
          <thead>
            <tr>
              <th>Read</th>
              <th>Complete</th>
              <th>Scan finished</th>
              <th>Lines unseen</th>
              <th>Lines not of their entry</th>
              <th>Findings unsettled</th>
              <th>Read at</th>
            </tr>
          </thead>
          <tbody>
            {repair.reads.map((read) => (
              <tr key={read.ordinal}>
                <td>{read.ordinal}</td>
                <td>{read.complete ? 'Yes' : read.failure ?? 'No'}</td>
                <td>{read.scanFinished ? 'Yes' : 'No'}</td>
                <td>{read.linesUnseen ?? '-'}</td>
                <td>{read.linesNotOfTheirEntry ?? '-'}</td>
                <td>{read.findingsUnsettled ?? '-'}</td>
                <td>{formatDateTime(read.readAt)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  )
}

function Findings({
  findings,
  revision,
  admin,
}: {
  findings: Finding[]
  revision: number
  admin: boolean
}) {
  const [chosen, setChosen] = useState<number[]>([])
  const [event, setEvent] = useState<'REPORTED' | 'ACCEPTED_AS_POSTED'>('REPORTED')
  const [detail, setDetail] = useState('')
  const open = findings.filter((finding) => !finding.settled)
  const step: CheckpointStep | null =
    chosen.length === 0 || detail.trim() === ''
      ? null
      : event === 'REPORTED'
        ? { step: 'record', findingIds: chosen, event, trackedAt: detail.trim() }
        : { step: 'record', findingIds: chosen, event, explanation: detail.trim() }
  return (
    <>
      <table>
        <thead>
          <tr>
            <th>Finding</th>
            <th>Entry</th>
            <th>Account</th>
            <th>Amount</th>
            <th>Found</th>
            <th>Events</th>
          </tr>
        </thead>
        <tbody>
          {findings.map((finding) => (
            <tr key={finding.findingId}>
              <td>
                {finding.findingId}
                {finding.settled ? ', settled' : ''}
              </td>
              <td>{finding.entryKey}</td>
              <td>{finding.accountType}</td>
              <td>{formatWon(finding.amount)}</td>
              <td>
                {formatDateTime(finding.foundAt)} by {finding.foundBy}
              </td>
              <td>{finding.events.length === 0 ? '-' : finding.events.map((recorded) => recorded.event).join(', ')}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {admin && open.length > 0 ? (
        <StepForm
          label="Record the event"
          subject="the findings"
          revision={revision}
          step={step}
          ready={step !== null}
        >
          <fieldset>
            <legend>Findings</legend>
            {open.map((finding) => (
              <label key={finding.findingId}>
                <input
                  type="checkbox"
                  aria-label={`Choose finding ${String(finding.findingId)}`}
                  checked={chosen.includes(finding.findingId)}
                  onChange={(change) => {
                    setChosen((current) =>
                      change.target.checked ? [...current, finding.findingId] : current.filter((id) => id !== finding.findingId),
                    )
                  }}
                />
                {finding.findingId}, {finding.entryKey}, {formatWon(finding.amount)}
              </label>
            ))}
          </fieldset>
          <label>
            Event
            <select
              value={event}
              onChange={(change) => {
                setEvent(change.target.value === 'ACCEPTED_AS_POSTED' ? 'ACCEPTED_AS_POSTED' : 'REPORTED')
                setDetail('')
              }}
            >
              <option value="REPORTED">Reported, keeps them open</option>
              <option value="ACCEPTED_AS_POSTED">Accepted as posted, closes them</option>
            </select>
          </label>
          <label>
            {event === 'REPORTED' ? 'Where the incident is tracked' : 'Explanation'}
            <input
              value={detail}
              maxLength={event === 'REPORTED' ? 200 : 1000}
              onChange={(change) => {
                setDetail(change.target.value)
              }}
            />
          </label>
        </StepForm>
      ) : null}
    </>
  )
}

function Works({ works, revision, admin }: { works: OwedWork[]; revision: number; admin: boolean }) {
  return (
    <table>
      <thead>
        <tr>
          <th>Owed</th>
          <th>Reason</th>
          <th>Generation</th>
          <th>Days</th>
          <th>Since</th>
          {admin ? <th>Action</th> : null}
        </tr>
      </thead>
      <tbody>
        {works.map((work) => (
          <tr key={`${work.work}-${String(work.id)}`}>
            <td>
              {work.work.toLowerCase()} {work.id}
            </td>
            <td>{work.reason}</td>
            <td>{work.generationId}</td>
            <td>
              {work.firstDay ?? '-'} to {work.lastDay ?? '-'}
              {work.nextDay === null ? '' : `, next ${work.nextDay}`}
            </td>
            <td>{formatDateTime(work.since)}</td>
            {admin ? (
              <td>
                {work.work === 'COVERAGE' && work.reason === 'ABANDONED_HISTORY' ? (
                  <StepForm
                    key={revision}
                    label="End the obligation"
                    subject={`obligation ${String(work.id)}`}
                    revision={revision}
                    step={{ step: 'end', obligationId: work.id }}
                    ready
                  />
                ) : null}
              </td>
            ) : null}
          </tr>
        ))}
      </tbody>
    </table>
  )
}

function Disposition({ repairId, revision }: { repairId: number; revision: number }) {
  const [disposition, setDisposition] = useState('')
  return (
    <StepForm
      label="Dispose of the reads"
      subject={`repair ${String(repairId)}`}
      revision={revision}
      step={disposition.trim() === '' ? null : { step: 'dispose', repairId, disposition: disposition.trim() }}
      ready={disposition.trim() !== ''}
    >
      <label>
        What you found
        <textarea
          value={disposition}
          maxLength={1000}
          onChange={(change) => {
            setDisposition(change.target.value)
          }}
        />
      </label>
    </StepForm>
  )
}

export function Checkpoint({ onDone }: { onDone: (message: string) => void }) {
  const { approveCheckpoint, repairCheckpoint } = useAccess()
  const queryClient = useQueryClient()
  const [refusal, setRefusal] = useState<string | null>(null)
  const { username } = useStaff().staff
  const pending = useUnanswered(username)
  const send = useMutation({
    mutationFn: (step: Kept) => {
      sent(username, step)
      return takeCheckpointStep(step.step, step.asked)
    },
    onSuccess: (_, step) => {
      void queryClient.invalidateQueries({ queryKey })
      if (answered(username, step.asked.requestId, null)) onDone(`${step.label} was taken.`)
    },
    onError: (error, step) => {
      const id = step.asked.requestId
      if (error instanceof ServerError && error.code === 'CHECKPOINT_BUSY') {
        answered(username, id, 'A comparison held the checkpoint. Send it again: the same request is taken once.')
      } else if (error instanceof ServerError && error.status >= 500) {
        answered(username, id, 'The service was busy. Send it again: the same request is taken once.')
      } else if (error instanceof ServerError && error.code !== null) {
        void queryClient.invalidateQueries({ queryKey })
        if (answered(username, id, null)) setRefusal(`${step.label} was refused: ${refusals[error.code] ?? error.message}`)
      } else {
        answered(username, id, 'The answer was lost. Send it again: the same request is taken once.')
      }
    },
  })
  const steps: Steps = {
    blocked: pending !== null,
    take: (label, step, revision, reason) => {
      setRefusal(null)
      send.mutate({ label, step, asked: { requestId: crypto.randomUUID(), revision, reason }, unanswered: null })
    },
  }
  const trail = useTrail('findingTrail')
  const read = useQuery({
    queryKey: [...queryKey, trail.before],
    queryFn: () => findCheckpoint(trail.before),
    placeholderData: keepPreviousData,
  })
  const worksMark = useQueueMark('worksAfter')
  const owed = useQuery({
    queryKey: [...queryKey, 'works', worksMark.after],
    queryFn: () => findOwedWorks(worksMark.after),
    placeholderData: keepPreviousData,
  })
  const state = read.data
  const candidate = state?.repair?.candidate ?? null
  return (
    <>
      <h3>Checkpoint of the comparison</h3>
      <p className="summary">
        The comparison counts the ledger from a checkpoint instead of from the start. When the checkpoint cannot be
        trusted, the comparison does not use it, and a person decides each step below. Every step is taken once, on the
        state you read: when the state moved, it is refused and shown again.
      </p>
      <ErrorNotice error={read.error} />
      {refusal === null ? null : (
        <p className="notice notice-error" role="alert">
          {refusal}
        </p>
      )}
      {pending?.unanswered == null ? null : (
        <div className="card stack">
          <p className="notice notice-error" role="alert">
            {pending.unanswered}
          </p>
          <div className="toolbar">
            <button
              type="button"
              className="primary"
              disabled={pending.sending}
              onClick={() => {
                send.mutate(pending)
              }}
            >
              {pending.label} again
            </button>
          </div>
        </div>
      )}
      {state === undefined ? null : (
        <StepsOfTheSection value={steps}>
          <p>
            <strong>{eligibilities[state.eligibility] ?? state.eligibility}</strong>
            {state.trusted ? ', the comparison uses it.' : ', the comparison does not use it.'}
            {state.facts.verificationOwedForCheckpointId === null
              ? ''
              : ` A verification of checkpoint ${String(state.facts.verificationOwedForCheckpointId)} is owed.`}
          </p>
          {state.blockers.length === 0 ? null : (
            <ul aria-label="What keeps it from being trusted">
              {state.blockers.map((blocker) => (
                <li key={blocker}>{blockerLabels[blocker] ?? blocker}</li>
              ))}
            </ul>
          )}
          <h4>Values by category</h4>
          <Values state={state} />
          {approveCheckpoint && candidate !== null && state.blockers.includes('CANDIDATE_WAITS_FOR_APPROVAL') ? (
            <StepForm
              key={`${String(candidate.candidateId)}-${String(state.revision)}`}
              label="Approve the candidate"
              subject={`candidate ${String(candidate.candidateId)}`}
              revision={state.revision}
              step={{ step: 'approve', candidateId: candidate.candidateId }}
              ready
            />
          ) : null}
          <h4>Scan</h4>
          <Scans state={state} />
          {repairCheckpoint && state.repair !== null && state.repair.state === 'READS_DIFFER' ? (
            <Disposition key={`${String(state.repair.repairId)}-${String(state.revision)}`} repairId={state.repair.repairId} revision={state.revision} />
          ) : null}
          {repairCheckpoint && state.facts.historyStopped !== null ? (
            <StepForm key={state.revision} label="Restart the history" subject="the restart" revision={state.revision} step={{ step: 'restart' }} ready />
          ) : null}
          <h4>Integrity findings</h4>
          {state.findings.length === 0 ? (
            <p className="empty">No line was found changed after it was posted.</p>
          ) : (
            <Findings
              key={`findings-${String(trail.before)}-${String(state.revision)}`}
              findings={state.findings}
              revision={state.revision}
              admin={repairCheckpoint && !read.isPlaceholderData}
            />
          )}
          <CursorPager trail={trail} nextBefore={state.nextBefore} busy={read.isFetching} label="Pages of the integrity findings" />
          <h4>Owed work, {owed.data?.total ?? state.worksOpen} open</h4>
          <ErrorNotice error={owed.error} />
          {owed.data === undefined ? null : owed.data.works.length === 0 && owed.data.total === 0 ? (
            <p className="empty">No coverage, revision or recount is owed.</p>
          ) : owed.data.works.length === 0 ? (
            <p className="empty">No open work is on this page. Open in all: {owed.data.total}.</p>
          ) : (
            <Works
              key={`works-${String(worksMark.after)}-${String(state.revision)}`}
              works={owed.data.works}
              revision={state.revision}
              admin={repairCheckpoint && !owed.isPlaceholderData}
            />
          )}
          <QueuePager mark={worksMark} nextAfter={owed.data?.nextAfter} busy={owed.isFetching} label="Pages of the owed work" />
        </StepsOfTheSection>
      )}
    </>
  )
}
