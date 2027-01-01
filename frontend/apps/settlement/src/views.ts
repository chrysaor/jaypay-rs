import type { ComponentType } from 'react'
import { Approvals } from './screens/Approvals'
import { Exports } from './screens/Exports'
import { MerchantReconciliation } from './screens/MerchantReconciliation'
import { PayoutLimits } from './screens/PayoutLimits'
import { PayoutStop } from './screens/PayoutStop'
import { Payouts } from './screens/Payouts'
import { ReconciliationSchedule } from './screens/ReconciliationSchedule'
import { Refunds } from './screens/Refunds'
import { Reports } from './screens/Reports'
import { UnpaidPayments } from './screens/UnpaidPayments'
import { WebhookDeliveries } from './screens/WebhookDeliveries'
import { atLeast, type Group, type SettlementRole } from './roles'

export { groups, settlementRoles, type Group, type SettlementRole } from './roles'

export type View = {
  name: string
  label: string
  groups: readonly Group[]
  role: SettlementRole
  screen: ComponentType
}

export const views: readonly View[] = [
  { name: 'payouts', label: 'Payouts', groups: ['finance', 'merchant-operations'], role: 'settlement-operator', screen: Payouts },
  {
    name: 'unpaid-payments',
    label: 'Unpaid payments',
    groups: ['finance', 'merchant-operations'],
    role: 'settlement-operator',
    screen: UnpaidPayments,
  },
  {
    name: 'merchant-reconciliation',
    label: 'Merchant reconciliation',
    groups: ['finance', 'merchant-operations', 'risk'],
    role: 'settlement-operator',
    screen: MerchantReconciliation,
  },
  {
    name: 'reconciliation-schedule',
    label: 'Reconciliation schedule',
    groups: ['finance'],
    role: 'settlement-viewer',
    screen: ReconciliationSchedule,
  },
  { name: 'payout-stop', label: 'Payout stop', groups: ['finance', 'risk'], role: 'settlement-viewer', screen: PayoutStop },
  { name: 'payout-limits', label: 'Payout limits', groups: ['finance', 'risk'], role: 'settlement-viewer', screen: PayoutLimits },
  { name: 'approvals', label: 'Approvals', groups: ['finance', 'merchant-operations', 'risk'], role: 'settlement-operator', screen: Approvals },
  { name: 'refunds', label: 'Refunds', groups: ['finance', 'merchant-operations', 'risk'], role: 'settlement-operator', screen: Refunds },
  {
    name: 'webhook-deliveries',
    label: 'Webhook deliveries',
    groups: ['merchant-operations'],
    role: 'settlement-operator',
    screen: WebhookDeliveries,
  },
  {
    name: 'reports',
    label: 'Reports',
    groups: ['finance', 'merchant-operations', 'risk'],
    role: 'settlement-viewer',
    screen: Reports,
  },
  {
    name: 'exports',
    label: 'Export record',
    groups: ['finance', 'merchant-operations', 'risk'],
    role: 'settlement-manager',
    screen: Exports,
  },
]

export function opens(view: View, staff: { role: SettlementRole; groups: readonly Group[] }) {
  return atLeast(staff.role, view.role) && staff.groups.some((group) => view.groups.includes(group))
}
