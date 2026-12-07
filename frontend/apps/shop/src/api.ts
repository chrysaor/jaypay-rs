import { z } from 'zod'

const productSchema = z.object({
  productId: z.string(),
  name: z.string(),
  description: z.string(),
  price: z.number(),
})

const orderSchema = z.object({
  orderId: z.string(),
  orderName: z.string(),
  amount: z.number(),
  status: z.enum(['PENDING', 'PAID', 'FAILED', 'EXPIRED']),
  items: z.array(z.object({ productId: z.string(), name: z.string(), unitPrice: z.number(), quantity: z.number() })),
  createdAt: z.string(),
})

const placedSchema = z.object({ order: orderSchema, checkoutUrl: z.string() })

const problemSchema = z.object({ error: z.string(), message: z.string() })

export type Product = z.output<typeof productSchema>
export type Order = z.output<typeof orderSchema>
export type Item = { productId: string; quantity: number }

export class ShopError extends Error {
  readonly code: string | null

  constructor(code: string | null, message: string) {
    super(message)
    this.code = code
  }
}

function json(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

async function call<S extends z.ZodType>(path: string, schema: S, body?: unknown): Promise<z.output<S>> {
  let response: Response
  try {
    response = await fetch(
      `/api${path}`,
      body === undefined
        ? { method: 'GET' }
        : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) },
    )
  } catch {
    throw new ShopError(null, 'Could not reach the shop.')
  }
  const answer = json(await response.text())
  if (!response.ok) {
    const problem = problemSchema.safeParse(answer)
    throw problem.success
      ? new ShopError(problem.data.error, problem.data.message)
      : new ShopError(null, `The shop returned an error (HTTP ${String(response.status)}).`)
  }
  const parsed = schema.safeParse(answer)
  if (!parsed.success) throw new ShopError(null, 'The shop answered something unexpected.')
  return parsed.data
}

export function listProducts() {
  return call('/products', z.array(productSchema))
}

export function listOrders() {
  return call('/orders', z.array(orderSchema))
}

export function placeOrder(items: Item[]) {
  return call('/orders', placedSchema, { items })
}

export function confirmOrder(orderId: string, sessionId: string) {
  return call(`/orders/${encodeURIComponent(orderId)}/confirm`, orderSchema, { sessionId })
}
