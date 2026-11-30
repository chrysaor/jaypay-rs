import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useRef } from 'react'
import { findMerchants, type PublicMembership } from '../api/members'
import { requestPayment } from '../api/payment'
import { useMember } from '../session'

type Order = { franchiseId: string; requestPrice: number }

function labelsOf(merchants: readonly PublicMembership[]) {
  const named = (merchant: PublicMembership) => merchant.name ?? `Merchant ${merchant.membershipId}`
  const shared = (merchant: PublicMembership) => merchants.filter((other) => named(other) === named(merchant)).length > 1
  return new Map(
    merchants.map((merchant) => [
      merchant.membershipId,
      shared(merchant) ? `${named(merchant)} (ID ${merchant.membershipId})` : named(merchant),
    ]),
  )
}

export function Pay() {
  const { membershipId } = useMember()
  const queryClient = useQueryClient()
  const pending = useRef<(Order & { requestId: string }) | null>(null)
  const merchants = useQuery({ queryKey: ['merchants'], queryFn: findMerchants })
  const offered = (merchants.data ?? []).filter((merchant) => merchant.membershipId !== membershipId)
  const labels = labelsOf(offered)
  const merchantName = (franchiseId: string) => labels.get(franchiseId) ?? `Merchant ${franchiseId}`
  const pay = useMutation({
    mutationFn: (order: Order) => {
      if (pending.current?.franchiseId !== order.franchiseId || pending.current.requestPrice !== order.requestPrice) {
        pending.current = { ...order, requestId: crypto.randomUUID() }
      }
      return requestPayment({ requestId: pending.current.requestId, requestMembershipId: membershipId, ...order })
    },
    onSuccess: () => {
      pending.current = null
      return queryClient.invalidateQueries({ queryKey: ['balance', membershipId] })
    },
  })
  const payment = pay.data
  return (
    <>
      <h1>Pay</h1>
      <Card title="Pay a merchant">
        {merchants.isPending ? <p className="muted">Loading...</p> : null}
        <ErrorNotice error={merchants.error} />
        {merchants.isSuccess && offered.length === 0 ? (
          <p className="notice notice-info">
            No merchant takes JayPay yet. A merchant shows up here once a business signs up for JayPay.
          </p>
        ) : null}
        {offered.length > 0 ? (
          <form
            className="stack"
            onSubmit={(event) => {
              const form = readForm(event)
              pay.mutate({ franchiseId: form.text('franchiseId'), requestPrice: form.number('requestPrice') })
            }}
          >
            <label>
              Merchant
              <select name="franchiseId" required defaultValue="">
                <option value="" disabled>
                  Choose a merchant
                </option>
                {offered.map((merchant) => (
                  <option key={merchant.membershipId} value={merchant.membershipId}>
                    {merchantName(merchant.membershipId)}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Amount
              <input name="requestPrice" type="number" min="1" step="1" required />
            </label>
            <button className="primary" disabled={pay.isPending}>
              Pay
            </button>
          </form>
        ) : null}
        {payment?.paymentStatus === 'PAID' ? (
          <div className="receipt" role="status">
            <p className="receipt-title">Payment #{payment.paymentId} approved</p>
            <dl className="details">
              <dt>Amount</dt>
              <dd>{formatWon(payment.requestPrice)}</dd>
              <dt>Merchant</dt>
              <dd>{merchantName(payment.franchiseId)}</dd>
              <dt>Approved at</dt>
              <dd>{formatDateTime(payment.approvedAt)}</dd>
            </dl>
          </div>
        ) : null}
        {payment?.paymentStatus === 'FAILED' ? (
          <div className="notice notice-error" role="alert">
            Payment #{payment.paymentId} was declined: your wallet holds less than {formatWon(payment.requestPrice)}.
          </div>
        ) : null}
        <ErrorNotice error={pay.error} />
      </Card>
    </>
  )
}
