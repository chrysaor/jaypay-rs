import { expect, type Page } from '@playwright/test'

export const web = process.env.E2E_WEB_URL ?? 'http://localhost:8090'
export const admin = process.env.E2E_ADMIN_URL ?? 'http://localhost:8091'
export const run = process.env.E2E_RUN ?? Date.now().toString(36)
function generated() {
  return ['a', 'A', crypto.randomUUID()].join('!')
}

export const password = generated()

export function emailOf(name: string) {
  return `${name.toLowerCase().replaceAll(' ', '-')}-${run}@example.com`
}

async function signUp(page: Page, name: string) {
  await page.goto(`${web}/sign-up`)
  await page.getByLabel('Name').fill(name)
  await page.getByLabel('Email').fill(emailOf(name))
  await page.getByLabel('Password').fill(password)
  await page.getByLabel('Address').fill(`E2E-${run}`)
  await page.getByRole('button', { name: 'Create account' }).click()
  const membershipId = await page.getByRole('status').locator('strong').innerText()
  expect(membershipId).toMatch(/^\d+$/)
  return membershipId
}

export async function fillPassword(page: Page, value: string) {
  try {
    await page.locator('#password').fill(value)
  } catch {
    throw new Error('The Keycloak sign-in page did not take the password.')
  }
}

export async function signInAtKeycloak(page: Page, name: string) {
  await expect(page).toHaveURL(new RegExp(`^${web}/realms/customer/`))
  await expect(page.getByRole('heading', { name: 'Sign in' })).toBeVisible()
  await page.locator('#username').fill(emailOf(name))
  await fillPassword(page, password)
  await page.locator('#kc-login').click()
}

export async function signUpAndLinkBankAccount(page: Page, name: string, accountNumber: string) {
  const membershipId = await signUp(page, name)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, name)
  await expect(page.getByRole('heading', { name: 'Bank account', exact: true })).toBeVisible()
  const start = page.getByText('Link a bank account to start.')
  await expect(start).toBeVisible()
  await page.getByLabel('Bank name').fill('Shinhan Bank')
  await page.getByLabel('Account number').fill(accountNumber)
  await page.getByRole('button', { name: 'Link account' }).click()
  await expect(page.getByText('Linked', { exact: true })).toBeVisible()
  await expect(start).toBeHidden()
  return membershipId
}

function businessNumberOf(membershipId: string) {
  const firstNine = membershipId.padStart(9, '0')
  const weights = [1, 3, 7, 1, 3, 7, 1, 3, 5]
  const weighted = weights.reduce((sum, weight, place) => sum + Number(firstNine.charAt(place)) * weight, 0)
  const check = (10 - ((weighted + Math.floor((Number(firstNine.charAt(8)) * 5) / 10)) % 10)) % 10
  return `${firstNine}${String(check)}`
}

export async function applyAsMerchant(page: Page, name: string, membershipId: string) {
  await page.goto(web)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await signInAtKeycloak(page, name)
  await page.getByRole('link', { name: 'Merchant', exact: true }).click()
  const form = page.getByRole('region', { name: 'Apply as a merchant' })
  await expect(form.getByText('Linked bank account', { exact: true })).toBeVisible()
  await form.getByLabel('Business registration number').fill(businessNumberOf(membershipId))
  await form.getByLabel('Name of the representative').fill(`${name} Representative`)
  await form.getByLabel('I accept the merchant terms of JayPay').check()
  await form.getByRole('button', { name: 'Apply' }).click()
  await expect(page.getByRole('navigation', { name: 'Merchant menu' })).toBeVisible()
  await expect(page.getByRole('region', { name: 'Business', exact: true })).toContainText(`${name} Representative`)
  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByText('You signed out.')).toBeVisible()
}

export async function signInAsStaff(page: Page, username: string, staffPassword: string) {
  await page.goto(admin)
  await page.locator('#username').fill(username)
  await fillPassword(page, staffPassword)
  await page.locator('#kc-login').click()
  await expect(page.getByRole('heading', { name: 'Members' })).toBeVisible()
}
