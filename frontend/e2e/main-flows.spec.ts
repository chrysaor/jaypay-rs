import { expect, test, type Page } from '@playwright/test'
import { emailOf, fillPassword, password, run, signInAsStaff, signInAtKeycloak, signUp, web } from './support'

const partner = process.env.E2E_PARTNER_URL ?? 'http://localhost:8094'
const members = { merchant: '', payer: '' }
const payment = { id: '' }

function claimRow(page: Page, claim: string) {
  return page.getByRole('row').filter({ has: page.getByText(claim, { exact: true }) })
}

test.describe.configure({ mode: 'serial' })

test('a merchant signs up, and an operator makes it a corporate account in the admin console', async ({ page }) => {
  const username = process.env.E2E_OPERATOR_USERNAME
  const operatorPassword = process.env.E2E_OPERATOR_PASSWORD
  if (!username || !operatorPassword) {
    throw new Error('Set E2E_OPERATOR_USERNAME and E2E_OPERATOR_PASSWORD, or run make e2e.')
  }
  members.merchant = await signUp(page, 'E2E Merchant')

  await signInAsStaff(page, username, operatorPassword)
  await page.getByRole('textbox', { name: 'Name or member ID' }).fill('E2E Merchant')
  await page.getByRole('button', { name: 'Search' }).click()
  await page.getByRole('link', { name: members.merchant, exact: true }).click()
  await page.getByLabel('Corporate account').check()
  const profile = page.getByRole('region', { name: 'Profile' })
  await profile.getByLabel('Reason', { exact: true }).fill('The member opened a shop')
  await page.getByRole('button', { name: 'Save changes' }).click()
  await expect(page.getByRole('status')).toHaveText('Saved.')

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
})

test('a member signs up, links a bank account, adds money and pays the merchant', async ({ page }) => {
  members.payer = await signUp(page, 'E2E Payer')
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, 'E2E Payer')
  await expect(page.getByRole('heading', { name: 'Wallet' })).toBeVisible()

  await page.getByRole('link', { name: 'Bank account' }).click()
  await page.getByLabel('Bank name').fill('Jay Bank')
  await page.getByLabel('Account number').fill(`9002-${run}`)
  await page.getByRole('button', { name: 'Link account' }).click()
  await expect(page.getByText('Linked', { exact: true })).toBeVisible()

  await page.getByRole('link', { name: 'JayPay', exact: true }).click()
  await page.getByLabel('Amount').fill('10000')
  await page.getByRole('button', { name: 'Add money' }).click()
  await expect(page.getByRole('status')).toContainText('10,000')
  await expect(page.locator('.amount')).toContainText('10,000')

  await page.getByRole('link', { name: 'Pay', exact: true }).click()
  await page.locator('select[name="franchiseId"]').selectOption(members.merchant)
  await page.getByLabel('Amount').fill('3000')
  await page.getByRole('button', { name: 'Pay', exact: true }).click()
  const receipt = page.getByRole('status')
  await expect(receipt).toContainText('approved')
  await expect(receipt).toContainText('3,000')
  await expect(receipt).toContainText('Payment approved')
  payment.id = /pay_[0-9a-f]{32}/.exec(await receipt.innerText())?.[0] ?? ''
  expect(payment.id).not.toBe('')

  await page.getByRole('link', { name: 'History', exact: true }).click()
  await expect(page.getByText('Paid E2E Merchant')).toBeVisible()
  await expect(page.getByText('Added money')).toBeVisible()

  await page.getByRole('link', { name: 'JayPay', exact: true }).click()
  await expect(page.locator('.amount')).toContainText('7,000')
})

test('a member who comes back signs in at Keycloak, sees the balance that is left and signs out', async ({ page }) => {
  await page.goto(`${web}/send`)
  await expect(page.getByRole('heading', { name: 'Sign in to JayPay' })).toBeVisible()
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, 'E2E Payer')
  await expect(page.getByRole('heading', { name: 'Send', exact: true })).toBeVisible()

  await page.getByRole('link', { name: 'JayPay', exact: true }).click()
  await expect(page.locator('.amount')).toContainText('7,000')

  await page.reload()
  await expect(page.locator('.amount')).toContainText('7,000')

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
  await page.goto(web)
  await expect(page.getByRole('heading', { name: 'Sign in to JayPay' })).toBeVisible()
})

for (const method of ['OIDC', 'SAML']) {
  test(`the partner site signs the member in with the JayPay account over ${method} and signs out`, async ({ page }) => {
    await page.goto(partner)
    await expect(page.getByRole('heading', { name: 'Sign in with your JayPay account' })).toBeVisible()
    await page.getByRole('button', { name: `Sign in over ${method}` }).click()
    await signInAtKeycloak(page, 'E2E Payer')

    await expect(page).toHaveURL(new RegExp(`^${partner}/`))
    await expect(page.getByRole('heading', { name: `Signed in over ${method}` })).toBeVisible()
    await expect(claimRow(page, 'membership_id')).toContainText(members.payer)
    await expect(claimRow(page, 'email')).toContainText(emailOf('E2E Payer'))
    await expect(claimRow(page, 'name')).toContainText('E2E Payer')

    await page.getByRole('button', { name: 'Sign out' }).click()
    await expect(page.getByText('You signed out.')).toBeVisible()
  })
}

test('a wrong password is refused on the sign-in page', async ({ page }) => {
  await page.goto(`${web}/sign-in`)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await page.locator('#username').fill(emailOf('E2E Payer'))
  await fillPassword(page, `${password}-wrong`)
  await page.locator('#kc-login').click()
  await expect(page.locator('#input-error-username')).toBeVisible()
  await expect(page).toHaveURL(new RegExp(`^${web}/realms/customer/`))
})

test('staff sign in through Keycloak, find the member and its balance, and follow the payment step by step in the event flow', async ({
  page,
}) => {
  const username = process.env.E2E_STAFF_USERNAME
  const staffPassword = process.env.E2E_STAFF_PASSWORD
  if (!username || !staffPassword) throw new Error('Set E2E_STAFF_USERNAME and E2E_STAFF_PASSWORD, or run make e2e.')

  await signInAsStaff(page, username, staffPassword)

  await page.getByRole('textbox', { name: 'Name or member ID' }).fill('E2E Payer')
  await page.getByRole('button', { name: 'Search' }).click()
  await page.getByRole('link', { name: members.payer, exact: true }).click()
  await expect(page.getByRole('heading', { name: `Member #${members.payer}` })).toBeVisible()
  await expect(page.getByRole('region', { name: 'Wallet' })).toContainText('7,000')

  await page.getByRole('link', { name: 'Event flow' }).click()
  await page.getByLabel('Type').selectOption({ label: 'Payment' })
  const flow = page.getByRole('row').filter({ has: page.getByRole('cell', { name: members.payer, exact: true }) })
  await expect(flow).toHaveCount(1)
  await expect(flow).toContainText('Succeeded')
  await expect(flow).toContainText('3,000')

  await flow.getByRole('link').click()
  await expect(page.getByRole('list', { name: 'Steps' }).getByRole('listitem')).toHaveCount(2)

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
})
