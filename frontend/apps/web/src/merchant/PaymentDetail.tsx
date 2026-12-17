import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { useCopyIdShortcut } from '@jaypay/ui/ids'
import { useQuery } from '@tanstack/react-query'
import { Link, useParams } from 'react-router'
import { findRefundsOfPayment, type Received } from '../api/merchant'
import { findPayment } from './paymentPath'
import { orderText } from './order'
import { merchantUnpaidReasons, wordsOf } from '@jaypay/ui/words'
import { refundStatusText } from './refundStatus'
import { useMerchant } from './useMerchant'

function RefundsOf({ payment }: { payment: Received }) {
  const refunds = useQuery({
    queryKey: ['payment-refunds', payment.paymentId],
    queryFn: () => findRefundsOfPayment(payment.paymentId),
  })
  const kept = refunds.data?.refunds.filter((refund) => refund.refundStatus !== 'REFUSED') ?? []
  return (
    <Card title="Refunds of this payment">
      <ErrorNotice error={refunds.error} />
      {refunds.data ? (
        <p className="muted">
          {refunds.data.refunds.length} refunds, {formatWon(kept.reduce((sum, refund) => sum + refund.amount, 0))} not refused.
        </p>
      ) : null}
      {refunds.data && refunds.data.refunds.length > 0 ? (
        <table className="table">
          <thead>
            <tr>
              <th scope="col">Refund</th>
              <th scope="col">Amount</th>
              <th scope="col">Reason</th>
              <th scope="col">Status</th>
              <th scope="col">Asked at</th>
            </tr>
          </thead>
          <tbody>
            {refunds.data.refunds.map((refund) => (
              <tr key={refund.refundId}>
                <th scope="row">
                  <PublicId id={refund.publicId ?? null} fallback={refund.refundId} />
                </th>
                <td>{formatWon(refund.amount)}</td>
                <td>{refund.reason}</td>
                <td>{refundStatusText(refund.refundStatus)}</td>
                <td>{formatDateTime(refund.requestedAt)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </Card>
  )
}

export function PaymentDetail() {
  const merchantId = useMerchant()
  const { publicId = '' } = useParams()
  const found = useQuery({
    queryKey: ['merchant-payment', merchantId, publicId],
    queryFn: () => findPayment(merchantId, publicId),
  })
  const payment = found.data ?? null
  const said = useCopyIdShortcut(payment?.publicId ?? null)
  return (
    <>
      <Card title="Payment">
        <ErrorNotice error={found.error} />
        {found.isPending ? <p className="muted">Loading...</p> : null}
        {found.data === null ? <p className="muted">No payment of yours has this id.</p> : null}
        {payment ? (
          <dl className="details">
            <dt>Payment id</dt>
            <dd>
              <PublicId id={payment.publicId ?? null} fallback={payment.paymentId} whole />
            </dd>
            <dt>Order</dt>
            <dd>{orderText(payment.orderId)}</dd>
            <dt>At</dt>
            <dd>{formatDateTime(payment.requestedAt)}</dd>
            <dt>Amount</dt>
            <dd>{formatWon(payment.amount)}</dd>
            <dt>Fee</dt>
            <dd>{formatWon(payment.fee)}</dd>
            <dt>Refunded</dt>
            <dd>{formatWon(payment.refundedAmount)}</dd>
            <dt>Left to refund</dt>
            <dd>{formatWon(payment.refundableAmount)}</dd>
            <dt>Status</dt>
            <dd>{payment.paymentStatus}</dd>
            <dt>Why not paid out</dt>
            <dd>{payment.unpaidReason ? wordsOf(merchantUnpaidReasons, payment.unpaidReason) : '-'}</dd>
          </dl>
        ) : null}
        <p>
          <Link to="/merchant/payments">Back to the payments</Link>
        </p>
        <CopiedNotice said={said} />
      </Card>
      {payment ? <RefundsOf payment={payment} /> : null}
    </>
  )
}
