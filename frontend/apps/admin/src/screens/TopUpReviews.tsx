import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { Sending } from '@jaypay/ui/Sending'
import { evidenceReasonCodes, wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, useSearchParams } from 'react-router'
import { isApproval, waitingFor } from '../api/approval'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import {
  actionsOn,
  actOnTopUp,
  allowedByRefund,
  chargeConfirmed,
  findTopUpReviews,
  investigateTopUp,
  refundAnswers,
  refundSafeties,
  whyTopUpWaits,
  type InvestigatedTopUp,
  type TopUpAction,
  type TopUpReview,
} from '../api/topUpReview'
import { useAccess } from '../permissions'
import { sections } from './waiting'

const actionLabels: Record<TopUpAction, string> = {
  ASK_AGAIN: 'Ask the bank again',
  CHARGED: 'Resolve as charged',
  REFUNDED: 'Resolve as refunded',
}

const begun: Record<TopUpAction, string> = {
  ASK_AGAIN: 'ask the bank again',
  CHARGED: 'resolve it as charged',
  REFUNDED: 'resolve it as refunded',
}

const ended = {
  SUCCEEDED: 'The amount was credited to the wallet, and the top-up left this list.',
  FAILED: 'The top-up ended as refunded, and it left this list.',
  REVIEW_NEEDED: 'The top-up still waits for a person.',
}

function held(status: string | null, amount: number | null) {
  return `${status ?? 'No status'}, ${amount === null ? 'no amount' : formatWon(amount)}`
}

function onTheLedger({ ledger }: InvestigatedTopUp) {
  if (ledger === null) return 'No answer'
  return ledger.ownedByWalletService
    ? held(ledger.status, ledger.amount)
    : 'The ledger does not keep it for wallet-service'
}

function atTheBank({ bank }: InvestigatedTopUp) {
  if (bank === null) return 'No answer'
  if (bank.charge === 'MOVED') return `The charge moved ${bank.amount === null ? 'an unknown amount' : formatWon(bank.amount)}`
  return bank.charge === 'NOT_MOVED' ? 'The charge moved no money' : 'The bank has not settled the charge'
}

function atMoneyService({ moneyService }: InvestigatedTopUp) {
  if (moneyService === null) return 'No answer'
  return moneyService.started ? held(moneyService.status, moneyService.amount) : 'It started no top-up under this id'
}

function Refund({ review }: { review: TopUpReview }) {
  const answer = review.actions.findLast((action) => action.observed !== null)?.observed ?? null
  if (review.refundSafety === null) return 'None'
  return (
    <>
      {refundSafeties[review.refundSafety]}
      {answer === null ? null : (
        <>
          <br />
          Last answer: {wordsOf(refundAnswers, answer)}
        </>
      )}
    </>
  )
}

function Holdings({ topUp }: { topUp: InvestigatedTopUp }) {
  return (
    <>
      <h4>What each side holds</h4>
      <dl className="facts">
        <dt>Top-up</dt>
        <dd>
          {formatWon(topUp.amount)} of member {topUp.membershipId}
        </dd>
        <dt>Ledger</dt>
        <dd>{onTheLedger(topUp)}</dd>
        <dt>Bank</dt>
        <dd>{atTheBank(topUp)}</dd>
        <dt>money-service</dt>
        <dd>{atMoneyService(topUp)}</dd>
        <dt>Refund</dt>
        <dd>
          <Refund review={topUp} />
        </dd>
      </dl>
      {topUp.movedWithoutAnOwner === true ? (
        <p className="notice notice-error">
          The bank moved this money and no wallet has it. No action here settles it. Follow the runbook of the top-ups.
        </p>
      ) : null}
    </>
  )
}

function Taken({ topUp }: { topUp: InvestigatedTopUp }) {
  if (topUp.actions.length === 0) return <p className="empty">No action was taken yet.</p>
  return (
    <div className="table-scroll">
      <table>
        <thead>
          <tr>
            <th>When</th>
            <th>Action</th>
            <th>Outcome</th>
            <th>By</th>
            <th>Reason</th>
            <th>Reference</th>
          </tr>
        </thead>
        <tbody>
          {topUp.actions.map((action, index) => (
            <tr key={index}>
              <td>{formatDateTime(action.actedAt)}</td>
              <td>{action.action}</td>
              <td>{action.observed === null ? action.outcome : wordsOf(refundAnswers, action.observed)}</td>
              <td>{action.staff}</td>
              <td>
                {wordsOf(evidenceReasonCodes, action.reasonCode)}
                <br />
                {action.reason}
              </td>
              <td>{action.reference ?? 'None'}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

function Blocked({ topUp }: { topUp: InvestigatedTopUp }) {
  const allowed = allowedByRefund(topUp)
  return (
    <>
      {topUp.refundSafety === 'CONFLICT' ? (
        <p>The answers of the bank conflict, so no action settles this top-up. Follow the runbook of the top-ups.</p>
      ) : null}
      {topUp.status === 'LEDGER_REFUSED' ? (
        <p>The ledger refused this top-up, so no action settles it. Follow the runbook of the top-ups.</p>
      ) : null}
      {topUp.pending === null ? null : (
        <p>
          {topUp.pending.staff} began to {begun[topUp.pending.action]} at {formatDateTime(topUp.pending.startedAt)} and it
          has not ended. Only the same action finishes it, from {formatDateTime(topUp.pending.leasedUntil)}.
        </p>
      )}
      {topUp.approvalId === null ? null : (
        <p>
          <Link to="/approvals">Approval {topUp.approvalId}</Link> to resolve it is open, so no other resolution is taken.
        </p>
      )}
      {allowed.includes('CHARGED') && !chargeConfirmed(topUp) ? (
        <p>The bank does not confirm that the charge moved this amount, so it is not resolved as charged.</p>
      ) : null}
    </>
  )
}

function One({ requestId, close }: { requestId: string; close: () => void }) {
  const queryClient = useQueryClient()
  const { editMembers } = useAccess()
  const evidence = useEvidence<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const act = useMutation({
    mutationFn: actOnTopUp,
    onSuccess: () => {
      evidence.clear()
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['top-up-reviews'] })
      void queryClient.invalidateQueries({ queryKey: ['top-up-review', requestId] })
      void queryClient.invalidateQueries({ queryKey: ['approvals', 'wallet'] })
    },
  })
  const settled = act.data !== undefined && !isApproval(act.data) && act.data.status !== 'REVIEW_NEEDED'
  const topUp = useQuery({
    queryKey: ['top-up-review', requestId],
    queryFn: () => investigateTopUp(requestId),
    enabled: !settled,
  })
  const shown = settled || topUp.error !== null ? undefined : topUp.data
  const actions = shown && editMembers ? actionsOn(shown) : []
  return (
    <section aria-label={`Top-up ${requestId}`}>
      <div className="heading-row">
        <h3>Top-up {requestId}</h3>
        <button type="button" onClick={close}>
          Close
        </button>
      </div>
      {topUp.isPending && !settled ? <p className="muted">Loading...</p> : null}
      {settled ? null : <ErrorNotice error={topUp.error} />}
      {shown ? (
        <>
          <Holdings topUp={shown} />
          <h4>What was done</h4>
          <Taken topUp={shown} />
          <Blocked topUp={shown} />
        </>
      ) : null}
      {actions.length > 0 ? (
        <div className="stack">
          <EvidenceFields subject={requestId} codes={reasonCodes} evidence={evidence} />
          <div className="toolbar">
            {actions.map((action) => (
              <button
                key={action}
                type="button"
                disabled={
                  act.isPending || topUp.isFetching || !evidence.given || (action !== 'ASK_AGAIN' && !evidence.referenced)
                }
                onClick={() => {
                  act.mutate({ requestId, action, ...evidence.taken() })
                }}
              >
                {actionLabels[action]}
              </button>
            ))}
          </div>
        </div>
      ) : null}
      {act.data ? (
        <p className="notice notice-success" role="status">
          {isApproval(act.data)
            ? waitingFor(act.data)
            : `${act.data.action === 'ASK_AGAIN' ? `${wordsOf(refundAnswers, act.data.outcome)}. ` : ''}${ended[act.data.status]}`}
        </p>
      ) : null}
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </section>
  )
}

export function TopUpReviews() {
  const mark = useQueueMark('topUpAfter')
  const [params, setParams] = useSearchParams()
  const opened = params.get('topUp')
  const open = (requestId: string | null) => {
    setParams((current) => {
      const next = new URLSearchParams(current)
      if (requestId === null) next.delete('topUp')
      else next.set('topUp', requestId)
      return next
    })
  }
  const reviews = useQuery({
    queryKey: ['top-up-reviews', mark.after],
    queryFn: () => findTopUpReviews(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = reviews.data?.reviews ?? []
  const total = reviews.data?.total ?? 0
  return (
    <section aria-labelledby={sections.topUps}>
      <h2 id={sections.topUps}>Top-ups</h2>
      <p className="summary">
        Top-ups whose money the ledger holds because the bank did not say how the charge or its refund ended, and
        top-ups the ledger refused, which no action settles. Look into one to read what the ledger and the bank hold
        now. While the bank has not said how the refund ended, only asking it again is offered. Resolving as charged
        credits the wallet and needs the bank to confirm the charge. Resolving as refunded ends the top-up without a
        credit. Both take the reference of the evidence, and above an amount they wait on the Approvals page for a
        second person. Every action is recorded with its reason code, reason and reference.
      </p>
      <ErrorNotice error={reviews.error} />
      {total === 1 ? <p className="muted">1 top-up waits for a person.</p> : null}
      {total > 1 ? <p className="muted">{total} top-ups wait for a person, the oldest first.</p> : null}
      {reviews.data?.total === 0 ? <p className="empty">No top-up waits for a person.</p> : null}
      {rows.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Top-up</th>
                <th>Member</th>
                <th>Amount</th>
                <th>Waiting since</th>
                <th>Why it waits</th>
                <th>Refund at the bank</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((review) => (
                <tr key={review.requestId}>
                  <td>
                    {review.requestId}
                    <br />
                    <button
                      type="button"
                      aria-label={`Look into top-up ${review.requestId}`}
                      onClick={() => {
                        open(review.requestId)
                      }}
                    >
                      Look into it
                    </button>
                  </td>
                  <td>
                    <Link to={`/members/${encodeURIComponent(review.membershipId)}`}>{review.membershipId}</Link>
                  </td>
                  <td>{formatWon(review.amount)}</td>
                  <td>{formatDateTime(review.waitingSince)}</td>
                  <td>{whyTopUpWaits(review)}</td>
                  <td>
                    <Refund review={review} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <QueuePager mark={mark} nextAfter={reviews.data?.nextAfter} busy={reviews.isFetching} label="Pages of the top-ups to review" />
      {opened === null ? null : (
        <One
          key={opened}
          requestId={opened}
          close={() => {
            open(null)
          }}
        />
      )}
    </section>
  )
}
