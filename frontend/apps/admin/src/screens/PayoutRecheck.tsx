import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime } from '@jaypay/ui/format'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { findRechecks, recheckBatch, type PayoutBatch, type RecheckAsk, type RecheckKept } from '../api/payoutBatches'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { checkedOf, isStopped, outcomeOf, stoppedAt } from './payoutBatchSteps'

const readEvery = 15_000

const refusals: Record<string, string> = {
  PAYOUT_BATCH_NOT_STOPPED:
    'Nothing of this batch is stopped any more, so nothing changed. Someone may have asked before you: the checks asked for by staff are shown below.',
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

function RecheckForm({ batchId, onDone, onClosed }: { batchId: string; onDone: (message: string) => void; onClosed: () => void }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT')
  const [unanswered, setUnanswered] = useState<RecheckAsk | null>(null)
  const [refusal, setRefusal] = useState<Error | null>(null)
  const send = useMutation({
    mutationFn: (ask: RecheckAsk) => recheckBatch(batchId, ask),
    onMutate: () => {
      setRefusal(null)
    },
    onSuccess: ({ recheck }) => {
      onDone(
        `The server kept the request as check ${String(recheck.recheckId)}. The job looks at the payments from the first one, a minute later at most. While that job is paused, the check waits.`,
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
        Have the cause put right first. JayPay then looks at every payment again, from the first one, and writes none twice. It stops again if
        one is still not as recorded.
      </p>
      <fieldset className="stack" disabled={unanswered !== null || send.isPending}>
        <EvidenceFields subject="the check" codes={reasonCodes} evidence={evidence} />
      </fieldset>
      <div className="toolbar">
        <button
          type="button"
          disabled={send.isPending || (unanswered === null && !evidence.given)}
          onClick={() => {
            send.mutate(unanswered ?? { ...evidence.taken(), requestKey: crypto.randomUUID() })
          }}
        >
          {unanswered === null ? 'Start the check' : 'Send the same request again'}
        </button>
        <button type="button" disabled={send.isPending} onClick={onClosed}>
          Cancel
        </button>
      </div>
      <ErrorNotice error={refusal} />
    </div>
  )
}

function holdOf({ heldSince, holdEndedAt }: RecheckKept) {
  return heldSince === null || holdEndedAt === null ? null : `Held from ${formatDateTime(heldSince)} to ${formatDateTime(holdEndedAt)}`
}

export function Rechecks({ batchId }: { batchId: string }) {
  const trail = useTrail('rechecks')
  const listed = useQuery({
    queryKey: ['payout-batches', 'rechecks', batchId, trail.before],
    queryFn: () => findRechecks(batchId, trail.before),
    refetchInterval: readEvery,
  })
  const rechecks = listed.data?.rechecks ?? []
  if (!listed.error && rechecks.length === 0 && trail.page === 1) return null
  return (
    <section aria-label="Checks asked for by staff">
      <h3>Checks asked for by staff</h3>
      <ErrorNotice error={listed.error} />
      {rechecks.length > 0 ? (
        <ol className="timeline" aria-label="Checks of this batch, the newest first">
          {rechecks.map((recheck) => {
            const { label, tone } = outcomeOf(recheck.outcome)
            const held = holdOf(recheck)
            return (
              <li key={recheck.recheckId} className={`step step-${tone === undefined || tone === 'off' ? 'wait' : tone}`}>
                <strong>{`Check ${String(recheck.recheckId)}`}</strong> <StatusBadge tone={tone}>{label}</StatusBadge>
                <div className="step-meta">{`Asked for by ${recheck.staff ?? 'a staff member who is not named'}, ${formatDateTime(recheck.askedAt)}`}</div>
                <div className="step-meta evidence">
                  {`${wordsOf(reasonCodes, recheck.reasonCode)}: ${recheck.reason}${recheck.reference === null ? '' : `, reference ${recheck.reference}`}`}
                </div>
                <div className="step-meta">
                  {`${checkedOf(recheck.kind)} had stopped ${formatDateTime(recheck.stoppedAt)}. ${stoppedAt(recheck.stoppedAtPayment)}`}
                </div>
                {held === null ? null : <div className="step-meta">{held}</div>}
              </li>
            )
          })}
        </ol>
      ) : null}
      <CursorPager trail={trail} nextBefore={listed.data?.nextBefore} busy={listed.isFetching} label="Pages of the checks asked for by staff" />
    </section>
  )
}

export function PayoutRecheck({ batch }: { batch: PayoutBatch }) {
  const access = useAccess()
  const [open, setOpen] = useState(false)
  const [done, setDone] = useState<string | null>(null)
  const stopped = isStopped(batch)
  return (
    <>
      {done === null ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      {open ? (
        <RecheckForm
          batchId={batch.batchId}
          onDone={(message) => {
            setOpen(false)
            setDone(message)
          }}
          onClosed={() => {
            setOpen(false)
          }}
        />
      ) : !stopped ? null : access.recheckPayouts ? (
        <div className="toolbar">
          <button
            type="button"
            onClick={() => {
              setDone(null)
              setOpen(true)
            }}
          >
            Check again
          </button>
        </div>
      ) : (
        <p className="muted">An operator can have it checked again.</p>
      )}
    </>
  )
}
