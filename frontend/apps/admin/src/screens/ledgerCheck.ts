import type { Evidence } from '@jaypay/ui/evidence'
import { useTrail } from '@jaypay/ui/trail'
import type { Words } from '@jaypay/ui/words'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import type { ReasonCode } from '../api/remittanceReview'

export type Acted = {
  actionId: number
  action: string
  staff: string | null
  reasonCode: string
  reason: string
  reference: string | null
  ledger: string | null
  actedAt: string
}

export type Found<A extends Acted> = {
  findingId: number
  kind: string
  state: string
  passesSeen: number
  firstPassId: number
  lastPassId: number
  firstSeenAt: string
  lastSeenAt: string
  ledger: string | null
  lastAction: A | null
}

type Page<Row> = { nextBefore: number | null } & Row

export type LedgerCheck<F extends Found<A>, A extends Acted> = {
  key: string
  service: string
  kinds: Words
  subjectOf: (finding: F) => string
  nameOf: (finding: F) => ReactNode
  serviceSide: (shown: F | A) => string | null
  findActions: (findingId: number, before: number | null) => Promise<Page<{ actions: A[] }>>
  accept: (finding: F, evidence: Evidence<ReasonCode>) => Promise<F>
  withdraw: (finding: F, evidence: Evidence<ReasonCode>) => Promise<F>
}

export function useFindings<F, S extends string>(
  key: string,
  find: (state: S, before: number | null) => Promise<Page<{ findings: F[] }>>,
  state: S,
  trailName: string,
) {
  const trail = useTrail(trailName)
  const listed = useQuery({
    queryKey: [key, 'findings', state, trail.before],
    queryFn: () => find(state, trail.before),
    placeholderData: keepPreviousData,
  })
  return { trail, listed, findings: listed.data?.findings ?? [] }
}

export type ShownFindings<F> = {
  trail: ReturnType<typeof useTrail>
  listed: { data: { nextBefore: number | null } | undefined; error: Error | null; isFetching: boolean }
  findings: F[]
}
