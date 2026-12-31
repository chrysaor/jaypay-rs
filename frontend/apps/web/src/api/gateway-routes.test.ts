import * as membership from '@jaypay/api/membership'
import { fakeServer, type ReceivedRequest } from '@jaypay/api/testing'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import * as auth from './auth'
import * as banking from './banking'
import * as checkout from './checkout'
import * as members from './members'
import * as merchant from './merchant'
import * as money from './money'
import * as payment from './payment'
import * as payoutAccount from './payoutAccount'
import * as remittance from './remittance'

const period = { from: '2026-11-01T00:00:00.000Z', to: '2026-12-01T00:00:00.000Z' }
const change = { reasonCode: 'OTHER', reason: 'test' }

const screenCalls: Record<string, () => Promise<unknown>> = {
  registerMembership: () => auth.registerMembership({ name: 'Jay', email: 'jay@example.com', address: 'Seoul', corp: false, password: crypto.randomUUID() }),
  findMembership: () => membership.findMembership('12'),
  findMemberName: () => members.findMemberName('12'),
  findMerchants: () => members.findMerchants(''),
  findMerchantsWith: () => members.findMerchantsWith(['7']),
  findTopUps: () => money.findTopUps('1', null),
  findPayments: () => payment.findPayments('1', null),
  findRemittances: () => remittance.findRemittances('1', null),
  findBankAccount: () => banking.findBankAccount('12'),
  registerBankAccount: () => banking.registerBankAccount({ membershipId: '1', bankName: 'Jay Bank', bankAccountNumber: '1', expectedChangeId: null }),
  findBalance: () => money.findBalance('1'),
  requestTopUp: () => money.requestTopUp({ requestId: 'r', targetMembershipId: '1', amount: 1 }),
  requestRemittance: () =>
    remittance.requestRemittance({
      requestId: 'r',
      fromMembershipId: '1',
      toMembershipId: '2',
      remittanceType: remittance.toMembership,
      amount: 1,
    }),
  requestPayment: () => payment.requestPayment({ requestId: 'r', requestMembershipId: '1', franchiseId: '2', requestPrice: 1 }),
  findMerchantOf: () => merchant.findMerchantOf('1'),
  applyAsMerchant: () => merchant.applyAsMerchant({ merchantId: '1', businessNumber: '1234567891', representativeName: 'A Representative', termsAccepted: true }),
  findSummary: () => merchant.findSummary('1', period),
  findStatistics: () => merchant.findStatistics('1', period, 'DAY', 'Asia/Seoul'),
  findReceived: () => merchant.findReceived('1', period, { before: 9 }),
  findPaymentById: () => merchant.findPaymentById('1', 6),
  findPaymentByPublicId: () => merchant.findPaymentByPublicId('1', 'pay_019b2f6c7d8e7a1b9c3d4e5f3f9c2e1b'),
  findPayouts: () => merchant.findPayouts('1', period, {}),
  findReconciliation: () => merchant.findReconciliation('1'),
  findStatement: () => merchant.findStatement('1', period),
  findRefunds: () => merchant.findRefunds('1', {}),
  findRefundsOfPayment: () => merchant.findRefundsOfPayment(12),
  findRefundControls: () => merchant.findRefundControls('1'),
  askRefund: () => merchant.askRefund({ paymentId: 12, amount: 1, reason: 'DUPLICATE', memo: '' }, 'k'),
  findEndpoints: () => merchant.findEndpoints('1'),
  addEndpoint: () => merchant.addEndpoint('1', 'https://shop.example', change),
  disableEndpoint: () => merchant.disableEndpoint('1', 3, change),
  rotateSigningSecret: () => merchant.rotateSigningSecret('1', 3, change),
  findDeliveries: () => merchant.findDeliveries('1', {}),
  resendDelivery: () => merchant.resendDelivery('1', 4, change),
  findKeys: () => merchant.findKeys('1', { before: null }),
  issueKey: () => merchant.issueKey('1', ['READ']),
  revokeKey: () => merchant.revokeKey('1', 5),
  findKeyChanges: () => merchant.findKeyChanges('1', {}),
  findPayoutAccount: () => payoutAccount.findPayoutAccount('1'),
  changePayoutAccount: () => payoutAccount.changePayoutAccount('1', { bankCode: '088', bankAccountNumber: '1' }, 1),
  nameFirstPayoutAccount: () => payoutAccount.nameFirstPayoutAccount('1', { bankCode: '088', bankAccountNumber: '1' }),
  findCheckout: () => checkout.findCheckout(sessionId),
  approveCheckout: () => checkout.approveCheckout(sessionId, '1'),
}

const routesWithoutAScreenYet = [
  'GET /memberships/[0-9]+/changes',
  'GET /banking/account/[0-9]+/changes',
  'GET /merchants/[0-9]+/changes',
]

const sessionId = `cs_${'0a'.repeat(16)}`
const sessionIdPattern = 'cs_[0-9a-f]{32}'

type Route = { key: string; service: string; pattern: RegExp }

function routes(list = 'routes'): Route[] {
  const values = readFileSync(resolve(import.meta.dirname, '../../../../../deploy/charts/gateway/values.yaml'), 'utf8')
  const site = /^customerSite:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
  const listed = new RegExp(`^ {2}${list}:\\n((?: {4}- .*\\n)*)`, 'm').exec(site)?.[1] ?? ''
  return [...listed.matchAll(/^ {4}- \{ service: ([a-z-]+), (?:moved: [a-z-]+, )?method: ([A-Z]+), path: (?:"([^"]+)"|([^ ,}]+))[ ,]/gm)].map(
    ([, service = '', method = '', quoted, bare = '']) => ({
      key: `${method} ${quoted ?? bare}`,
      service,
      pattern: new RegExp(`^${method} /api/${service}${quoted ?? bare}$`),
    }),
  )
}

function functionsOf(...modules: object[]) {
  return modules.flatMap((module) => Object.entries(module).filter(([, value]) => typeof value === 'function').map(([name]) => name))
}

async function screenRequests() {
  const received: ReceivedRequest[] = fakeServer({ body: {} })
  for (const call of Object.values(screenCalls)) await call().catch(() => undefined)
  return received.map((request) => `${request.method} ${request.url.split('?')[0] ?? ''}`)
}

describe('the customer site routes of the gateway', () => {
  it('lists every API call the screens make', () => {
    expect(Object.keys(screenCalls).sort()).toEqual(functionsOf(auth, banking, checkout, members, membership, merchant, money, payment, payoutAccount, remittance).sort())
  })

  it('has exactly one route for each screen request, to the service its path names', async () => {
    const table = routes()
    for (const request of await screenRequests()) {
      const matched = table.filter((route) => route.pattern.test(request))
      expect(matched.map((route) => route.service), request).toEqual([/^\w+ \/api\/([a-z-]+)\//.exec(request)?.[1]])
    }
  })

  it('has no route the screens do not request', async () => {
    const requests = await screenRequests()
    const unused = routes().filter((route) => !requests.some((request) => route.pattern.test(request)))
    expect(unused.map((route) => route.key)).toEqual(routesWithoutAScreenYet)
  })

  it('lets a path variable be digits only, or the id of a checkout session', () => {
    const table = [...routes(), ...routes('merchantRoutes')]
    expect(table.length).toBeGreaterThan(0)
    for (const { key } of table) expect(key.replaceAll(sessionIdPattern, '[0-9]+'), key).toMatch(/^[A-Z]+ (\/[a-z-]+|\/\[0-9\]\+)+$/)
  })

  it('opens of the payout accounts only what the merchant itself reads and sends', () => {
    const opened = [...routes(), ...routes('merchantRoutes')].filter((route) => route.key.includes('payout-account'))
    expect(opened.map((route) => `${route.service} ${route.key}`)).toEqual([
      'banking GET /banking/payout-accounts/[0-9]+',
      'banking PUT /banking/payout-accounts/[0-9]+',
      'payment PUT /merchants/[0-9]+/payout-account',
    ])
  })

  it('opens nothing of the cutover of the payouts, which only the staff take through the admin console', () => {
    const values = readFileSync(resolve(import.meta.dirname, '../../../../../deploy/charts/gateway/values.yaml'), 'utf8')
    const site = /^customerSite:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
    expect(site).toContain('routes:')
    for (const closed of ['old-payout', 'payout-accounts/preview', 'payout-accounts/seed', 'single-grant-closure']) expect(site, closed).not.toContain(closed)
    const console = /^adminConsole:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
    expect(console).toContain('/payment/payout-accounts/seed')
  })

  it('opens the checkout sessions to the server of a merchant on routes that no screen requests', async () => {
    const table = routes('merchantRoutes')
    expect(table.map((route) => `${route.service} ${route.key}`)).toEqual([
      'payment POST /checkout/sessions',
      `payment GET /checkout/sessions/${sessionIdPattern}`,
    ])
    const requests = await screenRequests()
    expect(requests.filter((request) => table.some((route) => route.pattern.test(request)))).toEqual([])
    expect(table.filter((route) => routes().some((other) => other.key === route.key))).toEqual([])
  })
})
