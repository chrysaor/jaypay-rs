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
import {
  askHoldRelease,
  askToCancel,
  findCancelRequests,
  findHolds,
  type CancelAsk,
  type CancelRequest,
  type HoldKept,
  type HoldRelease,
  type PayoutBatch,
  type RecheckAsk,
} from '../api/payoutBatches'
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

function ReleaseForm({
  batchId,
  throughHold,
  closes,
  onDone,
  onClosed,
}: {
  batchId: string
  throughHold: number
  closes: boolean
  onDone: (message: string) => void
  onClosed: () => void
}) {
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
        closes
          ? `The server kept the request as approval ${String(release.approvalId)}, to close the batch as cancelled. Another staff member approves it on the Approvals page. Until then the batch stays open and held.`
          : `The server kept the request as approval ${String(release.approvalId)}, for the holds up to hold ${String(release.throughHold)}. Another staff member approves it on the Approvals page. Until then the batch stays held.`,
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
        {closes
          ? `You ask to close this batch as cancelled and to release every hold of it up to hold ${String(throughHold)}. The bank confirmed that it does not pay the transfer, no statement shows it through the second banking day after the last hold, and the transfer can never be sent again. The ledger checks all of that again when another staff member approves, and a hold that comes after this request keeps the batch open. A close sends no money: the payments go into the batch of the next payout day.`
          : `You ask to release every hold of this batch up to hold ${String(throughHold)}. The ledger checks the bank records again when another staff member approves, and a hold that comes after this request keeps the batch held. A release sends no money: the payments that are left go into the batch of the next payout day.`}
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
          {unanswered !== null ? 'Send the same request again' : closes ? 'Ask to close the batch' : 'Ask for the release'}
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
  const closes = release.closesAs === 'CANCELLED'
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
          closes={closes}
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
            {closes ? 'Close the batch as cancelled' : 'Release the holds'}
          </button>
        </div>
      ) : (
        <p className="muted">An operator can ask to release the holds, and another staff member approves it.</p>
      )}
    </section>
  )
}

const cancelRefusals: Record<string, string> = {
  PAYOUT_BATCH_NOT_SENT:
    'Nothing shows that the transfer was sent to the bank, so nothing was asked of the bank. There is nothing to cancel, and the batch can still be sent.',
  PAYOUT_BATCH_OUTCOME_PROVEN: 'The bank proved how the transfer ended and the ledger is told, so nothing was asked of the bank. A cancel changes nothing.',
  PAYOUT_REQUEST_OF_ANOTHER_TRANSFER:
    'Another transfer carries the request id of this batch, so nothing was asked of the bank. Someone reads both transfers before anything is cancelled.',
  PAYOUT_BATCH_NOT_FOUND: 'banking-service keeps no transfer of this batch, so nothing was asked of the bank. Refresh the page.',
}

const cancelNotKnown =
  'No answer says what happened, so it is not known whether the bank was asked. Ask again: the bank cancels a transfer once, and every request is kept with its answer.'

function cancelMeaningOf(error: Error) {
  if (!refused(error)) return cancelNotKnown
  const said = cancelRefusals[error.code ?? '']
  if (said !== undefined) return said
  if (error.status === 403) return 'Your account may not do this, so nothing was asked of the bank. Sign in again, or ask an admin.'
  return `It was refused, so nothing was asked of the bank. ${error.message}`
}

const cancelAnswers: Record<string, string> = {
  CANCELLED: 'The bank answered that the transfer is cancelled',
  REFUSED: 'The bank answered that it refused the transfer',
  NO_ANSWER: 'The bank did not answer',
  STILL_PROCESSING: 'The bank answered that it still processes the transfer',
  LANDED: 'The bank answered that the money arrived',
  NEVER_RECEIVED: 'The bank answered that it never received the transfer',
  REFUSED_BUT_MOVED: 'The bank answered that it refused the transfer, and money moved all the same',
}

const cancelNext: Record<string, string> = {
  NO_ANSWER: 'so nothing is confirmed. Ask again later.',
  STILL_PROCESSING: 'so nothing is confirmed. Ask again later.',
  LANDED: 'so there is nothing to cancel. The batch ends by what the bank proves.',
  REFUSED_BUT_MOVED: 'so there is nothing to cancel. The batch stays held until the money is found.',
}

function answerOf({ answer, cancelledNumber }: CancelRequest) {
  const said = cancelAnswers[answer] ?? `The bank answered ${answer}`
  return cancelledNumber === null ? said : `${said}, bank number ${cancelledNumber}`
}

function keptOf(asked: CancelRequest) {
  if (asked.cancelledNumber !== null)
    return `The bank confirmed under bank number ${asked.cancelledNumber} that it does not pay this transfer. The batch stays held until two people close it as cancelled.`
  if (asked.answer === 'NEVER_RECEIVED') return `${answerOf(asked)}. That is not a cancel of this transfer, so nothing is confirmed.`
  const next = cancelNext[asked.answer]
  if (next !== undefined) return `${answerOf(asked)}, ${next}`
  return `${answerOf(asked)}, and the records of the bank do not confirm that it pays nothing, so nothing is confirmed.`
}

function CancelForm({ batchId, onDone, onClosed }: { batchId: string; onDone: (message: string) => void; onClosed: () => void }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const [unanswered, setUnanswered] = useState<CancelAsk | null>(null)
  const [refusal, setRefusal] = useState<Error | null>(null)
  const send = useMutation({
    mutationFn: (ask: CancelAsk) => askToCancel(batchId, ask),
    onMutate: () => {
      setRefusal(null)
    },
    onSuccess: (asked) => {
      onDone(keptOf(asked))
    },
    onError: (error, ask) => {
      setUnanswered(refused(error) ? null : ask)
      setRefusal(new Error(cancelMeaningOf(error)))
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payout-batches'] })
    },
  })
  return (
    <div className="stack">
      <p className="summary">
        You ask the bank to cancel the transfer of this batch under its request id. A cancel sends no money and closes nothing: whatever the bank answers, the batch is held, and it ends only by what the bank proves or when two people close it as cancelled. Ask when the bank never proves how the transfer ended.
      </p>
      <fieldset className="stack" disabled={unanswered !== null || send.isPending}>
        <EvidenceFields subject="the cancel" codes={reasonCodes} evidence={evidence} />
      </fieldset>
      <div className="toolbar">
        <button
          type="button"
          disabled={send.isPending || (unanswered === null && !evidence.given)}
          onClick={() => {
            send.mutate(unanswered ?? evidence.taken())
          }}
        >
          {unanswered === null ? 'Ask the bank' : 'Ask the bank again'}
        </button>
        <button type="button" disabled={send.isPending} onClick={onClosed}>
          Cancel
        </button>
      </div>
      <ErrorNotice error={refusal} />
    </div>
  )
}

export function CancelAtTheBank({ batch }: { batch: PayoutBatch }) {
  const access = useAccess()
  const [open, setOpen] = useState(false)
  const [done, setDone] = useState<string | null>(null)
  const granted = batch.grantedAt !== null
  const listed = useQuery({
    queryKey: ['payout-batches', 'cancel-requests', batch.batchId],
    queryFn: () => findCancelRequests(batch.batchId),
    refetchInterval: readEvery,
    enabled: granted,
  })
  if (!granted || listed.data === null || (listed.data === undefined && !listed.error)) return null
  const asked = listed.data?.cancelRequests ?? []
  const confirmed = listed.data?.cancelledNumber ?? null
  const ended = batch.closedAt !== null
  if (ended && asked.length === 0 && !listed.error) return null
  return (
    <section aria-label="Cancel at the bank">
      <h3>Cancel at the bank</h3>
      <ErrorNotice error={listed.error} />
      {done === null ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      {listed.data === undefined || ended ? null : (
        <p className="muted">
          {confirmed !== null
            ? `The bank confirms under bank number ${confirmed} that it does not pay this transfer. The batch is closed as cancelled above, once every bank statement that could still show the transfer has been compared.`
            : asked.length === 0
              ? 'Nobody has asked the bank to cancel this transfer.'
              : 'The bank has not confirmed that it does not pay this transfer, or its records showed something else since it did. The batch cannot be closed as cancelled.'}
        </p>
      )}
      {asked.length > 0 ? (
        <ol className="timeline" aria-label="Cancels asked of the bank, the newest first">
          {asked.map((request) => (
            <li key={request.cancelId} className={`step step-${request.cancelledNumber === null ? 'wait' : 'ok'}`}>
              <strong>{`Asked ${formatDateTime(request.askedAt)} by ${request.askedBy}`}</strong>
              <div className="step-meta">{`${answerOf(request)}.`}</div>
              <div className="step-meta">{`${request.reasonCode}: ${request.reason}${request.reference === null ? '' : ` (${request.reference})`}`}</div>
            </li>
          ))}
        </ol>
      ) : null}
      {ended || listed.data === undefined ? null : open ? (
        <CancelForm
          batchId={batch.batchId}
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
            Ask the bank to cancel
          </button>
        </div>
      ) : (
        <p className="muted">An operator can ask the bank to cancel the transfer.</p>
      )}
    </section>
  )
}
