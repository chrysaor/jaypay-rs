import { PublicId } from '@jaypay/ui/PublicId'
import { Card } from '@jaypay/ui/Card'
import { ServerError } from '@jaypay/api/client'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useDeferredValue, useRef, useState } from 'react'
import { findMerchants, MERCHANTS_SHOWN, type PublicMembership } from '../api/members'
import { requestPayment } from '../api/payment'
import { useMember } from '../session'

type Order = { franchiseId: string; requestPrice: number }

function withoutAccount(error: Error | null) {
  return error instanceof ServerError && error.code === 'INVALID_PAYER'
    ? new Error('Link a bank account first. You can pay once it is linked.', { cause: error })
    : error
}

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
  const [typed, setTyped] = useState('')
  const name = useDeferredValue(typed).trim()
  const [paidTo, setPaidTo] = useState('')
  const [chosen, setChosen] = useState('')
  const merchants = useQuery({
    queryKey: ['merchants', name],
    queryFn: () => findMerchants(name),
    placeholderData: keepPreviousData,
  })
  const offered = (merchants.data?.merchants ?? []).filter((merchant) => merchant.membershipId !== membershipId)
  const labels = labelsOf(offered)
  const choice = offered.some((merchant) => merchant.membershipId === chosen) ? chosen : ''
  const merchantName = (franchiseId: string) => labels.get(franchiseId) ?? `Merchant ${franchiseId}`
  const searched = merchants.isSuccess && !merchants.isPlaceholderData
  const pay = useMutation({
    mutationFn: (order: Order) => {
      setPaidTo(merchantName(order.franchiseId))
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
        {searched && name === '' && offered.length === 0 ? (
          <p className="notice notice-info">
            No merchant takes JayPay yet. A merchant shows up here once a business signs up for JayPay.
          </p>
        ) : null}
        {typed !== '' || offered.length > 0 ? (
          <label>
            Find a merchant
            <input
              type="search"
              value={typed}
              onChange={(event) => {
                setTyped(event.target.value)
                setChosen('')
              }}
            />
          </label>
        ) : null}
        {searched && name !== '' && offered.length === 0 ? <p className="muted">No merchant has a name with "{name}".</p> : null}
        {searched && merchants.data.nextBefore !== null ? (
          <p className="muted">More merchants match than the {MERCHANTS_SHOWN} newest shown here. Type more of the name to find another.</p>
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
              <select
                name="franchiseId"
                required
                value={choice}
                onChange={(event) => {
                  setChosen(event.target.value)
                }}
              >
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
            <p className="receipt-title">Payment approved</p>
            <dl className="details">
              <dt>Payment id</dt>
              <dd>
                <PublicId id={payment.publicId ?? null} fallback={payment.paymentId} whole />
              </dd>
              <dt>Amount</dt>
              <dd>{formatWon(payment.requestPrice)}</dd>
              <dt>Merchant</dt>
              <dd>{paidTo}</dd>
              <dt>Approved at</dt>
              <dd>{formatDateTime(payment.approvedAt)}</dd>
            </dl>
          </div>
        ) : null}
        {payment?.paymentStatus === 'FAILED' ? (
          <div className="notice notice-error" role="alert">
            Payment {payment.publicId ?? payment.paymentId} was declined: your wallet holds less than {formatWon(payment.requestPrice)}.
          </div>
        ) : null}
        <ErrorNotice error={withoutAccount(pay.error)} />
      </Card>
    </>
  )
}
