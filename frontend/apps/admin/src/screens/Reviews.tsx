import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { keepPreviousData, useIsFetching, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useState } from 'react'
import { Link } from 'react-router'
import { isApproval, waitingFor } from '../api/approval'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { actOnReview, findReviews, type Review, type ReviewAction } from '../api/review'
import { useAccess } from '../permissions'
import { readServerAgain } from '../queryClient'
import { DirectTopUps } from './DirectTopUps'
import { LateWork } from './LateWork'
import { PaymentReviews } from './PaymentReviews'
import { PendingAccounts } from './PendingAccounts'
import { RemittanceReviews } from './RemittanceReviews'
import { sections, topUpStates } from './waiting'
import { WaitingWork } from './WaitingWork'

const outcomes: Record<string, string> = {
  REFUNDED: 'The bank confirmed the refund, so the top-up failed and left this list.',
  CHARGED: 'The wallet got the amount, and the top-up left this list.',
  UNCONFIRMED: 'The bank has not confirmed the refund yet.',
  REFUSED: 'The bank refused the refund.',
  NOT_ANSWERED: 'The bank did not answer.',
}

function Actions({ review }: { review: Review }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const act = useMutation({
    mutationFn: actOnReview,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['reviews'] })
    },
  })
  const send = (action: ReviewAction['action']) => {
    act.mutate({ requestId: review.requestId, action, reasonCode, reason: reason.trim(), reference: reference.trim() })
  }
  const blocked = act.isPending || reason.trim() === ''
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
          disabled={blocked}
          onClick={() => {
            send('ask-again')
          }}
        >
          Ask the bank again
        </button>
        <button
          type="button"
          disabled={blocked}
          onClick={() => {
            send('REFUNDED')
          }}
        >
          Resolve as refunded
        </button>
        <button
          type="button"
          disabled={blocked}
          onClick={() => {
            send('CHARGED')
          }}
        >
          Resolve as charged
        </button>
      </div>
      {act.data ? (
        <p className="notice notice-success" role="status">
          {isApproval(act.data) ? waitingFor(act.data) : (outcomes[act.data.outcome] ?? act.data.outcome)}
        </p>
      ) : null}
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </div>
  )
}

export function Reviews() {
  const { editMembers } = useAccess()
  const queryClient = useQueryClient()
  const fetching = useIsFetching()
  const mark = useQueueMark('topUpAfter')
  const reviews = useQuery({
    queryKey: ['reviews', mark.after],
    queryFn: () => findReviews(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = reviews.data?.reviews ?? []
  const total = reviews.data?.total ?? 0
  return (
    <>
      <div className="heading-row">
        <h1>Reviews</h1>
        <button
          type="button"
          onClick={() => {
            void readServerAgain(queryClient)
          }}
          disabled={fetching > 0}
        >
          Refresh
        </button>
      </div>
      <WaitingWork />
      <section aria-labelledby={sections.topUps}>
        <h2 id={sections.topUps}>Top-ups</h2>
        <p className="summary">
          Top-ups that a person has to finish. Refund not confirmed: the bank never said whether it refunded the charge,
          and the amount waits in the ledger until someone settles it here. Charge refused, money moved: the bank
          refused the charge although it took the money, so nothing was added to the wallet and nothing was sent back
          until someone settles it here. Deadline failed: the deadline that ends the top-up stopped after its attempts,
          and the top-up stays as it is until the deadline is run again under Late deadlines below. Every action is
          recorded with its reason code, reason and reference, and the record is never changed.
        </p>
        <ErrorNotice error={reviews.error} />
        {total === 1 ? <p className="muted">1 top-up waits for review.</p> : null}
        {total > 1 ? <p className="muted">{total} top-ups wait for review, the oldest first.</p> : null}
        {reviews.data?.total === 0 ? <p className="empty">Nothing needs review.</p> : null}
        {rows.length > 0 ? (
          <table>
            <thead>
              <tr>
                <th>Top-up</th>
                <th>Member</th>
                <th>Amount</th>
                <th>State</th>
                <th>Waiting since</th>
                <th>Tried</th>
                <th>Last answer</th>
                {editMembers ? <th>Action</th> : null}
              </tr>
            </thead>
            <tbody>
              {rows.map((review) => (
                <tr key={review.requestId}>
                  <td>{review.requestId}</td>
                  <td>
                    <Link to={`/members/${encodeURIComponent(review.membershipId)}`}>{review.membershipId}</Link>
                  </td>
                  <td>{formatWon(review.amount)}</td>
                  <td>{topUpStates[review.state] ?? review.state}</td>
                  <td>{formatDateTime(review.reviewNeededAt)}</td>
                  <td>
                    {review.attempts} {review.attempts === 1 ? 'time' : 'times'}
                  </td>
                  <td>{review.lastError ?? 'None'}</td>
                  {editMembers ? (
                    <td>
                      {review.state === 'DEADLINE_FAILED' ? (
                        'Run its deadline again under Late deadlines below.'
                      ) : (
                        <Actions review={review} />
                      )}
                    </td>
                  ) : null}
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        <QueuePager mark={mark} nextAfter={reviews.data?.nextAfter} busy={reviews.isFetching} label="Pages of the top-ups to review" />
      </section>
      <DirectTopUps />
      <RemittanceReviews />
      <PaymentReviews />
      <LateWork />
      <PendingAccounts />
    </>
  )
}
