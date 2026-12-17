export const sections = {
  topUps: 'waiting-top-ups',
  directTopUps: 'waiting-direct-top-ups',
  remittances: 'waiting-remittances',
  payments: 'waiting-payments',
  lateWork: 'waiting-late-work',
  pendingAccounts: 'waiting-pending-accounts',
} as const

export const topUpStates: Record<string, string> = {
  ROLLBACK_UNCONFIRMED: 'Refund not confirmed',
  CHARGE_REFUSED_BUT_MOVED: 'Charge refused, money moved',
  DEADLINE_FAILED: 'Deadline failed',
}
