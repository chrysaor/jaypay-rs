import { expect, test } from '@playwright/test'
import { run, signInAsStaff, signInAtKeycloak, signUp, web } from './support'

const shop = process.env.E2E_SHOP_URL ?? 'http://localhost:8098'
const product = 'House blend, 200 g'
const price = '14,000'
const shopper = { id: '' }

test.describe.configure({ mode: 'serial' })

test('a member signs up, links a bank account and adds money to pay a shop with', async ({ page }) => {
  shopper.id = await signUp(page, 'E2E Shopper')
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, 'E2E Shopper')
  await expect(page.getByRole('heading', { name: 'Wallet' })).toBeVisible()

  await page.getByRole('link', { name: 'Bank account' }).click()
  await page.getByLabel('Bank name').fill('Jay Bank')
  await page.getByLabel('Account number').fill(`9003-${run}`)
  await page.getByRole('button', { name: 'Link account' }).click()
  await expect(page.getByText('Linked', { exact: true })).toBeVisible()

  await page.getByRole('link', { name: 'JayPay', exact: true }).click()
  await page.getByLabel('Amount').fill('20000')
  await page.getByRole('button', { name: 'Add money' }).click()
  await expect(page.locator('.amount')).toContainText('20,000')

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
})

test('the shop sends the member to JayPay, the member approves, and the shop completes the order only after JayPay says it is paid', async ({
  page,
}) => {
  await page.goto(shop)
  await page.getByRole('button', { name: `Add ${product}` }).click()
  await page.getByRole('button', { name: 'Pay with JayPay' }).click()

  await expect(page).toHaveURL(new RegExp(`^${web}/checkout/`))
  const checkout = page.url()
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, 'E2E Shopper')
  await expect(page).toHaveURL(checkout)
  const pay = page.getByRole('button', { name: `Pay ₩${price}` })
  await expect(pay).toBeEnabled()

  const returnAddress = await page.getByRole('link', { name: 'Cancel and return to the shop' }).getAttribute('href')
  expect(returnAddress).toMatch(new RegExp(`^${shop}/orders/return\\?`))
  await page.goto(returnAddress ?? '')
  await expect(page.getByRole('heading', { name: 'The order is not paid' })).toBeVisible()

  await page.goto(checkout)
  await pay.click()
  const receipt = page.getByRole('status')
  await expect(receipt).toContainText('Payment approved')
  await expect(receipt).toContainText(/pay_[0-9a-f]{32}/)
  await expect(receipt).toContainText(price)
  await page.getByRole('link', { name: 'Return to the shop' }).click()

  await expect(page).toHaveURL(new RegExp(`^${shop}/orders/return\\?`))
  await expect(page.getByRole('heading', { name: 'Order complete' })).toBeVisible()
  const orderId = new URL(page.url()).searchParams.get('orderId') ?? ''
  expect(orderId).toMatch(/^order-[0-9a-f]{32}$/)
  await expect(page.getByRole('status')).toContainText(orderId)

  await page.getByRole('link', { name: 'See your orders' }).click()
  const order = page.getByRole('row').filter({ hasText: orderId })
  await expect(order).toContainText('Paid')
  await expect(order).toContainText(price)

  await page.goto(web)
  await expect(page.locator('.amount')).toContainText('6,000')
})

test('staff find the payment of the shop order in the event flow of the admin console', async ({ page }) => {
  const username = process.env.E2E_STAFF_USERNAME
  const staffPassword = process.env.E2E_STAFF_PASSWORD
  if (!username || !staffPassword) throw new Error('Set E2E_STAFF_USERNAME and E2E_STAFF_PASSWORD, or run make e2e.')

  await signInAsStaff(page, username, staffPassword)
  await page.getByRole('link', { name: 'Event flow' }).click()
  await page.getByLabel('Type').selectOption({ label: 'Payment' })
  const flow = page.getByRole('row').filter({ has: page.getByRole('cell', { name: shopper.id, exact: true }) })
  await expect(flow).toHaveCount(1)
  await expect(flow).toContainText('Succeeded')
  await expect(flow).toContainText(price)

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
})
