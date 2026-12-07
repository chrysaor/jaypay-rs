import { useStaff } from './session'
import { atLeast } from './roles'

export function useAccess() {
  const { role } = useStaff().staff
  return { acts: atLeast(role, 'settlement-manager'), seesMemberIds: atLeast(role, 'settlement-manager') }
}

export function maskedId(id: string) {
  return id.length > 4 ? `${id.slice(0, 2)}••••${id.slice(-2)}` : '••••'
}

export function useMemberId() {
  const { seesMemberIds } = useAccess()
  return (id: string) => (seesMemberIds ? id : maskedId(id))
}
