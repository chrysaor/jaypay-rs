import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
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
  const [reasonCode, setReasonCode] = useState<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const act = useMutation({
    mutationFn: actOn,
    onSuccess: (changed) => {
      setReason('')
      setReference('')
      onDone(done(changed))
      void queryClient.invalidateQueries({ queryKey: ['bank-statement'] })
    },
  })
  const send = (action: Evidence['action']) => {
    act.mutate({ differenceId, action, reasonCode, reason: reason.trim(), reference: reference.trim() })
  }
  return (
    <div className="stack">
      <label>
        Reason code for {subject}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {subject}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Evidence for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        {state === 'OPEN' ? (
          <button
            type="button"
            disabled={act.isPending || reason.trim() === ''}
            onClick={() => {
              send('investigate')
            }}
          >
            Investigate
          </button>
        ) : null}
        <button
          type="button"
          disabled={act.isPending || reason.trim() === '' || reference.trim() === ''}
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

export const differenceStates: Record<string, string> = {
  OPEN: 'Open',
  INVESTIGATING: 'Investigating',
  RESOLVED: 'Resolved',
}
