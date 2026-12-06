import { useMember } from '../session'

export function useMerchant() {
  return useMember().membershipId
}
