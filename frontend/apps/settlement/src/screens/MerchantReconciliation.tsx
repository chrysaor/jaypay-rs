import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { findMerchantReconciliation, reconcileAgain, type Mismatch } from '../api/payout'
import { EvidenceForm } from '../EvidenceForm'
import { exportPaths } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { useAccess, useMemberId } from '../permissions'

const equations: Record<string, string> = {
  SALES: 'Sales of the payments against the ledger',
  PAYABLES: 'What the merchant is owed against the ledger',
  OPEN_PAYOUTS: 'Payouts sent and not answered against the ledger',
  CONFIRMED_PAYOUTS: 'Payouts the bank paid against the ledger',
  SETTLED_PAYOUTS: 'Settled payouts against the ledger',
  FEES: 'Fees of the payments against the ledger',
}

function ReconcileAgain({ merchantId }: { merchantId: string }) {
  const queryClient = useQueryClient()
  const reconcile = useMutation({
    mutationFn: reconcileAgain,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['merchant-reconciliation'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceForm
        subject={`merchant ${merchantId}`}
        buttons={[{ key: 'reconcile-again', label: 'Reconcile again' }]}
        pending={reconcile.isPending}
        onAct={(_, evidence) => {
          reconcile.mutate({ ...evidence, merchantId })
        }}
      />
      {reconcile.data ? (
        <p className="notice notice-success" role="status">
          {reconcile.data.status === 'RECONCILED'
            ? 'The payments of the merchant reconcile again.'
            : `The merchant still does not reconcile, with ${String(reconcile.data.mismatches.length)} mismatches.`}
        </p>
      ) : null}
      <ErrorNotice error={reconcile.error} />
    </div>
  )
}

function merchantsOf(mismatches: Mismatch[]) {
  return mismatches
    .map((mismatch) => mismatch.merchantId)
    .filter((merchant, index, all): merchant is string => merchant !== null && all.indexOf(merchant) === index)
}

export function MerchantReconciliation() {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const reconciliation = useQuery({ queryKey: ['merchant-reconciliation'], queryFn: findMerchantReconciliation })
  const mismatches = reconciliation.data?.mismatches ?? []
  return (
    <>
      <h1>Merchant reconciliation</h1>
      <p className="summary">
        Every mismatch the last reconciliation of each merchant found between the payments, the payouts and the ledger.
        A mismatch holds the payouts of its merchant until a reconciliation finds it gone. Once its cause is fixed, a
        settlement manager reconciles the merchant again, and the reason code, reason and reference are recorded.
      </p>
      <ExportMenu what="the mismatches" path={exportPaths.merchantReconciliation} />
      <ErrorNotice error={reconciliation.error} />
      {reconciliation.data ? (
        <dl>
          <dt>Last reconciled</dt>
          <dd>{formatDateTime(reconciliation.data.checkedAt)}</dd>
        </dl>
      ) : null}
      {reconciliation.data && mismatches.length === 0 ? (
        <p className="empty">The payments of every merchant reconcile.</p>
      ) : null}
      {mismatches.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Merchant</th>
              <th>Equation</th>
              <th>Expected</th>
              <th>Found</th>
              <th>In flight</th>
              <th>Holds payouts</th>
              <th>First seen</th>
              <th>Last checked</th>
            </tr>
          </thead>
          <tbody>
            {mismatches.map((mismatch) => (
              <tr key={mismatch.mismatchId}>
                <td>{mismatch.merchantId === null ? 'Every merchant' : memberId(mismatch.merchantId)}</td>
                <td>{equations[mismatch.equation] ?? mismatch.equation}</td>
                <td>{formatWon(mismatch.expected)}</td>
                <td>{formatWon(mismatch.found)}</td>
                <td>{formatWon(mismatch.inFlight)}</td>
                <td>{mismatch.holdsPayouts ? 'Yes' : 'No'}</td>
                <td>{formatDateTime(mismatch.firstSeenAt)}</td>
                <td>{formatDateTime(mismatch.lastCheckedAt)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      {acts && merchantsOf(mismatches).length > 0 ? (
        <>
          <h2>Reconcile a merchant again</h2>
          {merchantsOf(mismatches).map((merchantId) => (
            <ReconcileAgain key={merchantId} merchantId={merchantId} />
          ))}
        </>
      ) : null}
    </>
  )
}
