import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'

export type Evidence = {
  differenceId: number
  action: 'investigate' | 'resolve'
  reasonCode: ReasonCode
  reason: string
  reference: string
}

type ActProps<T> = {
  differenceId: number
  state: string
  subject: string
  actOn: (evidence: Evidence) => Promise<T>
  done: (changed: T) => string
  onDone: (message: string) => void
}

export function DifferenceAct<T>({ differenceId, state, subject, actOn, done, onDone }: ActProps<T>) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const act = useMutation({
    mutationFn: actOn,
    onSuccess: (changed) => {
      evidence.clear()
      onDone(done(changed))
      void queryClient.invalidateQueries({ queryKey: ['bank-statement'] })
    },
  })
  const send = (action: Evidence['action']) => {
    act.mutate({ differenceId, action, ...evidence.taken() })
  }
  return (
    <div className="stack">
      <EvidenceFields subject={subject} codes={reasonCodes} evidence={evidence} referenceLabel="Evidence" />
      <div className="toolbar">
        {state === 'OPEN' ? (
          <button
            type="button"
            disabled={act.isPending || !evidence.given}
            onClick={() => {
              send('investigate')
            }}
          >
            Investigate
          </button>
        ) : null}
        <button
          type="button"
          disabled={act.isPending || !evidence.given || !evidence.referenced}
          onClick={() => {
            send('resolve')
          }}
        >
          Resolve
        </button>
      </div>
      <ErrorNotice error={act.error} />
    </div>
  )
}

type Change = {
  changeId: number
  action: string
  changedAt: string
  staff: string | null
  service: string | null
  reason: string
  reference: string | null
}

type HistoryProps = {
  queryKey: readonly unknown[]
  load: () => Promise<{ changes: Change[] }>
}

export function DifferenceHistory({ queryKey, load }: HistoryProps) {
  const changes = useQuery({ queryKey, queryFn: load })
  return (
    <>
      <ErrorNotice error={changes.error} />
      <ul className="history">
        {(changes.data?.changes ?? []).map((change) => (
          <li key={change.changeId}>
            {formatDateTime(change.changedAt)} {change.action} by {change.staff ?? `System (${change.service ?? 'unknown'})`}:{' '}
            {change.reason}
            {change.reference === null ? '' : `, evidence ${change.reference}`}
          </li>
        ))}
      </ul>
    </>
  )
}
