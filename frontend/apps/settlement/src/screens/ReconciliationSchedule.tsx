import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useMarkTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  changeReconcileSchedule,
  findReconcileSchedule,
  findReconcileScheduleChanges,
  reasonCodes,
  reconcileEveryLimits,
  type ReasonCode,
} from '../api/payout'
import { exportPaths } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { formatEvery } from '../format'
import { useAccess } from '../permissions'

const reasonCodeLabels: Partial<Record<string, string>> = reasonCodes

function ChangeSchedule({ everySeconds }: { everySeconds: number }) {
  const queryClient = useQueryClient()
  const [seconds, setSeconds] = useState(String(everySeconds))
  const [reasonCode, setReasonCode] = useState<ReasonCode>('OTHER')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const change = useMutation({
    mutationFn: changeReconcileSchedule,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['reconcile-schedule'] })
    },
  })
  const wanted = Number(seconds)
  const inRange =
    Number.isInteger(wanted) && wanted >= reconcileEveryLimits.shortest && wanted <= reconcileEveryLimits.longest
  return (
    <div className="stack">
      <label>
        Seconds between reconciliations
        <input
          type="number"
          min={reconcileEveryLimits.shortest}
          max={reconcileEveryLimits.longest}
          step={1}
          value={seconds}
          onChange={(event) => {
            setSeconds(event.target.value)
          }}
        />
      </label>
      <label>
        Reason code for the schedule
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
        Reason for the schedule
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for the schedule
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        <button
          type="button"
          disabled={change.isPending || !inRange || wanted === everySeconds || reason.trim() === ''}
          onClick={() => {
            change.mutate({
              everySeconds: wanted,
              reasonCode,
              reason: reason.trim(),
              reference: reference.trim(),
            })
          }}
        >
          Change the schedule
        </button>
      </div>
      {change.data ? (
        <p className="notice notice-success" role="status">
          The payments of each merchant are now reconciled every {formatEvery(change.data.everySeconds)}.
        </p>
      ) : null}
      <ErrorNotice error={change.error} />
    </div>
  )
}

export function ReconciliationSchedule() {
  const { acts } = useAccess()
  const schedule = useQuery({
    queryKey: ['reconcile-schedule'],
    queryFn: findReconcileSchedule,
  })
  const trail = useMarkTrail()
  const changes = useQuery({
    queryKey: ['reconcile-schedule', 'changes', trail.before],
    queryFn: () => findReconcileScheduleChanges(trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = changes.data?.changes ?? []
  return (
    <>
      <h1>Reconciliation schedule</h1>
      <p className="summary">
        payment-service checks the payments of each merchant against the ledger and the payouts on this schedule, and in
        every settlement run before it pays out. A mismatch holds the payouts of its merchant from the reconciliation
        that finds it. Every instance follows the stored schedule from its next check, and every change is recorded with
        its reason code, reason and reference.
      </p>
      <ErrorNotice error={schedule.error} />
      {schedule.data ? (
        <dl>
          <dt>Every</dt>
          <dd>{formatEvery(schedule.data.everySeconds)}</dd>
          <dt>Last reconciled</dt>
          <dd>{formatDateTime(schedule.data.checkedAt)}</dd>
          <dt>Next by</dt>
          <dd>{schedule.data.dueAt === null ? 'The next check' : formatDateTime(schedule.data.dueAt)}</dd>
        </dl>
      ) : null}
      {schedule.data && acts ? (
        <ChangeSchedule key={schedule.data.everySeconds} everySeconds={schedule.data.everySeconds} />
      ) : null}
      <h2>Changes of the schedule</h2>
      <ExportMenu what="the changes of the schedule" path={exportPaths.scheduleChanges} />
      <ErrorNotice error={changes.error} />
      {changes.data && rows.length === 0 ? (
        <p className="empty">
          {trail.page > 1 ? 'No change is left on this page.' : 'The schedule has not been changed.'}
        </p>
      ) : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Changed at</th>
              <th>Staff</th>
              <th>From</th>
              <th>To</th>
              <th>Reason code</th>
              <th>Reason</th>
              <th>Reference</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((change) => (
              <tr key={`${change.changedAt} ${String(change.everySecondsAfter)}`}>
                <td>{formatDateTime(change.changedAt)}</td>
                <td>{change.staff}</td>
                <td>{formatEvery(change.everySecondsBefore)}</td>
                <td>{formatEvery(change.everySecondsAfter)}</td>
                <td>{reasonCodeLabels[change.reasonCode] ?? change.reasonCode}</td>
                <td>{change.reason}</td>
                <td>{change.reference ?? '-'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} />
    </>
  )
}
