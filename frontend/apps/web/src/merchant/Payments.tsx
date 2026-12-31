import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { pastedId, useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { timeZone } from '@jaypay/ui/timeZone'
import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { Link, useNavigate } from 'react-router'
import { findPayouts, findReceived, type PaidOut } from '../api/merchant'
import { paymentPath } from './paymentPath'
import { orderText } from './order'
import { useMerchant } from './useMerchant'
import { lastDays, periodOf } from './period'
import { merchantUnpaidReasons, wordsOf } from '@jaypay/ui/words'

function Pages<M extends number | string>({ next, pages, onPage }: { next: M | null | undefined; pages: (M | null)[]; onPage: (pages: (M | null)[]) => void }) {
  return (
    <div className="pager">
      <button type="button" disabled={pages.length <= 1} onClick={() => { onPage(pages.slice(0, -1)); }}>
        Newer
      </button>
      <button type="button" disabled={next === null || next === undefined} onClick={() => { onPage([...pages, next ?? null]); }}>
        Older
      </button>
    </div>
  )
}

const PAYMENTS_SHOWN = 3

function paymentsNotShown(payout: PaidOut) {
  return (payout.paymentCount ?? payout.payments.length) - Math.min(payout.payments.length, PAYMENTS_SHOWN)
}

export function Payments() {
  const merchantId = useMerchant()
  const [range, setRange] = useState(lastDays(30))
  const [paymentPages, setPaymentPages] = useState<(number | null)[]>([null])
  const [payoutPages, setPayoutPages] = useState<(string | null)[]>([null])
  const [orderId, setOrderId] = useState<string | null>(null)
  const navigate = useNavigate()
  const said = useRowIdShortcut()
  const period = periodOf(range.first, range.last)
  const paymentBefore = paymentPages.at(-1) ?? null
  const payoutBefore = payoutPages.at(-1) ?? null
  const received = useQuery({
    queryKey: ['merchant-payments', merchantId, period, paymentBefore, orderId],
    queryFn: () => findReceived(merchantId, orderId === null ? period : null, { before: paymentBefore, orderId }),
  })
  const payouts = useQuery({
    queryKey: ['merchant-payouts', merchantId, period, payoutBefore],
    queryFn: () => findPayouts(merchantId, period, { before: payoutBefore }),
  })
  return (
    <>
      <Card title="Period">
        <form
          className="inline-form"
          onSubmit={(event) => {
            const form = readForm(event)
            setRange({ first: form.text('first'), last: form.text('last') })
            setPaymentPages([null])
            setPayoutPages([null])
          }}
        >
          <label>
            First day
            <input type="date" name="first" defaultValue={range.first} required />
          </label>
          <label>
            Last day
            <input type="date" name="last" defaultValue={range.last} required />
          </label>
          <button className="primary">Show</button>
        </form>
        <p className="muted">Days start at midnight in {timeZone()}.</p>
      </Card>
      <Card title="Payments">
        <form
          className="inline-form"
          onSubmit={(event) => {
            const asked = readForm(event).text('orderId').trim()
            setOrderId(asked === '' ? null : asked)
            setPaymentPages([null])
          }}
        >
          <label>
            Order id
            <input name="orderId" maxLength={64} pattern="[A-Za-z0-9_\-]*" />
          </label>
          <button className="primary">Find</button>
        </form>
        <form
          className="inline-form"
          onSubmit={(event) => {
            const asked = pastedId(readForm(event).text('publicId'))
            if (asked !== '') void navigate(`/merchant/payments/${encodeURIComponent(asked)}`)
          }}
        >
          <label>
            Payment id
            <input name="publicId" placeholder="pay_..." autoComplete="off" spellCheck={false} />
          </label>
          <button className="primary">Open the payment</button>
        </form>
        <p className="muted">An order id is found in every period. A payment a customer made without your checkout has no order id.</p>
        <ErrorNotice error={received.error} />
        {received.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Payment</th>
                <th scope="col">Order</th>
                <th scope="col">At</th>
                <th scope="col">Amount</th>
                <th scope="col">Fee</th>
                <th scope="col">Refunded</th>
                <th scope="col">Status</th>
                <th scope="col">Payout details</th>
                <th scope="col">Details</th>
              </tr>
            </thead>
            <tbody>
              {received.data.payments.map((payment) => (
                <tr key={payment.paymentId}>
                  <th scope="row">
                    <PublicId id={payment.publicId ?? null} fallback={payment.paymentId} />
                  </th>
                  <td>{orderText(payment.orderId)}</td>
                  <td>{formatDateTime(payment.requestedAt)}</td>
                  <td>{formatWon(payment.amount)}</td>
                  <td>{formatWon(payment.fee)}</td>
                  <td>{formatWon(payment.refundedAmount)}</td>
                  <td>{payment.paymentStatus}</td>
                  <td>
                    {payment.payoutReturned ? 'Payout returned' : payment.unpaidReason ? wordsOf(merchantUnpaidReasons, payment.unpaidReason) : '-'}
                  </td>
                  <td>
                    <Link to={paymentPath(payment)} aria-label={`Open payment ${payment.publicId ?? String(payment.paymentId)}`}>
                      Open
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        {received.data?.payments.length === 0 ? <p className="muted">{orderId === null ? 'No payments in this period.' : 'No payment has this order id.'}</p> : null}
        <Pages next={received.data?.nextBefore} pages={paymentPages} onPage={setPaymentPages} />
      </Card>
      <Card title="Payouts">
        <ErrorNotice error={payouts.error} />
        {payouts.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Payout</th>
                <th scope="col">Asked at</th>
                <th scope="col">Amount</th>
                <th scope="col">Account</th>
                <th scope="col">Status</th>
                <th scope="col">Why not paid</th>
                <th scope="col">Payments</th>
              </tr>
            </thead>
            <tbody>
              {payouts.data.payouts.map((payout) => (
                <tr key={payout.payoutId ?? payout.requestId}>
                  <th scope="row">
                    {payout.payoutId === null ? payout.requestId : <PublicId id={payout.publicId ?? null} fallback={payout.payoutId} />}
                  </th>
                  <td>{formatDateTime(payout.requestedAt)}</td>
                  <td>{formatWon(payout.amount)}</td>
                  <td>
                    {payout.bankName === null || payout.bankAccountNumber === null
                      ? 'Your registered account'
                      : `${payout.bankName} ${payout.bankAccountNumber}`}
                  </td>
                  <td>{payout.returned === true ? `${payout.payoutStatus}, returned by the bank` : payout.payoutStatus}</td>
                  <td>
                    {payout.notPaidReason ? wordsOf(merchantUnpaidReasons, payout.notPaidReason) : '-'}
                    {payout.refusalCode ? ` (bank code ${payout.refusalCode})` : ''}
                  </td>
                  <td>
                    {payout.payments.slice(0, PAYMENTS_SHOWN).map((payment) => (
                      <PublicId key={payment.paymentId} id={payment.publicId ?? null} fallback={payment.paymentId} />
                    ))}
                    {paymentsNotShown(payout) > 0 ? <span className="muted">and {paymentsNotShown(payout)} more</span> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        {payouts.data?.payouts.length === 0 ? <p className="muted">No payouts in this period.</p> : null}
        <Pages next={payouts.data?.nextBefore} pages={payoutPages} onPage={setPayoutPages} />
      </Card>
      <CopiedNotice said={said} />
    </>
  )
}
