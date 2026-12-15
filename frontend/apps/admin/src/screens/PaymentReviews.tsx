import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useState } from 'react'
import { Link } from 'react-router'
import { closePaymentReview, findPaymentReviews, retryPaymentReview, type PaymentReview } from '../api/paymentReview'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { sections } from './waiting'

const closedAs = {
  VOIDED: 'The debit was voided before it applied, so the payment is now FAILED and the payer was not debited.',
  FAILED: 'The debit had failed, so the payment is now FAILED and the payer was not debited.',
  APPLIED: 'The debit had been applied, so the payment is now PAID and the payer stays debited.',
}

function Actions({ review }: { review: PaymentReview }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const retry = useMutation({
    mutationFn: retryPaymentReview,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['payment-reviews'] })
    },
  })
  const close = useMutation({
    mutationFn: closePaymentReview,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['payment-reviews'] })
    },
  })
  const pending = retry.isPending || close.isPending
  const action = () => ({
    paymentId: review.paymentId,
    reasonCode,
    reason: reason.trim(),
    reference: reference.trim(),
  })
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
        <button
          type="button"
          disabled={pending || reason.trim() === ''}
          onClick={() => {
            retry.mutate(action())
          }}
        >
          Try the payment again
        </button>
        <button
          type="button"
          disabled={pending || reason.trim() === ''}
          onClick={() => {
            close.mutate(action())
          }}
        >
          Void the debit and close
        </button>
      </div>
      {close.data ? (
        <p className="notice notice-success" role="status">
          {closedAs[close.data.debit]}
        </p>
      ) : null}
      {retry.data ? (
        <p className="notice notice-success" role="status">
          The payment is now {retry.data.paymentStatus}.
        </p>
      ) : null}
      <Sending pending={pending} />
      <ErrorNotice error={retry.error} />
      <ErrorNotice error={close.error} />
    </div>
  )
}

export function PaymentReviews() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('paymentAfter')
  const reviews = useQuery({
    queryKey: ['payment-reviews', mark.after],
    queryFn: () => findPaymentReviews(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = reviews.data?.reviews ?? []
  const total = reviews.data?.total ?? 0
  const said = useRowIdShortcut()
  return (
    <section aria-labelledby={sections.payments}>
      <h2 id={sections.payments}>Payments</h2>
      <p className="summary">
        Payments the sweep gave up on: money-service never said whether the payer was debited. Trying again sends the
        same debit once more, which debits once, and the payment ends paid or failed. Closing asks money-service to
        void that debit first: a debit that never applied can no longer apply and the payment ends failed, and a debit
        that had been applied finishes the payment as paid. While money-service does not answer, the payment stays
        here. Every try and every close is recorded with its reason code, reason and reference.
      </p>
      <ErrorNotice error={reviews.error} />
      {total === 1 ? <p className="muted">1 payment waits for review.</p> : null}
      {total > 1 ? <p className="muted">{total} payments wait for review, the oldest first.</p> : null}
      {reviews.data?.total === 0 ? <p className="empty">No payment needs review.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payment</th>
              <th>Payer</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Requested</th>
              <th>Waits for</th>
              {editMembers ? <th>Payment action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((review) => (
              <tr key={review.paymentId}>
                <td>
                  <PublicId id={review.publicId ?? null} internal={review.paymentId} />{' '}
                  <span className="muted">{review.requestId}</span>
                </td>
                <td>
                  <Link to={`/members/${encodeURIComponent(review.requestMembershipId)}`}>
                    {review.requestMembershipId}
                  </Link>
                </td>
                <td>{review.franchiseId}</td>
                <td>{formatWon(review.amount)}</td>
                <td>{formatDateTime(review.requestedAt)}</td>
                <td>{review.lastError}</td>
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
      <QueuePager mark={mark} nextAfter={reviews.data?.nextAfter} busy={reviews.isFetching} label="Pages of the payments to review" />
      <CopiedNotice said={said} />
    </section>
  )
}
