import { returnedSessionId } from '@jaypay/checkout'
import { useQuery } from '@tanstack/react-query'
import { Link, useSearchParams } from 'react-router'
import { confirmOrder, ShopError, type Order } from '../api'
import { formatWon } from '../format'
import { usePay } from '../pay'

const outcomes = {
  PENDING: { title: 'The order is not paid', text: 'You came back before approving the payment. Nothing was charged.' },
  FAILED: { title: 'The payment failed', text: 'JayPay could not take the payment. Nothing was charged.' },
  EXPIRED: { title: 'The checkout expired', text: 'The payment was not approved in time. Nothing was charged.' },
} as const

function Summary({ order }: { order: Order }) {
  return (
    <>
      <ul className="lines">
        {order.items.map((item) => (
          <li key={item.productId}>
            <span className="line-name">{item.name}</span>
            <span>x {item.quantity}</span>
            <span className="line-price">{formatWon(item.unitPrice * item.quantity)}</span>
          </li>
        ))}
      </ul>
      <p className="total">
        <span>Total</span>
        <strong>{formatWon(order.amount)}</strong>
      </p>
    </>
  )
}

function NotPaid({ order }: { order: Order & { status: keyof typeof outcomes } }) {
  const pay = usePay()
  const outcome = outcomes[order.status]
  return (
    <section className="panel">
      <h1>{outcome.title}</h1>
      <p>{outcome.text}</p>
      <Summary order={order} />
      {pay.isError && (
        <p className="notice notice-error" role="alert">
          {pay.error.message}
        </p>
      )}
      <button
        type="button"
        className="primary"
        disabled={pay.isPending}
        onClick={() => { pay.mutate(order.items.map(({ productId, quantity }) => ({ productId, quantity }))) }}
      >
        Pay again
      </button>
      <p className="hint muted">Paying again places a new order with a new order number.</p>
    </section>
  )
}

function Confirmation({ orderId, sessionId }: { orderId: string; sessionId: string }) {
  const confirmation = useQuery({ queryKey: ['confirmation', orderId, sessionId], queryFn: () => confirmOrder(orderId, sessionId) })
  if (confirmation.isPending) return <p className="muted">Asking JayPay whether the order is paid...</p>
  if (confirmation.isError) {
    const unanswered = !(confirmation.error instanceof ShopError) || confirmation.error.code === 'PAYMENT_NOT_CONFIRMED' || confirmation.error.code === null
    return (
      <section className="panel">
        <h1>{unanswered ? 'We do not know yet whether the order is paid' : 'The order is not completed'}</h1>
        <p className="notice notice-error" role="alert">
          {confirmation.error.message}
        </p>
        {unanswered ? (
          <button type="button" className="primary" disabled={confirmation.isFetching} onClick={() => void confirmation.refetch()}>
            Ask again
          </button>
        ) : (
          <Link to="/">Back to the shop</Link>
        )}
      </section>
    )
  }
  const order = confirmation.data
  if (order.status !== 'PAID') return <NotPaid order={{ ...order, status: order.status }} />
  return (
    <section className="panel">
      <h1>Order complete</h1>
      <p className="notice notice-success" role="status">
        JayPay confirmed the payment of order <code>{order.orderId}</code>.
      </p>
      <Summary order={order} />
      <Link to="/orders">See your orders</Link>
    </section>
  )
}

export function Return() {
  const [params] = useSearchParams()
  const orderId = params.get('orderId')
  const sessionId = returnedSessionId(`?${params.toString()}`)
  if (!orderId || !sessionId) {
    return (
      <section className="panel">
        <h1>Nothing to confirm</h1>
        <p>This address does not come from a JayPay checkout. No order was changed.</p>
        <Link to="/">Back to the shop</Link>
      </section>
    )
  }
  return <Confirmation orderId={orderId} sessionId={sessionId} />
}
