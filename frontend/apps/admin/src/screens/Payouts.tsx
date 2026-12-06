import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link, useSearchParams } from 'react-router'
import {
  askBankAgain,
  changeReconcileSchedule,
  findPayouts,
  findReconcileSchedule,
  findReconcileScheduleChanges,
  findUnpaidPayments,
  payoutStatuses,
  reconcileEveryLimits,
  type Payout,
  type PayoutStatus,
} from '../api/payout'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { Pager, PastLastPage } from '../Pager'
import { pageCount, pageOf, rowsOfPage } from '../pages'
import { useAccess } from '../permissions'

const reasons: Record<string, string> = {
  MERCHANT_SWITCHED_OFF: 'The merchant is switched off',
  NO_BANK_ACCOUNT: 'The merchant has no registered bank account',
  BANK_ACCOUNT_NOT_VALID: 'The bank account of the merchant is not valid',
  LEDGER_REFUSED: 'The ledger refused to record the payout',
  PAYOUT_UNCONFIRMED: 'The bank has not answered the payout',
  PAYOUT_REFUSED: 'The bank refused the payout',
  PAYOUT_NOT_SETTLED: 'The bank paid, and the ledger has not confirmed it',
  NOT_TRIED: 'No settlement run has tried it',
  MERCHANT_NOT_RECONCILED: 'The payments of the merchant do not reconcile with the ledger',
}

const statusLabels: Record<PayoutStatus, string> = {
  UNCONFIRMED: 'Unconfirmed',
  REFUSED: 'Refused',
  PAID: 'Paid',
}

const answers: Record<string, string> = {
  PAID: 'The bank paid the payout.',
  REFUSED: 'The bank refused the payout.',
  UNCONFIRMED: 'The bank still has not answered.',
}

function formatWaiting(seconds: number) {
  const minutes = Math.floor(seconds / 60)
  if (minutes < 1) return 'under a minute'
  const hours = Math.floor(minutes / 60)
  if (hours < 1) return `${String(minutes)} min`
  const days = Math.floor(hours / 24)
  return days < 1 ? `${String(hours)} h ${String(minutes % 60)} min` : `${String(days)} d ${String(hours % 24)} h`
}

const reasonCodeLabels: Partial<Record<string, string>> = reasonCodes

function formatEvery(seconds: number) {
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const rest = seconds % 60
  return [hours ? `${String(hours)} h` : '', minutes ? `${String(minutes)} min` : '', rest ? `${String(rest)} s` : '']
    .filter(Boolean)
    .join(' ')
}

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
            change.mutate({ everySeconds: wanted, reasonCode, reason: reason.trim(), reference: reference.trim() })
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

function ReconcileSchedule() {
  const { editMembers } = useAccess()
  const schedule = useQuery({ queryKey: ['reconcile-schedule'], queryFn: findReconcileSchedule })
  const changes = useQuery({ queryKey: ['reconcile-schedule', 'changes'], queryFn: findReconcileScheduleChanges })
  return (
    <section aria-labelledby="reconcile-schedule">
      <h2 id="reconcile-schedule">Reconciliation of each merchant</h2>
      <p className="summary">
        payment-service checks the payments of each merchant against the ledger and the payouts on this schedule, and
        in every settlement run before it pays out. A mismatch holds the payouts of its merchant from the
        reconciliation that finds it. Every instance follows the stored schedule from its next check, and every change
        is recorded with its reason code, reason and reference.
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
      {schedule.data && editMembers ? (
        <ChangeSchedule key={schedule.data.everySeconds} everySeconds={schedule.data.everySeconds} />
      ) : null}
      <h3>Changes of the schedule</h3>
      <ErrorNotice error={changes.error} />
      {changes.data?.length === 0 ? <p className="empty">The schedule has not been changed.</p> : null}
      {changes.data && changes.data.length > 0 ? (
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
            {changes.data.map((change) => (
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
    </section>
  )
}

function payoutStatusOf(value: string | null): PayoutStatus {
  return payoutStatuses.find((status) => status === value) ?? 'UNCONFIRMED'
}

function Ask({ payout }: { payout: Payout }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('SYSTEM_FAULT')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const ask = useMutation({
    mutationFn: askBankAgain,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['payouts'] })
      void queryClient.invalidateQueries({ queryKey: ['unpaid-payments'] })
    },
  })
  return (
    <div className="stack">
      <label>
        Reason code for {payout.requestId}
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
        Reason for {payout.requestId}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for {payout.requestId}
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
          disabled={ask.isPending || reason.trim() === ''}
          onClick={() => {
            ask.mutate({ payoutId: payout.payoutId, reasonCode, reason: reason.trim(), reference: reference.trim() })
          }}
        >
          Ask the bank again
        </button>
      </div>
      {ask.data ? (
        <p className="notice notice-success" role="status">
          {answers[ask.data.payoutStatus] ?? ask.data.payoutStatus} The payment is {ask.data.paymentStatus}.
        </p>
      ) : null}
      <ErrorNotice error={ask.error} />
    </div>
  )
}

function UnpaidPayments() {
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
    <section aria-labelledby="unpaid-payments">
      <h2 id="unpaid-payments">Paid payments not paid out</h2>
      <p className="summary">
        Every paid payment that no settlement run has paid out to its merchant, with the reason it waits. A payment
        leaves this list once it is settled. The alert PaidPaymentNotPaidOut fires when one has waited an hour.
      </p>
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
                  </tr>
                </thead>
                <tbody>
                  {shown.map((payment) => (
                    <tr key={payment.paymentId}>
                      <td>#{payment.paymentId}</td>
                      <td>
                        <Link to={`/members/${encodeURIComponent(payment.franchiseId)}`}>{payment.franchiseId}</Link>
                      </td>
                      <td>{formatWon(payment.amount)}</td>
                      <td>{formatDateTime(payment.paidAt)}</td>
                      <td>{formatWaiting(payment.waitingSeconds)}</td>
                      <td>{reasons[payment.reason] ?? payment.reason}</td>
                      <td>
                        {payment.payoutId === null
                          ? 'None'
                          : `Payout ${String(payment.payoutId)}, ${payment.payoutStatus ?? ''}`}
                      </td>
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
    </section>
  )
}

function PayoutsOfStatus() {
  const { editMembers } = useAccess()
  const [params, setParams] = useSearchParams()
  const status = payoutStatusOf(params.get('status'))
  const payouts = useQuery({ queryKey: ['payouts', status], queryFn: () => findPayouts(status) })
  const rows = payouts.data ?? []
  const acts = editMembers && status === 'UNCONFIRMED'
  return (
    <section aria-labelledby="payouts-of-status">
      <h2 id="payouts-of-status">Payouts by status</h2>
      <p className="summary">
        The newest 200 payouts of a status. A payout is one transfer to the bank account of a merchant, under one
        request id. Asking the bank again sends the same request id, so the bank pays it at most once. Nothing is asked
        while the payouts are stopped or the merchant is switched off. Every ask is recorded with its reason code,
        reason and reference.
      </p>
      <div className="toolbar">
        <label>
          Payout status
          <select
            value={status}
            onChange={(event) => {
              const next = new URLSearchParams(params)
              next.set('status', event.target.value)
              setParams(next)
            }}
          >
            {payoutStatuses.map((each) => (
              <option key={each} value={each}>
                {statusLabels[each]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <ErrorNotice error={payouts.error} />
      {payouts.data?.length === 0 ? <p className="empty">No payout has this status.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payout</th>
              <th>Payment</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Account</th>
              <th>Requested</th>
              <th>Answered</th>
              <th>Payment status</th>
              {acts ? <th>Payout action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((payout) => (
              <tr key={payout.payoutId}>
                <td>{payout.requestId}</td>
                <td>
                  #{payout.paymentId}, attempt {payout.attempt}
                </td>
                <td>
                  <Link to={`/members/${encodeURIComponent(payout.merchantId)}`}>{payout.merchantId}</Link>
                </td>
                <td>{formatWon(payout.amount)}</td>
                <td>
                  {payout.bankName} {payout.bankAccountNumber}
                </td>
                <td>{formatDateTime(payout.requestedAt)}</td>
                <td>
                  {payout.answeredAt === null
                    ? `Not yet, ${formatWaiting(payout.waitingSeconds)}`
                    : formatDateTime(payout.answeredAt)}
                </td>
                <td>{payout.lastAttempt ? payout.paymentStatus : `${payout.paymentStatus}, a later attempt followed`}</td>
                {acts ? (
                  <td>{payout.lastAttempt && payout.paymentStatus === 'PAID' ? <Ask payout={payout} /> : null}</td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}

export function Payouts() {
  const queryClient = useQueryClient()
  return (
    <>
      <div className="heading-row">
        <h1>Payouts</h1>
        <button
          type="button"
          onClick={() => {
            void queryClient.invalidateQueries({ queryKey: ['unpaid-payments'] })
            void queryClient.invalidateQueries({ queryKey: ['payouts'] })
            void queryClient.invalidateQueries({ queryKey: ['reconcile-schedule'] })
          }}
        >
          Refresh
        </button>
      </div>
      <UnpaidPayments />
      <PayoutsOfStatus />
      <ReconcileSchedule />
    </>
  )
}
