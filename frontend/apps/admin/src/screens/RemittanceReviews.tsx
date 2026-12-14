import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { bankAnswers, bankRefusalOf, refundRefusals, wordsOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useState } from 'react'
import { Link } from 'react-router'
import {
  actOnRemittanceReview,
  findRemittanceReviews,
  reasonCodes,
  reviewReasons,
  type ReasonCode,
  type RemittanceReview,
  type RemittanceReviewAction,
} from '../api/remittanceReview'
import { isApproval, waitingFor } from '../api/approval'
import { useAccess } from '../permissions'
import { sections } from './waiting'

const closings: Partial<Record<string, string>> = {
  BANK_VOIDED: 'The bank cancelled the transfer, so the sender was refunded. ',
  CLOSED_WITHOUT_THE_BANK:
    'The bank did not answer the cancel, so you closed the transfer as not paid and the sender was refunded. The sweep keeps asking the bank. ',
  REFUND_CLOSED: 'The ledger still refuses the refund, so you closed it and the sender stays debited. ',
  LEDGER_REFUNDED:
    'The ledger took the refund now, so the sender has the money back and nothing was closed by hand. ',
  ALREADY_REFUNDED:
    'The ledger answered that another request already refunded the sender, so nothing was closed by hand. ',
}

function Actions({ review }: { review: RemittanceReview }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const act = useMutation({
    mutationFn: actOnRemittanceReview,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['remittance-reviews'] })
    },
  })
  const send = (action: RemittanceReviewAction['action']) => {
    act.mutate({
      remittanceId: review.remittanceId,
      action,
      reasonCode,
      reason: reason.trim(),
      reference: reference.trim(),
    })
  }
  const blocked = act.isPending || reason.trim() === ''
  const mismatch = review.reviewReason === 'BANK_ANSWER_MISMATCH'
  const paidTwice = review.reviewReason === 'REFUNDED_BUT_PAID'
  const refundRefused = review.reviewReason === 'REFUND_REFUSED'
  const closes = review.reviewReason === 'BANK_STILL_PROCESSING' || review.reviewReason === 'BANK_NOT_REACHED'
  const unproven = blocked || reference.trim() === ''
  return (
    <div className="stack">
      <label>
        Reason code for {review.requestId}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {review.requestId}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for {review.requestId}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        {paidTwice ? (
          <button
            type="button"
            disabled={unproven}
            onClick={() => {
              send('acknowledge-refunded-but-paid')
            }}
          >
            Acknowledge the money claimed back
          </button>
        ) : mismatch ? (
          <button
            type="button"
            disabled={unproven}
            onClick={() => {
              send('confirm-bank-mismatch')
            }}
          >
            Confirm the bank mismatch
          </button>
        ) : (
          <>
            <button
              type="button"
              disabled={blocked}
              onClick={() => {
                send('retry')
              }}
            >
              Try again
            </button>
            {refundRefused ? (
              <button
                type="button"
                disabled={unproven}
                onClick={() => {
                  send('close-refused-refund')
                }}
              >
                Close the refused refund
              </button>
            ) : (
              <button
                type="button"
                disabled={unproven || review.state === 'REQUESTED'}
                onClick={() => {
                  send('refund')
                }}
              >
                Refund the sender
              </button>
            )}
            {closes ? (
              <>
                <button
                  type="button"
                  disabled={unproven}
                  onClick={() => {
                    send('close-as-paid')
                  }}
                >
                  Close as paid
                </button>
                <button
                  type="button"
                  disabled={unproven}
                  onClick={() => {
                    send('close-as-not-paid')
                  }}
                >
                  Close as not paid
                </button>
              </>
            ) : null}
          </>
        )}
      </div>
      {act.data && isApproval(act.data) ? (
        <p className="notice notice-success" role="status">
          {waitingFor(act.data)}
        </p>
      ) : act.data ? (
        <p className="notice notice-success" role="status">
          {act.data.decidedBy === 'BANK'
            ? `The bank answered: ${wordsOf(bankAnswers, act.data.bankAnswer)}. Its answer decided instead of yours. `
            : null}
          {act.data.outcome === undefined ? null : closings[act.data.outcome]}
          The remittance is now {act.data.remittanceStatus}.
        </p>
      ) : null}
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </div>
  )
}

function RefundRefusal({ review }: { review: RemittanceReview }) {
  if (review.refundRefusal === null) return null
  return (
    <>
      <br />
      <span>Refund refusal: {wordsOf(refundRefusals, review.refundRefusal)}</span>
    </>
  )
}

function BankAnswer({ review }: { review: RemittanceReview }) {
  if (review.bankAnswer === null) return null
  return (
    <>
      <br />
      Bank answer: {wordsOf(bankAnswers, review.bankAnswer)}
      {review.refusalCode === null ? null : (
        <>
          <br />
          Refusal: {bankRefusalOf(review.refusalCode, review.refusalMessage)}
        </>
      )}
    </>
  )
}

export function RemittanceReviews() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('remittanceAfter')
  const reviews = useQuery({
    queryKey: ['remittance-reviews', mark.after],
    queryFn: () => findRemittanceReviews(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = reviews.data?.reviews ?? []
  const total = reviews.data?.total ?? 0
  return (
    <section aria-labelledby={sections.remittances}>
      <h2 id={sections.remittances}>Remittances</h2>
      <p className="summary">
        Remittances the sweep gave up on, transfers the bank has processed for too long, transfers whose inquiry has not
        reached the bank for too long, and transfers the bank refused although their money moved. Trying again asks the
        bank about a transfer before it sends anything, and sends the call that got no answer once more. A refund gives
        the sender the amount back through the ledger with the reference of the evidence, and is off while nobody knows
        whether the sender was debited. A refund or a closing above an amount, or after a staff member acted alone on
        enough money today, waits on the Approvals page for a second person, and above a larger amount also for an
        admin. A
        transfer the bank still processes or that the inquiry does not reach is closed as paid or as not paid with the
        reference of the evidence from the bank. Both ask the bank once more first, and a settled answer of the bank
        decides instead of the person. Closing as not paid asks the bank to cancel the transfer before it refunds the
        sender, and when the bank does not answer the cancel the person closes it and the sweep keeps asking the bank.
        A remittance the bank paid after that went out twice: claim the money back, then acknowledge it with the
        reference of the evidence. A mismatch with the bank is only confirmed, with the reference of the evidence from
        the bank. A refund the ledger refuses is listed at once with the reason of the ledger: trying again asks the
        ledger once more, and closing the refused refund, with the reference of the evidence of what was done for the
        sender, asks the ledger first and lets its answer decide when it takes the refund now. Every action is recorded with its reason code, reason and reference, and the record
        is never changed.
      </p>
      <ErrorNotice error={reviews.error} />
      {total === 1 ? <p className="muted">1 remittance waits for review.</p> : null}
      {total > 1 ? <p className="muted">{total} remittances wait for review, the oldest first.</p> : null}
      {reviews.data?.total === 0 ? <p className="empty">No remittance needs review.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Remittance</th>
              <th>Sender</th>
              <th>Amount</th>
              <th>Requested</th>
              <th>State</th>
              <th>Why it is listed</th>
              <th>Waits for</th>
              {editMembers ? <th>Remittance action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((review) => (
              <tr key={review.remittanceId}>
                <td>{review.requestId}</td>
                <td>
                  <Link to={`/members/${encodeURIComponent(review.fromMembershipId)}`}>{review.fromMembershipId}</Link>
                </td>
                <td>{formatWon(review.amount)}</td>
                <td>{formatDateTime(review.requestedAt)}</td>
                <td>{review.state}</td>
                <td>{reviewReasons[review.reviewReason]}</td>
                <td>
                  {review.lastError}
                  <RefundRefusal review={review} />
                  <BankAnswer review={review} />
                </td>
                {editMembers ? (
                  <td>
                    <Actions review={review} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager mark={mark} nextAfter={reviews.data?.nextAfter} busy={reviews.isFetching} label="Pages of the remittances to review" />
    </section>
  )
}
