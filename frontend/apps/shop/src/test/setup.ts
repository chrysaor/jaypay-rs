import type * as Checkout from '@jaypay/checkout'
import '@testing-library/jest-dom/vitest'
import { cleanup } from '@testing-library/react'
import { afterEach, vi } from 'vitest'

vi.mock('@jaypay/checkout', async (original) => {
  const actual = await original<typeof Checkout>()
  return {
    ...actual,
    redirectToCheckout: vi.fn((target: Checkout.CheckoutTarget) => {
      actual.checkoutUrl(target)
    }),
  }
})

afterEach(() => {
  cleanup()
})
