import { useStaff } from './session'

export type Role = 'ADMIN' | 'OPERATOR' | 'VIEWER'

type Access = {
  label: string
  editMembers: boolean
  approveCheckpoint: boolean
  repairCheckpoint: boolean
}

export const roles: Record<Role, Access> = {
  ADMIN: { label: 'Admin', editMembers: true, approveCheckpoint: true, repairCheckpoint: true },
  OPERATOR: { label: 'Operator', editMembers: true, approveCheckpoint: true, repairCheckpoint: false },
  VIEWER: { label: 'Viewer', editMembers: false, approveCheckpoint: false, repairCheckpoint: false },
}

export function useAccess() {
  return roles[useStaff().staff.role]
}
