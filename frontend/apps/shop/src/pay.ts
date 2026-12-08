import { redirectToCheckout } from '@jaypay/checkout'
import { useMutation } from '@tanstack/react-query'
import { placeOrder, type Item } from './api'

export function usePay() {
  return useMutation({
    mutationFn: async (items: Item[]) => {
      const { checkoutUrl } = await placeOrder(items)
      redirectToCheckout({ checkoutUrl })
    },
  })
}
