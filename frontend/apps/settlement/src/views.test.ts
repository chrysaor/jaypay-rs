import { fakeServer, type ReceivedRequest } from '@jaypay/api/testing'
import { readdirSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import * as approval from './api/approval'
import { exportCsv, exportPaths, findExports, withFilter } from './api/export'
import * as payout from './api/payout'
import * as refund from './api/refund'
import * as report from './api/report'
import * as webhook from './api/webhook'
import { atLeast } from './roles'
import { groups, opens, settlementRoles, views, type Group, type SettlementRole } from './views'

const evidence = { reasonCode: 'OTHER' as const, reason: 'Checked', reference: 'CASE-1' }

const days = { from: '2026-12-01', to: '2026-12-07', merchantId: '1009001', domain: 'PAYMENT' }

const screenCalls: Record<string, (() => Promise<unknown>)[]> = {
  payouts: [
    () => payout.findPayouts('PAID', null),
    () => payout.findPayouts('PAID', 'batch-019f0000-0000-7000-8000-000000000009'),
    () => exportCsv(withFilter(exportPaths.payouts, { status: 'PAID' })),
  ],
  'unpaid-payments': [
    () => payout.findUnpaidPayments('', null),
    () => exportCsv(exportPaths.unpaidPayments),
    () => payout.settleAgain({ ...evidence, paymentId: 41 }),
  ],
  'merchant-reconciliation': [
    () => payout.findMerchantReconciliation(),
    () => exportCsv(exportPaths.merchantReconciliation),
    () => payout.reconcileAgain({ ...evidence, merchantId: '9' }),
  ],
  'reconciliation-schedule': [
    () => payout.findReconcileSchedule(),
    () => payout.findReconcileScheduleChanges(null),
    () => exportCsv(exportPaths.scheduleChanges),
    () => payout.changeReconcileSchedule({ ...evidence, everySeconds: 600 }),
  ],
  'payout-stop': [
    () => payout.findPayoutStop(),
    () => payout.findMerchantPayoutStops(null),
    () => exportCsv(exportPaths.merchantPayoutStops),
    () => payout.stopPayouts({ ...evidence, commandKey: 'stop-1', merchantId: '1009001' }),
    () => payout.liftPayoutStop({ ...evidence, commandKey: 'lift-1', merchantId: '1009001', blockId: 4 }),
  ],
  approvals: [
    () => approval.findApprovals(null),
    () => exportCsv(exportPaths.approvals),
    ...approval.approvalDecisions.map((decision) => () => approval.decideApproval({ ...evidence, approvalId: 3, decision })),
  ],
  refunds: [
    () => refund.findRefunds('REQUESTED', null),
    () => refund.findRefunds('REQUESTED', 9),
    () => refund.findNegativeBalances(),
    () => exportCsv(withFilter(exportPaths.refunds, { status: 'REQUESTED' })),
    () => exportCsv(exportPaths.negativeBalances),
    ...refund.refundActions.map((action) => () => refund.actOnRefund({ ...evidence, refundId: 31, action })),
  ],
  'webhook-deliveries': [
    () => webhook.findFailedDeliveries(null),
    () => webhook.findFailedDeliveries(8),
    () => exportCsv(exportPaths.webhookDeliveries),
    () => webhook.resendDelivery({ ...evidence, deliveryId: 8 }),
  ],
  reports: [
    () => report.findCopies(),
    () => report.findSales(days),
    () => report.findSettlementTimes(days),
    () => report.findPayables(days),
    () => report.findFailedPayments(days),
    () => report.findByDomain(days),
  ],
  exports: [() => findExports(null), () => findExports(12), () => exportCsv(exportPaths.exports)],
}

const yetWithoutAScreen = {
  views: { 'payout-limits': ['finance', 'risk'] },
  routes: [
    { role: 'settlement-viewer', key: 'GET /settlement/payout-limits' },
    { role: 'settlement-viewer', key: 'GET /settlement/payout-limits/changes' },
    { role: 'settlement-manager', key: 'POST /settlement/payout-limits' },
  ],
}

type Route = { key: string; view: string; role: string; read: boolean; pattern: RegExp }

function settlementSite() {
  const values = readFileSync(resolve(import.meta.dirname, '../../../../deploy/charts/gateway/values.yaml'), 'utf8')
  return /^settlementSite:\n((?: .*\n)*)/m.exec(values)?.[1] ?? ''
}

function gatewayViews() {
  const section = /^ {2}views:\n((?: {4}.*\n)*)/m.exec(settlementSite())?.[1] ?? ''
  return Object.fromEntries(
    [...section.matchAll(/^ {4}([a-z-]+): \[([^\]]*)\]$/gm)].map(([, name = '', list = '']) => [name, list.split(', ')]),
  )
}

function gatewayRoles() {
  const section = /^ {2}roles:\n((?: {4}.*\n)*)/m.exec(settlementSite())?.[1] ?? ''
  return Object.fromEntries(
    [...section.matchAll(/^ {4}([a-z-]+): \[([^\]]*)\]$/gm)].map(([, name = '', list = '']) => [name, list.split(', ')]),
  )
}

function everyRoute(): Route[] {
  return [
    ...settlementSite().matchAll(
      /^ {4}- \{ view: ([a-z-]+), role: ([a-z-]+), service: ([a-z-]+), method: ([A-Z]+), path: "?([^",}]+)"? \}/gm,
    ),
  ].map(([, view = '', role = '', service = '', method = '', path = '']) => ({
    key: `${method} ${path}`,
    view,
    role,
    read: method === 'GET',
    pattern: new RegExp(`^${method} /api/${service}${path}$`),
  }))
}

function routes() {
  return everyRoute().filter((route) => route.role !== 'settlement-admin')
}

function admits(route: Route, role: SettlementRole, held: Group[]) {
  const allowed = gatewayRoles()[route.role] ?? []
  const viewGroups = gatewayViews()[route.view] ?? []
  return allowed.includes(role) && held.some((group) => viewGroups.includes(group))
}

async function requestsOf(calls: (() => Promise<unknown>)[]) {
  const received: ReceivedRequest[] = fakeServer({ body: {} })
  for (const call of calls) await call().catch(() => undefined)
  return received.map((request) => `${request.method} ${request.url.split('?')[0] ?? ''}`)
}

const everyGroupChoice: Group[][] = [[], ...groups.map((group) => [group]), [...groups]]

describe('the registry of the views of the settlement site', () => {
  it('declares every screen of the site, each in one view', () => {
    const screens = readdirSync(resolve(import.meta.dirname, 'screens'))
      .filter((file) => file.endsWith('.tsx') && !file.endsWith('.test.tsx') && file !== 'SignIn.tsx')
      .map((file) => file.replace(/\.tsx$/, ''))
      .sort()
    expect(views.map((view) => view.screen.name).sort()).toEqual(screens)
  })

  it('names the same views with the same groups as the gateway', () => {
    expect({
      ...Object.fromEntries(views.map((view) => [view.name, [...view.groups]])),
      ...yetWithoutAScreen.views,
    }).toEqual(gatewayViews())
  })

  it('has no screen yet for the payout limits, which the gateway lets a viewer read and a manager change', () => {
    expect(views.map((view) => view.name)).not.toContain('payout-limits')
    expect(
      everyRoute()
        .filter((route) => route.view === 'payout-limits')
        .map(({ role, key }) => ({ role, key })),
    ).toEqual(yetWithoutAScreen.routes)
  })

  it('opens each view with the lowest role of its reads at the gateway, and lets only a settlement manager act', () => {
    const table = routes()
    for (const view of views) {
      const own = table.filter((route) => route.view === view.name)
      expect(own.filter((route) => route.read).map((route) => route.role), view.name).toContain(view.role)
      expect(new Set(own.filter((route) => route.read).map((route) => route.role)), view.name).toEqual(new Set([view.role]))
      expect(own.filter((route) => !route.read).map((route) => route.role), view.name).toEqual(
        own.filter((route) => !route.read).map(() => 'settlement-manager'),
      )
    }
  })

  it('ranks the roles of the gateway the way the site does', () => {
    expect(gatewayRoles()).toEqual({
      'settlement-viewer': ['settlement-viewer', 'settlement-operator', 'settlement-manager', 'settlement-admin'],
      'settlement-operator': ['settlement-operator', 'settlement-manager', 'settlement-admin'],
      'settlement-manager': ['settlement-manager', 'settlement-admin'],
      'settlement-admin': ['settlement-admin'],
    })
    expect([...settlementRoles]).toEqual(Object.keys(gatewayRoles()))
  })

  it('sends each call of a view to exactly one gateway route of that view, and the gateway has no other route below a settlement admin', async () => {
    const table = routes()
    expect(Object.keys(screenCalls).sort()).toEqual(views.map((view) => view.name).sort())
    const used = new Set<string>()
    for (const [view, calls] of Object.entries(screenCalls)) {
      for (const request of await requestsOf(calls)) {
        const matched = table.filter((route) => route.pattern.test(request))
        expect(matched.map((route) => route.view), request).toEqual([view])
        used.add(matched[0]?.key ?? '')
      }
    }
    expect(table.map((route) => route.key).filter((key) => !used.has(key))).toEqual(yetWithoutAScreen.routes.map((route) => route.key))
  })

  it('lets the gateway answer a read of a view only for the roles and groups the site opens it to, and 403 for the rest', () => {
    const table = routes()
    for (const role of settlementRoles) {
      for (const held of everyGroupChoice) {
        for (const view of views) {
          const reads = table.filter((route) => route.view === view.name && route.read)
          for (const route of reads) {
            expect(admits(route, role, held), `${role} ${held.join(',')} ${route.key}`).toBe(opens(view, { role, groups: held }))
          }
          for (const route of table.filter((each) => each.view === view.name && !each.read)) {
            expect(admits(route, role, held), `${role} ${held.join(',')} ${route.key}`).toBe(
              atLeast(role, 'settlement-manager') && opens(view, { role, groups: held }),
            )
          }
        }
      }
    }
  })

  it('lets a settlement admin alone read the payout authority and adopt an incarnation, routes nothing else to that role, and no screen calls them', async () => {
    const authority = everyRoute().filter((route) => route.role === 'settlement-admin')
    expect(authority.map((route) => route.key)).toEqual([
      'GET /settlement/payout-authority',
      'POST /settlement/payout-authority/adoption',
    ])
    expect(everyRoute().filter((route) => route.key.includes('/settlement/payout-authority'))).toEqual(authority)
    expect(authority.map((route) => route.view)).toEqual(authority.map(() => 'payout-stop'))
    for (const request of await requestsOf(Object.values(screenCalls).flat())) {
      expect(authority.filter((route) => route.pattern.test(request)), request).toEqual([])
    }
    for (const role of settlementRoles) {
      for (const route of authority) {
        expect(admits(route, role, [...groups]), `${role} ${route.key}`).toBe(role === 'settlement-admin')
      }
    }
  })

  it('opens no view to a role of the admin console', () => {
    for (const route of everyRoute()) {
      for (const role of ['admin', 'operator', 'viewer']) {
        expect(gatewayRoles()[route.role], route.key).not.toContain(role)
      }
    }
  })
})
