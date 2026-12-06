import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { findPayoutStop, liftPayoutStop } from '../api/payout'
import { useAccess } from '../permissions'

function Lift() {
  const queryClient = useQueryClient()
  const [reason, setReason] = useState('')
  const lift = useMutation({
    mutationFn: liftPayoutStop,
    onSuccess: () => {
      setReason('')
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payout-stop'] })
    },
  })
  return (
    <div className="stack">
      <label>
        Reason for the lift
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        <button
          type="button"
          disabled={lift.isPending || reason.trim() === ''}
          onClick={() => {
            lift.mutate({ reason: reason.trim() })
          }}
        >
          Lift the stop
        </button>
      </div>
      {lift.data ? (
        <p className="notice notice-success" role="status">
          Payouts run again.
        </p>
      ) : null}
      <ErrorNotice error={lift.error} />
    </div>
  )
}

export function PayoutStop() {
  const { acts } = useAccess()
  const stop = useQuery({ queryKey: ['payout-stop'], queryFn: findPayoutStop })
  return (
    <>
      <h1>Payout stop</h1>
      <p className="summary">
        payment-service stops every payout when the ledger does not reconcile, and records when and why. Payouts stay
        stopped until a settlement manager lifts the stop with a reason, and the lift is recorded with that person.
      </p>
      <ErrorNotice error={stop.error} />
      {stop.data ? (
        <dl>
          <dt>Payouts</dt>
          <dd>{stop.data.stopped ? 'Stopped' : 'Running'}</dd>
          <dt>Stopped at</dt>
          <dd>{stop.data.stoppedAt === null ? '-' : formatDateTime(stop.data.stoppedAt)}</dd>
          <dt>Why</dt>
          <dd>{stop.data.reason ?? '-'}</dd>
          <dt>Lifted at</dt>
          <dd>{stop.data.liftedAt === null ? '-' : formatDateTime(stop.data.liftedAt)}</dd>
          <dt>Lifted by</dt>
          <dd>{stop.data.liftedBy ?? '-'}</dd>
          <dt>Reason for the lift</dt>
          <dd>{stop.data.liftReason ?? '-'}</dd>
        </dl>
      ) : null}
      {stop.data?.stopped && acts ? <Lift /> : null}
    </>
  )
}
