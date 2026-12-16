import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatFeeRate } from '@jaypay/api/payment'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { pastedId, useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { readForm } from '@jaypay/ui/form'
import { Link, useSearchParams } from 'react-router'
import { findAwaitingSettlement } from '../api/settlement'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'

export function Settlement() {
  const mark = useQueueMark('after')
  const queue = useQuery({
    queryKey: ['settlement-queue', mark.after],
    queryFn: () => findAwaitingSettlement(mark.after),
    placeholderData: keepPreviousData,
  })
  const payments = queue.data?.payments ?? []
  const waiting = queue.data?.total ?? 0
  const total = payments.reduce((sum, payment) => sum + payment.requestPrice, 0)
  const payout = payments.reduce((sum, payment) => sum + payment.payout, 0)
  const [params, setParams] = useSearchParams()
  const q = params.get('q') ?? ''
  const wanted = pastedId(q).replace(/^#/, '')
  const shown = wanted
    ? payments.filter((payment) => [payment.publicId, String(payment.paymentId), payment.requestMembershipId, payment.franchiseId].includes(wanted))
    : payments
  const said = useRowIdShortcut()
  return (
    <>
      <div className="heading-row">
        <h1>Settlement</h1>
        <button
          type="button"
          onClick={() => {
            void queue.refetch()
          }}
          disabled={queue.isFetching}
        >
          Refresh
        </button>
      </div>
      <p className="summary">
        The settlement batch pays each merchant. A payment leaves this list once the bank confirms its transfer.
      </p>
      <ErrorNotice error={queue.error} />
      {queue.data?.total === 0 ? <p className="empty">No payments are awaiting settlement.</p> : null}
      {payments.length > 0 ? (
        <>
          <p className="summary">
            {waiting} {waiting === 1 ? 'payment' : 'payments'} awaiting settlement, the oldest first. This page holds{' '}
            {formatWon(total)} in total, {formatWon(payout)} to pay out.
          </p>
          <form
            className="toolbar"
            onSubmit={(event) => {
              const search = pastedId(readForm(event).text('q'))
              const next = new URLSearchParams(params)
              if (search) next.set('q', search)
              else next.delete('q')
              setParams(next)
            }}
          >
            <label className="grow">
              Payment, member or merchant ID on this page
              <input name="q" defaultValue={q} key={q} />
            </label>
            <button className="primary">Search</button>
          </form>
          {shown.length === 0 ? <p className="empty">No payment on this page matches this search.</p> : null}
          {shown.length > 0 ? (
            <>
              <table>
                <thead>
                  <tr>
                    <th>Payment</th>
                    <th>Member</th>
                    <th>Merchant</th>
                    <th>Amount</th>
                    <th>Fee rate</th>
                    <th>Fee</th>
                    <th>Payout</th>
                    <th>Approved at</th>
                    <th>Status</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((payment) => (
                    <tr key={payment.paymentId}>
                      <td>
                        <PublicId id={payment.publicId ?? null} internal={payment.paymentId} />
                      </td>
                      <td>
                        <Link to={`/members/${encodeURIComponent(payment.requestMembershipId)}`}>{payment.requestMembershipId}</Link>
                      </td>
                      <td>
                        <Link to={`/members/${encodeURIComponent(payment.franchiseId)}`}>{payment.franchiseId}</Link>
                      </td>
                      <td>{formatWon(payment.requestPrice)}</td>
                      <td>{formatFeeRate(payment.feeRateBasisPoints)}</td>
                      <td>{formatWon(payment.fee)}</td>
                      <td>{formatWon(payment.payout)}</td>
                      <td>{formatDateTime(payment.approvedAt)}</td>
                      <td>
                        <StatusBadge tone="warn">Awaiting payout</StatusBadge>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          ) : null}
        </>
      ) : null}
      <QueuePager mark={mark} nextAfter={queue.data?.nextAfter} busy={queue.isFetching} label="Pages of the payments awaiting settlement" />
      <CopiedNotice said={said} />
    </>
  )
}
