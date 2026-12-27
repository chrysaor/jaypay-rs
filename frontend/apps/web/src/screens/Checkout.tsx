import { ServerError } from '@jaypay/api/client'
import { Card } from '@jaypay/ui/Card'
import { PublicId } from '@jaypay/ui/PublicId'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, type ReactNode } from 'react'
import { Link, useParams } from 'react-router'
import { approveCheckout, findCheckout, type Checkout as Session } from '../api/checkout'
import { findBalance } from '../api/money'
import { leaveFor } from '../leave'
import { useMemberName } from '../names'
import { returnAddress } from '../returnUrl'
import { useMember } from '../session'

const returnAfter = 5000

function codeOf(error: Error | null) {
  return error instanceof ServerError ? error.code : null
}

function Ways({ shop, wallet = false }: { shop: string | null; wallet?: boolean }) {
  return (
    <p className="ways">
      {shop ? <a href={shop}>Return to the shop</a> : null}
      {wallet ? <Link to="/">Add money to your wallet</Link> : null}
    </p>
  )
}

function Over({ shop, wallet, children }: { shop: string | null; wallet?: boolean; children: ReactNode }) {
  return (
    <>
      <div className="notice notice-error" role="alert">
        {children}
      </div>
      <Ways shop={shop} wallet={wallet} />
    </>
  )
}

function Receipt({ session, merchant, shop }: { session: Session; merchant: string; shop: string | null }) {
  useEffect(() => {
    if (shop === null) return
    const timer = setTimeout(() => {
      leaveFor(shop, 'push')
    }, returnAfter)
    return () => {
      clearTimeout(timer)
    }
  }, [shop])
  return (
    <>
      <div className="receipt" role="status">
        <p className="receipt-title">Payment approved</p>
        <dl className="details">
          <dt>Payment id</dt>
          <dd>
            <PublicId id={session.paymentPublicId ?? null} fallback={session.paymentId ?? undefined} whole />
          </dd>
          <dt>Merchant</dt>
          <dd>{merchant}</dd>
          <dt>Order</dt>
          <dd>{session.orderName}</dd>
          <dt>Amount</dt>
          <dd>{formatWon(session.amount)}</dd>
        </dl>
      </div>
      {shop ? <p className="muted">You return to the shop in {returnAfter / 1000} seconds.</p> : null}
      <Ways shop={shop} />
    </>
  )
}

export function Checkout() {
  const { sessionId = '' } = useParams()
  const { membershipId } = useMember()
  const queryClient = useQueryClient()
  const sent = useRef(false)
  const opened = useQuery({ queryKey: ['checkout', sessionId], queryFn: () => findCheckout(sessionId) })
  const balance = useQuery({ queryKey: ['balance', membershipId], queryFn: () => findBalance(membershipId) })
  const merchantName = useMemberName(opened.data?.merchantId ?? null).data?.name
  const approve = useMutation({
    mutationFn: () => approveCheckout(sessionId, membershipId),
    onSettled: () => {
      sent.current = false
      void queryClient.invalidateQueries({ queryKey: ['balance', membershipId] })
    },
  })
  const pay = () => {
    if (sent.current) return
    sent.current = true
    approve.mutate()
  }

  if (opened.isPending) return <p className="muted">Loading...</p>
  if (opened.isError) return <ErrorNotice error={opened.error} />
  if (opened.data === null) return <Over shop={null}>This checkout was not found. Return to the shop and order again.</Over>

  const approved = approve.data
  const session = approved ?? opened.data
  const merchant = merchantName ?? `Merchant ${session.merchantId}`
  const shop = returnAddress(session.returnUrl, session.sessionId)
  const price = formatWon(session.amount)
  const refusal = codeOf(approve.error)
  const short = balance.data !== undefined && balance.data < session.amount

  if (session.status === 'PAID' && approved) return <Receipt session={session} merchant={merchant} shop={shop} />
  if (session.status === 'PAID') {
    return (
      <>
        <p className="notice notice-info" role="status">
          This order is already paid, as payment {session.paymentPublicId ?? session.paymentId}.
        </p>
        <Ways shop={shop} />
      </>
    )
  }
  if (session.status === 'FAILED') {
    return (
      <Over shop={shop} wallet>
        {approved ? `The payment was declined: your wallet held less than ${price}.` : 'A payment of this order was declined.'} This checkout is over.
        Return to the shop and order again.
      </Over>
    )
  }
  if (session.status === 'EXPIRED' || refusal === 'SESSION_EXPIRED') {
    return <Over shop={shop}>This checkout expired before it was paid. Return to the shop and order again.</Over>
  }
  if (refusal === 'MERCHANT_SUSPENDED') {
    return <Over shop={shop}>{merchant} takes no payments right now. Nothing left your wallet.</Over>
  }
  return (
    <Card title={`Pay ${merchant}`}>
      <dl className="details">
        <dt>Order</dt>
        <dd>{session.orderName}</dd>
        <dt>Amount</dt>
        <dd>{price}</dd>
        <dt>Your balance</dt>
        <dd>{balance.data === undefined ? '-' : formatWon(balance.data)}</dd>
      </dl>
      <ErrorNotice error={balance.error} />
      {short ? (
        <p className="notice notice-info">
          Your wallet holds less than {price}. <Link to="/">Add money to your wallet</Link>, then open this page again before the checkout expires.
        </p>
      ) : null}
      <button type="button" className="primary" disabled={approve.isPending || short} onClick={pay}>
        Pay {price}
      </button>
      {refusal === 'INVALID_PAYER' ? (
        <p className="notice notice-error" role="alert">
          Link a bank account first. You can pay once it is linked. Nothing left your wallet. <Link to="/account">Link a bank account</Link>
        </p>
      ) : (
        <ErrorNotice error={approve.error} />
      )}
      {shop ? (
        <p className="ways">
          <a href={shop}>Cancel and return to the shop</a>
        </p>
      ) : null}
    </Card>
  )
}
