import { ServerError } from '@jaypay/api/client'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useEvidence, type Evidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import type { Acted, Found, LedgerCheck } from './ledgerCheck'

const refusals: Record<string, string> = {
  FINDING_CHANGED:
    'This finding shows something else than what you accepted, so nothing was kept. Read both sides as the list shows them now and decide again.',
  FINDING_CLEARED: 'A later pass no longer found this difference, so there is nothing left to accept or to withdraw.',
  FINDING_ALREADY_ACCEPTED:
    'This finding is already accepted as it is now, so nothing more was kept. The accepted differences show who accepted it.',
  FINDING_EVIDENCE_CUT:
    'What this finding shows is too long to be kept whole, so a later change could go unseen. It cannot be accepted: mend what differs.',
  FINDING_NOT_ACCEPTED: 'This acceptance was already withdrawn, so nothing changed. The history shows who withdrew it.',
}

const notKnown =
  'No answer says what happened, so it is not known whether this was kept. Nothing is sent again by itself. Refresh the page and read the state and the history of the finding before you press again.'

function meaningOf(error: Error) {
  if (!(error instanceof ServerError) || error.status >= 500) return notKnown
  const refused = refusals[error.code ?? '']
  if (refused !== undefined) return refused
  if (error.code === 'FINDING_NOT_ACCEPTABLE') return `This finding cannot be accepted yet, so nothing was kept. ${error.message}`
  if (error.status === 403) return 'Your account may not do this, so nothing was kept. Sign in again, or ask an operator.'
  return `Nothing was kept. ${error.message}`
}

export type Refusal = { subject: string; error: Error }

type Asked<F> = { withdraws: boolean; shown: F; evidence: Evidence<ReasonCode> }

type ActProps<F extends Found<A>, A extends Acted> = {
  check: LedgerCheck<F, A>
  finding: F
  refusal: Refusal | undefined
  onSent: (findingId: number) => void
  onDone: (message: string) => void
  onRefused: (findingId: number, refusal: Refusal) => void
}

export function FindingAct<F extends Found<A>, A extends Acted>({ check, finding, refusal, onSent, onDone, onRefused }: ActProps<F, A>) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const [read, setRead] = useState(finding)
  const [changed, setChanged] = useState(false)
  const withdraws = finding.state === 'ACCEPTED'
  const { findingId } = finding
  const subject = check.subjectOf(finding)
  if (check.serviceSide(read) !== check.serviceSide(finding) || read.ledger !== finding.ledger) {
    setRead(finding)
    setChanged(true)
    evidence.clear()
  }
  const act = useMutation({
    mutationFn: (asked: Asked<F>) => (asked.withdraws ? check.withdraw : check.accept)(asked.shown, asked.evidence),
    onMutate: () => {
      onSent(findingId)
    },
    onSuccess: (_, asked) => {
      evidence.clear()
      onDone(
        asked.withdraws
          ? `The acceptance of finding ${String(findingId)} of ${subject} is withdrawn, and the alert counts it again.`
          : `Finding ${String(findingId)} of ${subject} is accepted as it was shown. The alert counts it again once it shows something else.`,
      )
    },
    onError: (error) => {
      onRefused(findingId, { subject, error: new Error(meaningOf(error)) })
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: [check.key] })
    },
  })
  return (
    <div className="stack">
      {changed ? (
        <p className="notice notice-info">
          What this finding shows changed while the page was open. Read both sides again before you give a reason.
        </p>
      ) : null}
      <EvidenceFields
        subject={withdraws ? `the acceptance of finding ${String(findingId)}` : `finding ${String(findingId)}`}
        codes={reasonCodes}
        evidence={evidence}
        referenceLabel="Evidence"
      />
      <div className="toolbar">
        <button
          type="button"
          disabled={act.isPending || !evidence.given || (!withdraws && !evidence.referenced)}
          onClick={() => {
            act.mutate({ withdraws, shown: finding, evidence: evidence.taken() })
          }}
        >
          {withdraws ? 'Withdraw' : 'Accept'}
        </button>
      </div>
      <ErrorNotice error={refusal?.error ?? null} />
    </div>
  )
}

const actions: Record<string, string> = { ACCEPT: 'Accepted', WITHDRAW: 'Withdrawn' }

export function ActionTaken({ taken }: { taken: Acted }) {
  return (
    <>
      {wordsOf(actions, taken.action)} by {taken.staff ?? 'a staff member who is not named'}: {formatDateTime(taken.actedAt)},{' '}
      {wordsOf(reasonCodes, taken.reasonCode)}: {taken.reason}
      {taken.reference === null ? '' : `, evidence ${taken.reference}`}
    </>
  )
}

export function FindingHistory<F extends Found<A>, A extends Acted>({ check, findingId }: { check: LedgerCheck<F, A>; findingId: number }) {
  const trail = useTrail('actionsTrail')
  const history = useQuery({
    queryKey: [check.key, 'actions', findingId, trail.before],
    queryFn: () => check.findActions(findingId, trail.before),
    placeholderData: keepPreviousData,
  })
  return (
    <>
      <ErrorNotice error={history.error} />
      {history.data?.actions.length === 0 ? 'No action yet' : null}
      <ul className="history">
        {(history.data?.actions ?? []).map((taken) => (
          <li key={taken.actionId}>
            <ActionTaken taken={taken} />
            {taken.action === 'ACCEPT' ? `. ${check.service}: ${check.serviceSide(taken) ?? 'Nothing'}. Ledger: ${taken.ledger ?? 'Nothing'}` : ''}
          </li>
        ))}
      </ul>
      <CursorPager trail={trail} nextBefore={history.data?.nextBefore} busy={history.isFetching} label={`Pages of the actions on finding ${String(findingId)}`} />
    </>
  )
}
