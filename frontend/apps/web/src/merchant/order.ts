export const NO_ORDER_ID = 'No order id'

export function orderText(orderId: string | null | undefined) {
  return orderId ?? NO_ORDER_ID
}
