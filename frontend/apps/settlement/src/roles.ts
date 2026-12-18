export const settlementRoles = ['settlement-viewer', 'settlement-operator', 'settlement-manager', 'settlement-admin'] as const
export const groups = ['finance', 'merchant-operations', 'risk'] as const

export type SettlementRole = (typeof settlementRoles)[number]
export type Group = (typeof groups)[number]

export const roleLabels: Record<SettlementRole, string> = {
  'settlement-viewer': 'Settlement viewer',
  'settlement-operator': 'Settlement operator',
  'settlement-manager': 'Settlement manager',
  'settlement-admin': 'Settlement admin',
}

export const groupLabels: Record<Group, string> = {
  finance: 'Finance',
  'merchant-operations': 'Merchant operations',
  risk: 'Risk',
}

export function atLeast(role: SettlementRole, lowest: SettlementRole) {
  return settlementRoles.indexOf(role) >= settlementRoles.indexOf(lowest)
}
