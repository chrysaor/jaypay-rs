import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { listProducts, type Product } from '../api'
import { formatWon } from '../format'
import { usePay } from '../pay'

const MOST_OF_ONE_PRODUCT = 20

type Cart = Record<string, number>

function Basket({ products, cart, change }: { products: Product[]; cart: Cart; change: (productId: string, quantity: number) => void }) {
  const pay = usePay()
  const lines = products.flatMap((product) => {
    const quantity = cart[product.productId] ?? 0
    return quantity > 0 ? [{ product, quantity }] : []
  })
  const total = lines.reduce((sum, line) => sum + line.product.price * line.quantity, 0)
  return (
    <section className="panel basket" aria-labelledby="basket-heading">
      <h2 id="basket-heading">Basket</h2>
      {lines.length === 0 ? (
        <p className="muted">Your basket is empty.</p>
      ) : (
        <ul className="lines">
          {lines.map(({ product, quantity }) => (
            <li key={product.productId}>
              <span className="line-name">{product.name}</span>
              <span className="stepper">
                <button type="button" aria-label={`One less ${product.name}`} onClick={() => { change(product.productId, quantity - 1) }}>
                  -
                </button>
                <span aria-label={`Quantity of ${product.name}`}>{quantity}</span>
                <button
                  type="button"
                  aria-label={`One more ${product.name}`}
                  disabled={quantity >= MOST_OF_ONE_PRODUCT}
                  onClick={() => { change(product.productId, quantity + 1) }}
                >
                  +
                </button>
              </span>
              <span className="line-price">{formatWon(product.price * quantity)}</span>
            </li>
          ))}
        </ul>
      )}
      <p className="total">
        <span>Total</span>
        <strong>{formatWon(total)}</strong>
      </p>
      {pay.isError && (
        <p className="notice notice-error" role="alert">
          {pay.error.message}
        </p>
      )}
      <button
        type="button"
        className="primary"
        disabled={lines.length === 0 || pay.isPending}
        onClick={() => { pay.mutate(lines.map(({ product, quantity }) => ({ productId: product.productId, quantity }))) }}
      >
        Pay with JayPay
      </button>
      <p className="hint muted">You approve the payment on JayPay and come back here.</p>
    </section>
  )
}

export function Shop() {
  const products = useQuery({ queryKey: ['products'], queryFn: listProducts })
  const [cart, setCart] = useState<Cart>({})
  const change = (productId: string, quantity: number) => {
    setCart((current) => ({ ...current, [productId]: Math.max(0, Math.min(MOST_OF_ONE_PRODUCT, quantity)) }))
  }
  if (products.isPending) return <p className="muted">Loading the shelf...</p>
  if (products.isError) {
    return (
      <p className="notice notice-error" role="alert">
        {products.error.message}
      </p>
    )
  }
  return (
    <div className="shop">
      <section aria-labelledby="shelf-heading">
        <h1 id="shelf-heading">The shelf</h1>
        <ul className="products">
          {products.data.map((product) => (
            <li key={product.productId} className="product">
              <h2>{product.name}</h2>
              <p className="muted">{product.description}</p>
              <p className="price">{formatWon(product.price)}</p>
              <button type="button" aria-label={`Add ${product.name}`} onClick={() => { change(product.productId, (cart[product.productId] ?? 0) + 1) }}>
                Add to basket
              </button>
            </li>
          ))}
        </ul>
      </section>
      <Basket products={products.data} cart={cart} change={change} />
    </div>
  )
}
