import { useQueries, useQuery } from '@tanstack/react-query'
import { findMemberName } from './api/members'

function nameQuery(membershipId: string) {
  return { queryKey: ['member-name', membershipId], queryFn: () => findMemberName(membershipId), staleTime: 60_000 }
}

export function useMemberName(membershipId: string | null) {
  return useQuery({ ...nameQuery(membershipId ?? ''), enabled: membershipId !== null })
}

export function useMemberNames(membershipIds: readonly string[]) {
  const unique = [...new Set(membershipIds)]
  const results = useQueries({ queries: unique.map(nameQuery) })
  const names = new Map<string, string>()
  unique.forEach((membershipId, index) => {
    const name = results[index]?.data?.name
    if (name) names.set(membershipId, name)
  })
  return (membershipId: string) => names.get(membershipId) ?? `member ${membershipId}`
}
