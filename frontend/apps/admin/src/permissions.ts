import { useStaff } from './session'

export type Role = 'ADMIN' | 'OPERATOR' | 'VIEWER'

type Access = {
  label: string
  editMembers: boolean
  approveCheckpoint: boolean
  repairCheckpoint: boolean
  pauseJobs: boolean
  runJobs: boolean
  recheckPayouts: boolean
  releasePayoutHolds: boolean
}

export const roles: Record<Role, Access> = {
  ADMIN: { label: 'Admin', editMembers: true, approveCheckpoint: true, repairCheckpoint: true, pauseJobs: true, runJobs: true, recheckPayouts: true, releasePayoutHolds: true },
  OPERATOR: { label: 'Operator', editMembers: true, approveCheckpoint: true, repairCheckpoint: false, pauseJobs: false, runJobs: true, recheckPayouts: true, releasePayoutHolds: true },
  VIEWER: { label: 'Viewer', editMembers: false, approveCheckpoint: false, repairCheckpoint: false, pauseJobs: false, runJobs: false, recheckPayouts: false, releasePayoutHolds: false },
}

export function useAccess() {
  return roles[useStaff().staff.role]
}
