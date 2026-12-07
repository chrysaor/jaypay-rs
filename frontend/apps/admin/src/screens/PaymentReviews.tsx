import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link } from 'react-router'
import { findPaymentReviews, retryPaymentReview, type PaymentReview } from '../api/paymentReview'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { LateWork } from './LateWork'
import { PendingAccounts } from './PendingAccounts'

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
          disabled={retry.isPending || reason.trim() === ''}
          onClick={() => {
            retry.mutate({
              paymentId: review.paymentId,
              reasonCode,
              reason: reason.trim(),
              reference: reference.trim(),
            })
          }}
        >
          Try the payment again
        </button>
      </div>
      {retry.data ? (
        <p className="notice notice-success" role="status">
          The payment is now {retry.data.paymentStatus}.
        </p>
      ) : null}
      <ErrorNotice error={retry.error} />
    </div>
  )
}

export function PaymentReviews() {
  const { editMembers } = useAccess()
  const reviews = useQuery({ queryKey: ['payment-reviews'], queryFn: findPaymentReviews })
  const rows = reviews.data ?? []
  return (
    <>
      <h2>Payments</h2>
      <p className="summary">
        Payments the sweep gave up on: money-service never said whether the payer was debited. Trying again sends the
        same debit once more, which debits once, and the payment ends paid or failed. Nothing else closes such a
        payment, because nobody knows where the money is. Every try is recorded with its reason code, reason and
        reference.
      </p>
      <ErrorNotice error={reviews.error} />
      {reviews.data?.length === 0 ? <p className="empty">No payment needs review.</p> : null}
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
                <td>{review.requestId}</td>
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
      <LateWork />
      <PendingAccounts />
    </>
  )
}
