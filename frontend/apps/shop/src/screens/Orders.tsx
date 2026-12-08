import { useQuery } from '@tanstack/react-query'
import { listOrders, type Order } from '../api'
import { formatDateTime, formatWon } from '../format'

const labels: Record<Order['status'], string> = {
  PENDING: 'Not paid',
  PAID: 'Paid',
  FAILED: 'Payment failed',
  EXPIRED: 'Checkout expired',
}

export function Orders() {
  const orders = useQuery({ queryKey: ['orders'], queryFn: listOrders })
  if (orders.isPending) return <p className="muted">Loading the orders...</p>
  if (orders.isError) {
    return (
      <p className="notice notice-error" role="alert">
        {orders.error.message}
      </p>
    )
  }
  return (
    <section className="panel">
      <h1>Orders</h1>
      <p className="muted">Every order this demo shop remembers. It forgets them when its server restarts.</p>
      {orders.data.length === 0 ? (
        <p>No orders yet.</p>
      ) : (
        <table className="orders">
          <thead>
            <tr>
              <th scope="col">Order</th>
              <th scope="col">Placed</th>
              <th scope="col">Items</th>
              <th scope="col">Total</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            {orders.data.map((order) => (
              <tr key={order.orderId}>
                <th scope="row">
                  <code>{order.orderId}</code>
                </th>
                <td>{formatDateTime(order.createdAt)}</td>
                <td>{order.orderName}</td>
                <td>{formatWon(order.amount)}</td>
                <td>
                  <span className={`status status-${order.status.toLowerCase()}`}>{labels[order.status]}</span>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  )
}
