import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime } from '@jaypay/ui/format'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { useTrail } from '@jaypay/ui/trail'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link } from 'react-router'
import { askHoldRelease, findHolds, type HoldKept, type HoldRelease, type RecheckAsk } from '../api/payoutBatches'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { heldWhyOf, holdEndOf, toldOf, unmetOf } from './payoutBatchSteps'

const readEvery = 15_000

const refusals: Record<string, string> = {
  PAYOUT_HOLD_NOT_RELEASABLE:
    'The ledger can no longer prove what a release needs, so nothing changed and the hold stays. What is missing is shown here once the page is read again.',
  PAYOUT_BATCH_NOT_HELD: 'This batch is not held any more, so nothing changed.',
  APPROVAL_ALREADY_OPEN: 'A request to release the holds of this batch already waits for its approval, so nothing changed. It is on the Approvals page.',
  REQUEST_KEY_REUSED: 'The server keeps another request under the key of this one, so nothing changed. Send it again: it goes with a new key.',
  PAYOUT_BATCH_NOT_FOUND: 'money-service does not know this batch, so nothing changed. Refresh the page.',
}

const notKnown =
  'No answer says what happened, so it is not known whether the server kept this. Send the same request again: the server keeps it once and answers what it kept.'

function refused(error: Error): error is ServerError {
  return error instanceof ServerError && error.status < 500
}

function meaningOf(error: Error) {
  if (!refused(error)) return notKnown
  const said = refusals[error.code ?? '']
  if (said !== undefined) return said
  if (error.status === 403) return 'Your account may not do this, so nothing changed. Sign in again, or ask an admin.'
  return `Nothing changed. ${error.message}`
}

function ReleaseForm({ batchId, throughHold, onDone, onClosed }: { batchId: string; throughHold: number; onDone: (message: string) => void; onClosed: () => void }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const [unanswered, setUnanswered] = useState<RecheckAsk | null>(null)
  const [refusal, setRefusal] = useState<Error | null>(null)
  const send = useMutation({
    mutationFn: (ask: RecheckAsk) => askHoldRelease(batchId, ask),
    onMutate: () => {
      setRefusal(null)
    },
    onSuccess: ({ release }) => {
      onDone(
        `The server kept the request as approval ${String(release.approvalId)}, for the holds up to hold ${String(release.throughHold)}. Another staff member approves it on the Approvals page. Until then the batch stays held.`,
      )
    },
    onError: (error, ask) => {
      setUnanswered(refused(error) ? null : ask)
      setRefusal(new Error(meaningOf(error)))
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payout-batches'] })
    },
  })
  return (
    <div className="stack">
      <p className="summary">
        {`You ask to release every hold of this batch up to hold ${String(throughHold)}. The ledger checks the bank records again when another staff member approves, and a hold that comes after this request keeps the batch held. A release sends no money: the payments that are left go into the batch of the next payout day.`}
      </p>
      <fieldset className="stack" disabled={unanswered !== null || send.isPending}>
        <EvidenceFields subject="the release" codes={reasonCodes} evidence={evidence} />
      </fieldset>
      <div className="toolbar">
        <button
          type="button"
          disabled={send.isPending || (unanswered === null && !evidence.given)}
          onClick={() => {
            send.mutate(unanswered ?? { ...evidence.taken(), requestKey: crypto.randomUUID() })
          }}
        >
          {unanswered === null ? 'Ask for the release' : 'Send the same request again'}
        </button>
        <button type="button" disabled={send.isPending} onClick={onClosed}>
          Cancel
        </button>
      </div>
      <ErrorNotice error={refusal} />
    </div>
  )
}

function endOf(hold: HoldKept) {
  if (hold.endedAt === null) return null
  const release = hold.release
  if (release === null) return `Ended ${formatDateTime(hold.endedAt)}`
  const people =
    release.requestedBy === null || release.approvedBy === null ? '' : `, asked for by ${release.requestedBy} and approved by ${release.approvedBy}`
  return `Released ${formatDateTime(hold.endedAt)} by approval ${String(release.approvalId)}, which had seen the holds up to hold ${String(release.throughHold)}${people}`
}

function saidOf({ toldKind, toldNumber, toldHold }: HoldKept) {
  if (toldKind === null) return null
  const number = toldNumber === null ? '' : `, bank number ${toldNumber}`
  const hold = toldHold === null ? '' : `, hold ${String(toldHold)} of banking-service`
  return `banking-service said ${toldOf(toldKind)}${number}${hold}`
}

export function Holds({ batchId }: { batchId: string }) {
  const trail = useTrail('holds')
  const listed = useQuery({
    queryKey: ['payout-batches', 'holds', batchId, trail.before],
    queryFn: () => findHolds(batchId, trail.before),
    refetchInterval: readEvery,
  })
  const holds = listed.data?.holds ?? []
  if (!listed.error && holds.length === 0 && trail.page === 1) return null
  return (
    <section aria-label="Holds of this batch">
      <h3>Holds of this batch</h3>
      <ErrorNotice error={listed.error} />
      {holds.length > 0 ? (
        <ol className="timeline" aria-label="Holds of this batch, the newest first">
          {holds.map((hold) => {
            const { label, tone } = holdEndOf(hold.endedBecause)
            const said = saidOf(hold)
            const end = endOf(hold)
            return (
              <li key={hold.number} className={`step step-${tone === undefined || tone === 'off' ? 'wait' : tone}`}>
                <strong>{`Hold ${String(hold.number)}`}</strong> <StatusBadge tone={tone}>{label}</StatusBadge>
                <div className="step-meta">{`Since ${formatDateTime(hold.since)}. ${heldWhyOf(hold.reason)}`}</div>
                {said === null ? null : <div className="step-meta">{said}</div>}
                {end === null ? null : <div className="step-meta">{end}</div>}
              </li>
            )
          })}
        </ol>
      ) : null}
      <CursorPager trail={trail} nextBefore={listed.data?.nextBefore} busy={listed.isFetching} label="Pages of the holds of this batch" />
    </section>
  )
}

export function PayoutHoldRelease({ batchId, release }: { batchId: string; release: HoldRelease | null }) {
  const access = useAccess()
  const [open, setOpen] = useState(false)
  const [done, setDone] = useState<string | null>(null)
  const said =
    done === null ? null : (
      <p className="notice notice-success" role="status">
        {done}
      </p>
    )
  if (release === null || release.holds === 0) return said
  const { asked, throughHold, unmet } = release
  return (
    <section aria-label="Release of the holds">
      <h3>Release of the holds</h3>
      {said}
      <p className="muted">{`${String(release.holds)} ${release.holds === 1 ? 'hold is' : 'holds are'} open, the last of them hold ${String(throughHold ?? 0)}.`}</p>
      {asked !== null ? (
        <p className="notice notice-info">
          {`A release of the holds up to hold ${String(asked.throughHold)} was asked for ${formatDateTime(asked.askedAt)} and waits as approval ${String(asked.approvalId)}. `}
          {asked.throughHold === throughHold ? 'Another staff member approves it on the ' : 'A hold came after it, so its approval releases nothing and a new request is needed. It is on the '}
          <Link to="/approvals">Approvals page</Link>.
        </p>
      ) : unmet.length > 0 ? (
        <div className="notice notice-info" role="group" aria-label="What a release still needs">
          <strong>A release cannot be asked for yet.</strong>
          <ul>
            {unmet.map((code) => (
              <li key={code}>{unmetOf(code, release.statementsThrough)}</li>
            ))}
          </ul>
        </div>
      ) : open && throughHold !== null ? (
        <ReleaseForm
          batchId={batchId}
          throughHold={throughHold}
          onDone={(message) => {
            setOpen(false)
            setDone(message)
          }}
          onClosed={() => {
            setOpen(false)
          }}
        />
      ) : access.releasePayoutHolds ? (
        <div className="toolbar">
          <button
            type="button"
            onClick={() => {
              setDone(null)
              setOpen(true)
            }}
          >
            Release the holds
          </button>
        </div>
      ) : (
        <p className="muted">An operator can ask to release the holds, and another staff member approves it.</p>
      )}
    </section>
  )
}
