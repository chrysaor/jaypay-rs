import { useStaff } from './session'

export type Role = 'ADMIN' | 'OPERATOR' | 'VIEWER'

type Access = {
  label: string
  editMembers: boolean
  manageApiKeys: boolean
}

export const roles: Record<Role, Access> = {
  ADMIN: { label: 'Admin', editMembers: true, manageApiKeys: true },
  OPERATOR: { label: 'Operator', editMembers: true, manageApiKeys: true },
  VIEWER: { label: 'Viewer', editMembers: false, manageApiKeys: false },
}

export function useAccess() {
  return roles[useStaff().staff.role]
}
