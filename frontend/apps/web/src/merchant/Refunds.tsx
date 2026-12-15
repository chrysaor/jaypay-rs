import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { pastedId, useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link } from 'react-router'
import { askRefund, findPaymentByPublicId, findRefundControls, findRefunds, type NewRefund } from '../api/merchant'
import { paymentPath } from './paymentPath'
import { orderText } from './order'
import { refundStatusText } from './refundStatus'
import { useMerchant } from './useMerchant'

const refundReasons = [
  { value: 'REQUESTED_BY_CUSTOMER', label: 'The customer asked' },
  { value: 'DUPLICATE', label: 'Paid twice' },
  { value: 'FRAUDULENT', label: 'Fraud' },
  { value: 'MERCHANT_REQUEST', label: 'Our own decision' },
]

type Asked = Omit<NewRefund, 'paymentId'> & { payment: string; key: string }

const NOT_FOUND = 'No payment of yours has this id.'

async function paymentIdOf(merchantId: string, payment: string) {
  if (/^[0-9]+$/.test(payment)) return Number(payment)
  const found = await findPaymentByPublicId(merchantId, payment)
  if (found === null) throw new Error(NOT_FOUND)
  return found.paymentId
}

export function Refunds() {
  const merchantId = useMerchant()
  const queryClient = useQueryClient()
  const controls = useQuery({ queryKey: ['refund-controls', merchantId], queryFn: () => findRefundControls(merchantId) })
  const trail = useTrail()
  const refunds = useQuery({
    queryKey: ['merchant-refunds', merchantId, trail.before],
    queryFn: () => findRefunds(merchantId, { before: trail.before }),
    placeholderData: keepPreviousData,
  })
  const said = useRowIdShortcut()
  const [asked, setAsked] = useState<Asked | null>(null)
  const ask = useMutation({
    mutationFn: async ({ payment, key, ...refund }: Asked) => askRefund({ ...refund, paymentId: await paymentIdOf(merchantId, payment) }, key),
    onSuccess: () => {
      setAsked(null)
      void queryClient.invalidateQueries({ queryKey: ['merchant-refunds', merchantId] })
    },
  })
  return (
    <>
      <Card title="Refund settings">
        <ErrorNotice error={controls.error} />
        {controls.data ? (
          <dl className="details">
            <dt>Refunds</dt>
            <dd>{controls.data.refundsEnabled ? 'On' : 'Off. Ask JayPay to switch them on.'}</dd>
            <dt>Amount a day without approval</dt>
            <dd>{controls.data.dailyAmountLimit === null ? 'No limit' : formatWon(controls.data.dailyAmountLimit)}</dd>
            <dt>Refunds a day without approval</dt>
            <dd>{controls.data.dailyCountLimit === null ? 'No limit' : controls.data.dailyCountLimit}</dd>
          </dl>
        ) : null}
        <p className="muted">A refund over a limit of the day waits until an operator of JayPay approves or refuses it.</p>
      </Card>
      <Card title="Ask for a refund">
        <form
          className="stack"
          onSubmit={(event) => {
            const form = readForm(event)
            const refund = { payment: pastedId(form.text('payment')), amount: form.number('amount'), reason: form.text('reason'), memo: form.text('memo') }
            const same = asked && asked.payment === refund.payment && asked.amount === refund.amount && asked.reason === refund.reason && asked.memo === refund.memo
            const next = same ? asked : { ...refund, key: crypto.randomUUID() }
            setAsked(next)
            ask.mutate(next)
          }}
        >
          <label>
            Payment
            <input name="payment" placeholder="pay_..." autoComplete="off" spellCheck={false} pattern="\s*(pay_[0-9a-f]{32}|[0-9]+)\s*" required />
          </label>
          <label>
            Amount
            <input name="amount" type="number" min="1" step="1" required />
          </label>
          <label>
            Reason
            <select name="reason" defaultValue="REQUESTED_BY_CUSTOMER">
              {refundReasons.map((reason) => (
                <option key={reason.value} value={reason.value}>
                  {reason.label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Note for your records
            <input name="memo" maxLength={500} />
          </label>
          <button className="primary" disabled={ask.isPending}>
            Ask for the refund
          </button>
        </form>
        <ErrorNotice error={ask.error} />
        {ask.data ? (
          <p role="status">
            Refund {ask.data.publicId ?? ask.data.refundId} of payment {ask.data.paymentPublicId ?? ask.data.paymentId}: {refundStatusText(ask.data.refundStatus)}
            {ask.data.refusalReason ? ` (${ask.data.refusalReason})` : ''}
          </p>
        ) : null}
      </Card>
      <Card title="Refunds">
        <ErrorNotice error={refunds.error} />
        {refunds.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Refund</th>
                <th scope="col">Payment</th>
                <th scope="col">Order</th>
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
                  <td>
                    <PublicId id={refund.paymentPublicId ?? null} fallback={refund.paymentId} />
                    <Link
                      to={paymentPath({ paymentId: refund.paymentId, publicId: refund.paymentPublicId })}
                      aria-label={`Open payment ${refund.paymentPublicId ?? String(refund.paymentId)}`}
                    >
                      Open
                    </Link>
                  </td>
                  <td>{orderText(refund.orderId)}</td>
                  <td>{formatWon(refund.amount)}</td>
                  <td>{refund.reason}</td>
                  <td>
                    {refundStatusText(refund.refundStatus)}
                    {refund.refusalReason ? ` (${refund.refusalReason})` : ''}
                  </td>
                  <td>{formatDateTime(refund.requestedAt)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : null}
        {refunds.data?.refunds.length === 0 ? <p className="muted">No refunds yet.</p> : null}
        <CopiedNotice said={said} />
        <CursorPager trail={trail} nextBefore={refunds.data?.nextBefore} busy={refunds.isFetching} />
      </Card>
    </>
  )
}
