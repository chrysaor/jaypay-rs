import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { findUnpaidPayments, settleAgain, type UnpaidPayment } from '../api/payout'
import { EvidenceForm } from '../EvidenceForm'
import { exportPaths, withFilter } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { formatWaiting } from '../format'
import { Pager, PastLastPage } from '../Pager'
import { pageCount, pageOf, rowsOfPage } from '../pages'
import { useAccess, useMemberId } from '../permissions'

const reasons: Record<string, string> = {
  MERCHANT_SWITCHED_OFF: 'The merchant is switched off',
  NO_BANK_ACCOUNT: 'The merchant has no registered bank account',
  BANK_ACCOUNT_NOT_VALID: 'The bank account of the merchant is not valid',
  LEDGER_REFUSED: 'The ledger refused to record the payout',
  PAYMENT_DEBIT_NOT_IN_LEDGER: 'The ledger holds no debit of the payment',
  PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT: 'The ledger holds the debit of the payment for another merchant',
  PAYMENT_DEBIT_OF_ANOTHER_AMOUNT: 'The ledger holds the debit of the payment with another amount',
  PAYMENT_DEBIT_OF_ANOTHER_FEE: 'The ledger holds the debit of the payment with another fee',
  ENTRY_NOT_POSTABLE: 'The ledger cannot post the entry of the payout until its defect is fixed',
  PAYOUT_UNCONFIRMED: 'The bank has not answered the payout',
  PAYOUT_PROCESSING: 'The bank still processes the payout',
  PAYOUT_NEEDS_REVIEW: 'Nobody could ask the bank about the payout for too long',
  PAYOUT_NOT_SENT: 'The bank never received the payout, and the next run sends a new attempt',
  PAYOUT_REFUSED: 'The bank refused the payout',
  PAYOUT_CLOSED_BUT_PAID: 'The bank paid a payout a person had closed as not paid without the bank',
  PAYOUT_NOT_SETTLED: 'The bank paid, and the ledger has not confirmed it',
  NOT_TRIED: 'No settlement run has tried it',
  MERCHANT_PAYOUTS_STOPPED: 'A settlement manager stopped the payouts of the merchant',
  MERCHANT_NOT_RECONCILED: 'The payments of the merchant do not reconcile with the ledger',
  REFUND_IN_PROGRESS: 'A refund of the payment is open, or the payment is refunded in full',
  MERCHANT_BALANCE_NEGATIVE: 'The merchant owes more for refunds than it is owed',
}

const ledgerReasons = new Set([
  'LEDGER_REFUSED',
  'PAYMENT_DEBIT_NOT_IN_LEDGER',
  'PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT',
  'PAYMENT_DEBIT_OF_ANOTHER_AMOUNT',
  'PAYMENT_DEBIT_OF_ANOTHER_FEE',
  'ENTRY_NOT_POSTABLE',
])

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
  const unpaid = useQuery({ queryKey: ['unpaid-payments'], queryFn: findUnpaidPayments })
  const [params, setParams] = useSearchParams()
  const reason = params.get('reason') ?? ''
  const page = pageOf(params.get('page'))
  const payments = unpaid.data ?? []
  const found = reason ? payments.filter((payment) => payment.reason === reason) : payments
  const pages = pageCount(found.length)
  const shown = rowsOfPage(found, page)
  const open = (nextReason: string, nextPage: number) => {
    const next = new URLSearchParams(params)
    next.delete('reason')
    next.delete('page')
    if (nextReason) next.set('reason', nextReason)
    if (nextPage > 1) next.set('page', String(nextPage))
    setParams(next)
  }
  return (
    <>
      <h1>Unpaid payments</h1>
      <p className="summary">
        Every paid payment that no settlement run has paid out to its merchant, with the reason it waits. A payment
        leaves this list once it is settled. The alert PaidPaymentNotPaidOut fires when one has waited an hour, except
        for a merchant that is switched off, which waits here only. Once the cause of a refusal of the ledger is fixed,
        a settlement manager settles the payment again with a reason.
      </p>
      <ExportMenu what="the unpaid payments" path={withFilter(exportPaths.unpaidPayments, { reason })} />
      <ErrorNotice error={unpaid.error} />
      {unpaid.data?.length === 0 ? <p className="empty">Every paid payment is paid out.</p> : null}
      {payments.length > 0 ? (
        <>
          <div className="toolbar">
            <label>
              Reason
              <select
                value={reason}
                onChange={(event) => {
                  open(event.target.value, 1)
                }}
              >
                <option value="">Every reason ({payments.length})</option>
                {Object.entries(reasons).map(([code, label]) => (
                  <option key={code} value={code}>
                    {label} ({payments.filter((payment) => payment.reason === code).length})
                  </option>
                ))}
              </select>
            </label>
          </div>
          {found.length === 0 ? <p className="empty">No payment waits for this reason.</p> : null}
          {found.length > 0 && shown.length === 0 ? (
            <PastLastPage
              page={page}
              pages={pages}
              onOpen={(nextPage) => {
                open(reason, nextPage)
              }}
            />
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
                      <td>#{payment.paymentId}</td>
                      <td>{memberId(payment.franchiseId)}</td>
                      <td>{formatWon(payment.amount)}</td>
                      <td>{formatDateTime(payment.paidAt)}</td>
                      <td>{formatWaiting(payment.waitingSeconds)}</td>
                      <td>{reasons[payment.reason] ?? payment.reason}</td>
                      <td>
                        {payment.payoutId === null
                          ? 'None'
                          : `Payout ${String(payment.payoutId)}, ${payment.payoutStatus ?? ''}`}
                      </td>
                      {acts ? (
                        <td>{ledgerReasons.has(payment.reason) ? <SettleAgain payment={payment} /> : null}</td>
                      ) : null}
                    </tr>
                  ))}
                </tbody>
              </table>
              <Pager
                page={page}
                pages={pages}
                onOpen={(nextPage) => {
                  open(reason, nextPage)
                }}
              />
            </>
          ) : null}
        </>
      ) : null}
    </>
  )
}
