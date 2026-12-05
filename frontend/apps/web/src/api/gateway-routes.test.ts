import * as membership from '@jaypay/api/membership'
import { fakeServer, type ReceivedRequest } from '@jaypay/api/testing'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import * as auth from './auth'
import * as banking from './banking'
import * as checkout from './checkout'
import * as members from './members'
import * as money from './money'
import * as payment from './payment'
import * as remittance from './remittance'

const screenCalls: Record<string, () => Promise<unknown>> = {
  registerMembership: () => auth.registerMembership({ name: 'Jay', email: 'jay@example.com', address: 'Seoul', corp: false, password: crypto.randomUUID() }),
  findMembership: () => membership.findMembership('12'),
  findMemberName: () => members.findMemberName('12'),
  findMerchants: () => members.findMerchants(),
  findTopUps: () => money.findTopUps('1'),
  findPayments: () => payment.findPayments('1'),
  findRemittances: () => remittance.findRemittances('1'),
  findBankAccount: () => banking.findBankAccount('12'),
  registerBankAccount: () => banking.registerBankAccount({ membershipId: '1', bankName: 'Jay Bank', bankAccountNumber: '1', valid: true }),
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
  findCheckout: () => checkout.findCheckout(sessionId),
  approveCheckout: () => checkout.approveCheckout(sessionId, '1'),
}

const sessionId = `cs_${'0a'.repeat(16)}`
const sessionIdPattern = 'cs_[0-9a-f]{32}'

type Route = { key: string; service: string; pattern: RegExp }

function routes(list = 'routes'): Route[] {
  const values = readFileSync(resolve(import.meta.dirname, '../../../../../deploy/charts/gateway/values.yaml'), 'utf8')
  const site = /^customerSite:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
  const listed = new RegExp(`^ {2}${list}:\\n((?: {4}- .*\\n)*)`, 'm').exec(site)?.[1] ?? ''
  return [...listed.matchAll(/^ {4}- \{ service: ([a-z-]+), method: ([A-Z]+), path: (?:"([^"]+)"|([^ ,}]+))[ ,]/gm)].map(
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
  return received.map((request) => `${request.method} ${request.url}`)
}

describe('the customer site routes of the gateway', () => {
  it('lists every API call the screens make', () => {
    expect(Object.keys(screenCalls).sort()).toEqual(functionsOf(auth, banking, checkout, members, membership, money, payment, remittance).sort())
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
    expect(unused.map((route) => route.key)).toEqual([])
  })

  it('lets a path variable be digits only, or the id of a checkout session', () => {
    const table = [...routes(), ...routes('merchantRoutes')]
    expect(table.length).toBeGreaterThan(0)
    for (const { key } of table) expect(key.replaceAll(sessionIdPattern, '[0-9]+'), key).toMatch(/^[A-Z]+ (\/[a-z-]+|\/\[0-9\]\+)+$/)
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
