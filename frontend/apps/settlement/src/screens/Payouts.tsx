import { useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { bankRefusalOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { findPayouts, isPayoutMark, payoutStatuses, type Payout, type PayoutStatus } from '../api/payout'
import { exportPaths, withFilter } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { formatWaiting } from '../format'
import { useMemberId } from '../permissions'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useStepTrail } from '@jaypay/ui/trail'

const statusLabels: Record<PayoutStatus, string> = {
  CLOSED_BUT_PAID: 'Paid by the bank after a close as not paid',
  UNCONFIRMED: 'Unconfirmed',
  REFUSED: 'Refused',
  PAID_DESPITE_REFUSAL: 'Paid despite a refusal',
  NOT_SENT: 'Not sent',
  PAID: 'Paid',
  CLOSED_AS_PAID: 'Closed as paid',
  CLOSED_AS_NOT_PAID: 'Closed as not paid',
}

const outcomes: Record<string, string> = {
  BANK_VOIDED: 'The bank voided it',
  BANK_SAID_NOT_PAID: 'The bank said it was not paid',
  CLOSED_WITHOUT_THE_BANK: 'Closed without the bank',
}

function payoutStatusOf(value: string | null): PayoutStatus {
  return payoutStatuses.find((status) => status === value) ?? 'UNCONFIRMED'
}

function movementOf(payout: Payout): string | null {
  if (payout.transactionNumber === null || payout.transactionNumber === undefined) return null
  const moved = `bank transaction ${String(payout.transactionNumber)}`
  return payout.returnNumber === null || payout.returnNumber === undefined
    ? moved
    : `${moved}, returned as ${String(payout.returnNumber)}`
}

function accountOf(payout: Payout): string {
  return payout.bankName === null || payout.bankAccountNumber === null
    ? 'Registered payout account'
    : `${payout.bankName} ${payout.bankAccountNumber}`
}

function paymentsOf(payout: Payout): string {
  if (payout.paymentId !== null) return `#${String(payout.paymentId)}, attempt ${String(payout.attempt)}`
  return payout.paymentCount === 1 ? '1 payment' : `${String(payout.paymentCount)} payments`
}

function paymentStatusOf(payout: Payout): string {
  if (payout.paymentStatus === null) return '-'
  return payout.lastAttempt ? payout.paymentStatus : `${payout.paymentStatus}, a later attempt followed`
}

export function Payouts() {
  const memberId = useMemberId()
  const queryClient = useQueryClient()
  const [params, setParams] = useSearchParams()
  const status = payoutStatusOf(params.get('status'))
  const trail = useStepTrail(isPayoutMark)
  const payouts = useQuery({
    queryKey: ['payouts', status, trail.before],
    queryFn: () => findPayouts(status, trail.before),
    placeholderData: (previous, query) => (query?.queryKey[1] === status ? previous : undefined),
  })
  const rows = payouts.data?.payouts ?? []
  const said = useRowIdShortcut()
  return (
    <>
      <div className="heading-row">
        <h1>Payouts</h1>
        <button
          type="button"
          onClick={() => {
            void queryClient.invalidateQueries({ queryKey: ['payouts'] })
          }}
        >
          Refresh
        </button>
      </div>
      <p className="summary">
        The payouts of a status, newest first, fifty a page. A payout is one transfer to the bank account of a merchant,
        under one request id. A batch pays the payments of one merchant for one payout day in one transfer.
        banking-service sends it once the ledger lets it go, and the ledger confirms it from the evidence of the bank.
        While it is unconfirmed it waits for the ledger, which a stop, a verification of the round or a limit that is
        missing or used up holds back, or for the answer of the bank. This page cannot tell which. The payments of a
        batch that was refused, not sent or closed as not paid go into a later batch. A batch the bank sent back stays
        paid and names the transaction of its return.
      </p>
      <p className="summary">
        A payout of one payment was sent before the batches and is kept as it ended. It stands after the batches, names
        its payment and its attempt, and says when a person acknowledged it. This page reads and has no action.
      </p>
      <div className="toolbar">
        <label>
          Payout status
          <select
            value={status}
            onChange={(event) => {
              const next = new URLSearchParams(params)
              next.set('status', event.target.value)
              next.delete('trail')
              setParams(next)
            }}
          >
            {payoutStatuses.map((each) => (
              <option key={each} value={each}>
                {statusLabels[each]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <ExportMenu what="the payouts of this status" path={withFilter(exportPaths.payouts, { status })} />
      <ErrorNotice error={payouts.error} />
      {payouts.data?.payouts.length === 0 ? <p className="empty">No payout has this status.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payout</th>
              <th>Payment</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Account</th>
              <th>Requested</th>
              <th>Answered</th>
              <th>Refusal</th>
              <th>Closed as not paid</th>
              <th>Payment status</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((payout) => (
              <tr key={payout.requestId}>
                <td>
                  {payout.payoutId === null ? (
                    <strong>Batch of {payout.payoutDay}</strong>
                  ) : (
                    <PublicId id={payout.publicId ?? null} internal={payout.payoutId} />
                  )}{' '}
                  <span className="muted">{payout.requestId}</span>
                </td>
                <td>{paymentsOf(payout)}</td>
                <td>{memberId(payout.merchantId)}</td>
                <td>{formatWon(payout.amount)}</td>
                <td>{accountOf(payout)}</td>
                <td>{formatDateTime(payout.requestedAt)}</td>
                <td>
                  {payout.answeredAt === null
                    ? `Not yet, ${formatWaiting(payout.waitingSeconds)}`
                    : formatDateTime(payout.answeredAt)}
                  {movementOf(payout) === null ? null : <div className="muted">{movementOf(payout)}</div>}
                  {payout.acknowledgedAt === null ? null : (
                    <div className="muted">Acknowledged {formatDateTime(payout.acknowledgedAt)}</div>
                  )}
                </td>
                <td>{payout.refusalCode === null ? 'None' : bankRefusalOf(payout.refusalCode, payout.refusalMessage)}</td>
                <td>{payout.outcome === null ? '-' : (outcomes[payout.outcome] ?? payout.outcome)}</td>
                <td>{paymentStatusOf(payout)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={payouts.data?.nextBefore} busy={payouts.isFetching} />
      <CopiedNotice said={said} />
    </>
  )
}
