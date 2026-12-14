import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  findMerchantPayoutStops,
  findPayoutStop,
  liftPayoutStop,
  reasonCodes,
  stopPayouts,
  type PayoutStop as Stop,
} from '../api/payout'
import { exportPaths } from '../api/export'
import { EvidenceForm } from '../EvidenceForm'
import { ExportMenu } from '../ExportMenu'
import { useAccess, useMemberId } from '../permissions'

const causes: Record<string, string> = {
  LEDGER_DOES_NOT_RECONCILE: 'The ledger does not reconcile',
  STAFF: 'Stopped by a person',
}

function labelOf(labels: Record<string, string>, code: string | null) {
  return code === null ? '-' : (labels[code] ?? code)
}

function useRefresh() {
  const queryClient = useQueryClient()
  return () => {
    void queryClient.invalidateQueries({ queryKey: ['payout-stop'] })
    void queryClient.invalidateQueries({ queryKey: ['payout-stop-merchants'] })
  }
}

function Lift() {
  const refresh = useRefresh()
  const lift = useMutation({ mutationFn: liftPayoutStop, onSettled: refresh })
  return (
    <div className="stack">
      <EvidenceForm
        subject="lifting the stop"
        buttons={[{ key: 'lift', label: 'Lift the stop' }]}
        pending={lift.isPending}
        onAct={(_, evidence) => {
          lift.mutate(evidence)
        }}
      />
      {lift.data ? (
        <p className="notice notice-success" role="status">
          Payouts run again.
        </p>
      ) : null}
      <ErrorNotice error={lift.error} />
    </div>
  )
}

function StopEveryPayout() {
  const refresh = useRefresh()
  const stop = useMutation({ mutationFn: stopPayouts, onSettled: refresh })
  return (
    <section className="stack">
      <h2>Stop every payout</h2>
      <EvidenceForm
        subject="stopping every payout"
        buttons={[{ key: 'stop', label: 'Stop every payout' }]}
        pending={stop.isPending}
        onAct={(_, evidence) => {
          stop.mutate(evidence)
        }}
      />
      {stop.data ? (
        <p className="notice notice-success" role="status">
          Every payout is stopped.
        </p>
      ) : null}
      <ErrorNotice error={stop.error} />
    </section>
  )
}

function StopOneMerchant() {
  const refresh = useRefresh()
  const [merchantId, setMerchantId] = useState('')
  const stop = useMutation({
    mutationFn: stopPayouts,
    onSuccess: () => {
      setMerchantId('')
    },
    onSettled: refresh,
  })
  return (
    <section className="stack">
      <h2>Stop the payouts of one merchant</h2>
      <label>
        Merchant id
        <input
          value={merchantId}
          maxLength={20}
          onChange={(event) => {
            setMerchantId(event.target.value)
          }}
        />
      </label>
      <EvidenceForm
        subject="stopping the payouts of a merchant"
        buttons={[{ key: 'stop', label: 'Stop the payouts of this merchant' }]}
        pending={stop.isPending || merchantId.trim() === ''}
        onAct={(_, evidence) => {
          stop.mutate({ ...evidence, merchantId: merchantId.trim() })
        }}
      />
      {stop.data ? (
        <p className="notice notice-success" role="status">
          The payouts of merchant {stop.data.merchantId} are stopped.
        </p>
      ) : null}
      <ErrorNotice error={stop.error} />
    </section>
  )
}

function LiftMerchant({ merchantId }: { merchantId: string }) {
  const refresh = useRefresh()
  const lift = useMutation({ mutationFn: liftPayoutStop, onSettled: refresh })
  return (
    <div className="stack">
      <EvidenceForm
        subject={`lifting the stop of merchant ${merchantId}`}
        buttons={[{ key: 'lift', label: `Lift the stop of merchant ${merchantId}` }]}
        pending={lift.isPending}
        onAct={(_, evidence) => {
          lift.mutate({ ...evidence, merchantId })
        }}
      />
      <ErrorNotice error={lift.error} />
    </div>
  )
}

function MerchantStops() {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const trail = useTrail()
  const stops = useQuery({
    queryKey: ['payout-stop-merchants', trail.before],
    queryFn: () => findMerchantPayoutStops(trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = (stops.data?.stops ?? []).filter((stop): stop is Stop & { merchantId: string } => stop.merchantId !== null)
  return (
    <section className="stack">
      <h2>Merchants whose payouts are stopped</h2>
      <ExportMenu what="the stopped merchants" path={exportPaths.merchantPayoutStops} />
      <ErrorNotice error={stops.error} />
      {stops.data?.stops.length === 0 ? (
        <p className="empty">
          {trail.before === null
            ? 'No merchant has its payouts stopped.'
            : 'No merchant on this page has its payouts stopped any more. Newer pages may still hold some.'}
        </p>
      ) : null}
      {rows.length > 0 ? (
        <table aria-label="Merchants whose payouts are stopped">
          <thead>
            <tr>
              <th>Merchant</th>
              <th>Stopped at</th>
              <th>Stopped by</th>
              <th>Reason code</th>
              <th>Why</th>
              <th>Reference</th>
              {acts ? <th>Lift</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((stop) => (
              <tr key={stop.stopId ?? stop.merchantId}>
                <td>{memberId(stop.merchantId)}</td>
                <td>{stop.stoppedAt === null ? '-' : formatDateTime(stop.stoppedAt)}</td>
                <td>{stop.stoppedBy ?? '-'}</td>
                <td>{labelOf(reasonCodes, stop.reasonCode)}</td>
                <td>{stop.reason ?? '-'}</td>
                <td>{stop.reference ?? '-'}</td>
                {acts ? (
                  <td>
                    <LiftMerchant merchantId={stop.merchantId} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={stops.data?.nextBefore} busy={stops.isFetching} />
    </section>
  )
}

export function PayoutStop() {
  const { acts } = useAccess()
  const stop = useQuery({ queryKey: ['payout-stop'], queryFn: findPayoutStop })
  return (
    <>
      <h1>Payout stop</h1>
      <p className="summary">
        payment-service stops every payout when the ledger does not reconcile, and a settlement manager stops every
        payout or the payouts of one merchant with a reason code, a reason and a reference. Each stop is recorded with
        when, why and by whom, and payouts stay stopped until a settlement manager lifts the stop with a reason code, a
        reason and a reference. A reconciliation that balances again does not lift a stop.
      </p>
      <ErrorNotice error={stop.error} />
      {stop.data ? (
        <dl>
          <dt>Payouts</dt>
          <dd>{stop.data.stopped ? 'Stopped' : 'Running'}</dd>
          <dt>Cause</dt>
          <dd>{labelOf(causes, stop.data.cause)}</dd>
          <dt>Stopped at</dt>
          <dd>{stop.data.stoppedAt === null ? '-' : formatDateTime(stop.data.stoppedAt)}</dd>
          <dt>Stopped by</dt>
          <dd>{stop.data.stoppedBy ?? '-'}</dd>
          <dt>Reason code</dt>
          <dd>{labelOf(reasonCodes, stop.data.reasonCode)}</dd>
          <dt>Why</dt>
          <dd>{stop.data.reason ?? '-'}</dd>
          <dt>Reference</dt>
          <dd>{stop.data.reference ?? '-'}</dd>
          <dt>Lifted at</dt>
          <dd>{stop.data.liftedAt === null ? '-' : formatDateTime(stop.data.liftedAt)}</dd>
          <dt>Lifted by</dt>
          <dd>{stop.data.liftedBy ?? '-'}</dd>
          <dt>Reason for the lift</dt>
          <dd>{stop.data.liftReason ?? '-'}</dd>
          <dt>Reason code of the lift</dt>
          <dd>{labelOf(reasonCodes, stop.data.liftReasonCode)}</dd>
          <dt>Reference of the lift</dt>
          <dd>{stop.data.liftReference ?? '-'}</dd>
        </dl>
      ) : null}
      {stop.data?.stopped && acts ? <Lift /> : null}
      {stop.data && !stop.data.stopped && acts ? <StopEveryPayout /> : null}
      <MerchantStops />
      {acts ? <StopOneMerchant /> : null}
    </>
  )
}
