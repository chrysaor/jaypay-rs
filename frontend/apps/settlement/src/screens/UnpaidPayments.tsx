import { unpaidReasons, wordsOf } from '@jaypay/ui/words'
import { useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { findUnpaidPayments, settleAgain, type UnpaidPayment } from '../api/payout'
import { EvidenceForm } from '../EvidenceForm'
import { exportPaths, withFilter } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { formatWaiting } from '../format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { useAccess, useMemberId } from '../permissions'


const ledgerReasons = new Set([
  'LEDGER_REFUSED',
  'PAYMENT_DEBIT_NOT_IN_LEDGER',
  'PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT',
  'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT',
  'PAYMENT_DEBIT_OF_ANOTHER_FEE',
  'ENTRY_NOT_POSTABLE',
])

function lastPayoutOf(payment: UnpaidPayment): string {
  const batched = payment.payoutPrepared === true
  if (payment.payoutId === null) return batched ? 'In a batch without an outcome yet' : 'None'
  const last = `Payout ${String(payment.payoutId)}, ${payment.payoutStatus ?? ''}`
  return batched ? `${last}, now in a batch without an outcome yet` : last
}

function SettleAgain({ payment }: { payment: UnpaidPayment }) {
  const queryClient = useQueryClient()
  const settle = useMutation({
    mutationFn: settleAgain,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payouts'] })
      void queryClient.invalidateQueries({ queryKey: ['unpaid-payments'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceForm
        subject={`payment ${String(payment.paymentId)}`}
        buttons={[{ key: 'settle-again', label: 'Settle again' }]}
        pending={settle.isPending}
        onAct={(_, evidence) => {
          settle.mutate({ ...evidence, paymentId: payment.paymentId })
        }}
      />
      {settle.data ? (
        <p className="notice notice-success" role="status">
          The payment is {settle.data.paymentStatus}.
        </p>
      ) : null}
      <ErrorNotice error={settle.error} />
    </div>
  )
}

export function UnpaidPayments() {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const [params, setParams] = useSearchParams()
  const reason = params.get('reason') ?? ''
  const mark = useQueueMark('after')
  const unpaid = useQuery({
    queryKey: ['unpaid-payments', reason, mark.after],
    queryFn: () => findUnpaidPayments(reason, mark.after),
    placeholderData: keepPreviousData,
  })
  const shown = unpaid.data?.payments ?? []
  const found = unpaid.data?.total ?? 0
  const counted = new Map((unpaid.data?.byReason ?? []).map((count) => [count.reason, count.payments]))
  const every = [...counted.values()].reduce((sum, payments) => sum + payments, 0)
  const open = (nextReason: string) => {
    const next = new URLSearchParams(params)
    next.delete('reason')
    next.delete('after')
    if (nextReason) next.set('reason', nextReason)
    setParams(next)
  }
  const said = useRowIdShortcut()
  return (
    <>
      <h1>Unpaid payments</h1>
      <p className="summary">
        Every paid payment that no settlement run has paid out to its merchant, with the reason it waits. A payment
        leaves this list once it is settled. The alert PaidPaymentNotPaidOut fires when a payout is an hour past
        due, except for a merchant that is switched off, which waits here only. A payout is due once its payment is
        paid, and while the payouts go out in batches it is due at 09:00 of the banking day after the payment. Once the cause of a refusal of the ledger is fixed,
        a settlement manager settles the payment again with a reason. A batch without an outcome waits for the
        ledger to let it go, which a stop, a verification of the round or a limit that is missing or used up holds back,
        or for the answer of the bank. This list cannot tell which.
      </p>
      <ExportMenu what="the unpaid payments" path={withFilter(exportPaths.unpaidPayments, { reason })} />
      <ErrorNotice error={unpaid.error} />
      {unpaid.data && every === 0 ? <p className="empty">Every paid payment is paid out.</p> : null}
      {every > 0 ? (
        <>
          <div className="toolbar">
            <label>
              Reason
              <select
                value={reason}
                onChange={(event) => {
                  open(event.target.value)
                }}
              >
                <option value="">Every reason ({every})</option>
                {Object.entries(unpaidReasons).map(([code, label]) => (
                  <option key={code} value={code}>
                    {label} ({counted.get(code) ?? 0})
                  </option>
                ))}
              </select>
            </label>
          </div>
          {found === 0 ? <p className="empty">No payment waits for this reason.</p> : null}
          {found > 0 ? (
            <p className="muted">
              {found} {found === 1 ? 'payment waits' : 'payments wait'}
              {reason ? ' for this reason' : ''}, the oldest first.
            </p>
          ) : null}
          {shown.length > 0 ? (
            <>
              <table>
                <thead>
                  <tr>
                    <th>Payment</th>
                    <th>Merchant</th>
                    <th>Payout</th>
                    <th>Paid at</th>
                    <th>Waiting</th>
                    <th>Reason</th>
                    <th>Last payout</th>
                    {acts ? <th>Payment action</th> : null}
                  </tr>
                </thead>
                <tbody>
                  {shown.map((payment) => (
                    <tr key={payment.paymentId}>
                      <td>
                        <PublicId id={payment.publicId ?? null} internal={payment.paymentId} />
                      </td>
                      <td>{memberId(payment.franchiseId)}</td>
                      <td>{formatWon(payment.amount)}</td>
                      <td>{formatDateTime(payment.paidAt)}</td>
                      <td>{formatWaiting(payment.waitingSeconds)}</td>
                      <td>{wordsOf(unpaidReasons, payment.reason)}</td>
                      <td>{lastPayoutOf(payment)}</td>
                      {acts ? (
                        <td>{ledgerReasons.has(payment.reason) ? <SettleAgain payment={payment} /> : null}</td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          ) : null}
        </>
      ) : null}
      <QueuePager mark={mark} nextAfter={unpaid.data?.nextAfter} busy={unpaid.isFetching} label="Pages of the unpaid payments" />
      <CopiedNotice said={said} />
    </>
  )
}
