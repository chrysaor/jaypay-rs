import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatFeeRate } from '@jaypay/api/payment'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { readForm } from '@jaypay/ui/form'
import { Link, useSearchParams } from 'react-router'
import { findAwaitingSettlement } from '../api/settlement'
import { Pager, PastLastPage } from '../Pager'
import { pageCount, pageOf, rowsOfPage } from '../pages'

export function Settlement() {
  const queue = useQuery({ queryKey: ['settlement-queue'], queryFn: findAwaitingSettlement })
  const payments = queue.data ?? []
  const total = payments.reduce((sum, payment) => sum + payment.requestPrice, 0)
  const payout = payments.reduce((sum, payment) => sum + payment.payout, 0)
  const [params, setParams] = useSearchParams()
  const q = params.get('q') ?? ''
  const page = pageOf(params.get('page'))
  const wanted = q.replace(/^#/, '')
  const found = wanted
    ? payments.filter((payment) => [String(payment.paymentId), payment.requestMembershipId, payment.franchiseId].includes(wanted))
    : payments
  const pages = pageCount(found.length)
  const shown = rowsOfPage(found, page)
  const open = (nextPage: number) => {
    setParams({ ...(q ? { q } : {}), ...(nextPage > 1 ? { page: String(nextPage) } : {}) })
  }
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
      {queue.data?.length === 0 ? <p className="empty">No payments are awaiting settlement.</p> : null}
      {payments.length > 0 ? (
        <>
          <p className="summary">
            {payments.length} {payments.length === 1 ? 'payment' : 'payments'} awaiting settlement, {formatWon(total)}{' '}
            in total, {formatWon(payout)} to pay out
          </p>
          <form
            className="toolbar"
            onSubmit={(event) => {
              const search = readForm(event).text('q')
              setParams(search ? { q: search } : {})
            }}
          >
            <label className="grow">
              Payment, member or merchant ID
              <input name="q" defaultValue={q} key={q} />
            </label>
            <button className="primary">Search</button>
          </form>
          {found.length === 0 ? <p className="empty">No payment matches this search.</p> : null}
          {found.length > 0 && shown.length === 0 ? <PastLastPage page={page} pages={pages} onOpen={open} /> : null}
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
                      <td>#{payment.paymentId}</td>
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
                        <span className="badge badge-warn">Awaiting payout</span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              <Pager page={page} pages={pages} onOpen={open} />
            </>
          ) : null}
        </>
      ) : null}
    </>
  )
}
