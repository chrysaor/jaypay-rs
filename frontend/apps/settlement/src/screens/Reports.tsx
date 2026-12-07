import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { useState, type ReactNode } from 'react'
import {
  findCopies,
  findFailedPayments,
  findPayables,
  findSales,
  findSettlementTimes,
  type AsOf,
  type Asked,
  type Copy,
} from '../api/report'
import { formatWaiting } from '../format'
import { useMemberId } from '../permissions'

const stateLabels: Partial<Record<string, string>> = {
  CURRENT: 'Current',
  BEHIND: 'Behind',
  NEVER_COPIED: 'Never copied',
}

function utc(value: string | null) {
  return value === null ? 'Never' : `${value.slice(0, 19).replace('T', ' ')} UTC`
}

function took(milliseconds: number | null) {
  return milliseconds === null ? 'Unknown' : `${String(milliseconds / 1000)} s`
}

function CopyRows({ copies }: { copies: Copy[] }) {
  return (
    <table>
      <thead>
        <tr>
          <th>Copy</th>
          <th>State</th>
          <th>Copied at</th>
          <th>Age</th>
          <th>Last copy took</th>
          <th>Last failure</th>
        </tr>
      </thead>
      <tbody>
        {copies.map((copy) => (
          <tr key={copy.copy}>
            <td>{copy.copy}</td>
            <td>{stateLabels[copy.state] ?? copy.state}</td>
            <td>{utc(copy.copiedAt)}</td>
            <td>{formatWaiting(copy.ageSeconds)}</td>
            <td>{took(copy.tookMilliseconds)}</td>
            <td>{copy.failure ?? 'None'}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}

function Report({
  title,
  about,
  report,
  error,
  children,
}: {
  title: string
  about: string
  report: (AsOf & { rows: unknown[] }) | undefined
  error: Error | null
  children: ReactNode
}) {
  const failing = report?.copies.filter((copy) => copy.failure !== null) ?? []
  return (
    <section aria-label={title}>
      <h2>{title}</h2>
      <p className="summary">{about}</p>
      <ErrorNotice error={error} />
      {report ? (
        <>
          <p className={report.state === 'CURRENT' ? 'notice notice-info' : 'notice notice-error'} role="status">
            As of {utc(report.copiedAt)}, {formatWaiting(report.ageSeconds)} ago, read from the copies{' '}
            {report.copies.map((copy) => copy.copy).join(' and ')}.
            {report.state === 'CURRENT' ? '' : ' The copy is behind, so newer payments are missing.'}
            {failing.length > 0 ? ` The last copy of ${failing.map((copy) => copy.copy).join(' and ')} failed.` : ''}
            {report.truncated ? ' Only the newest 1000 rows are shown. Ask for fewer days.' : ''}
          </p>
          {report.rows.length === 0 ? <p className="empty">Nothing in these days.</p> : children}
        </>
      ) : null}
    </section>
  )
}

export function Reports() {
  const memberId = useMemberId()
  const [form, setForm] = useState<Asked>({ from: '', to: '', merchantId: '' })
  const [days, setDays] = useState<Asked>(form)
  const copies = useQuery({
    queryKey: ['report-copies'],
    queryFn: findCopies,
    refetchInterval: 30_000,
  })
  const sales = useQuery({
    queryKey: ['report-sales', days],
    queryFn: () => findSales(days),
  })
  const times = useQuery({
    queryKey: ['report-settlement-times', days],
    queryFn: () => findSettlementTimes(days),
  })
  const payables = useQuery({
    queryKey: ['report-payables', days],
    queryFn: () => findPayables(days),
  })
  const failed = useQuery({
    queryKey: ['report-failed-payments', days],
    queryFn: () => findFailedPayments(days),
  })
  return (
    <>
      <h1>Reports</h1>
      <p className="summary">
        Numbers for reading, not for deciding a payout. ClickHouse copies the payments, the payouts and the ledger from
        PostgreSQL every minute and these reports read the copies, so each one says as of when it is. PostgreSQL holds
        the truth: the other pages of this site read it directly. Days are days in UTC.
      </p>
      <section aria-label="Copies">
        <h2>Copies</h2>
        <ErrorNotice error={copies.error} />
        {copies.data ? (
          <>
            <p className="summary">
              ClickHouse copies each table every {formatWaiting(copies.data.copiedEverySeconds)}. A copy older than{' '}
              {formatWaiting(copies.data.behindAfterSeconds)} is behind. Each copy reads its whole table, so a copy that
              takes a large part of the minute has outgrown this way of copying.
            </p>
            <CopyRows copies={copies.data.copies} />
          </>
        ) : null}
      </section>
      <form
        className="stack"
        onSubmit={(event) => {
          event.preventDefault()
          setDays(form)
        }}
      >
        <label>
          From
          <input
            type="date"
            value={form.from}
            onChange={(event) => {
              setForm({ ...form, from: event.target.value })
            }}
          />
        </label>
        <label>
          To
          <input
            type="date"
            value={form.to}
            onChange={(event) => {
              setForm({ ...form, to: event.target.value })
            }}
          />
        </label>
        <label>
          Merchant id
          <input
            inputMode="numeric"
            pattern="[0-9]*"
            value={form.merchantId}
            onChange={(event) => {
              setForm({ ...form, merchantId: event.target.value })
            }}
          />
        </label>
        <button type="submit">Show</button>
      </form>
      <Report
        title="Sales, fees and payouts"
        about="Per merchant and day: the payments that were paid, by the day of their request, and the payouts the bank paid, by the day of its answer."
        report={sales.data}
        error={sales.error}
      >
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Merchant</th>
              <th>Payments</th>
              <th>Sales</th>
              <th>Fees</th>
              <th>Refunded</th>
              <th>Fees given back</th>
              <th>Payouts</th>
              <th>Paid out</th>
            </tr>
          </thead>
          <tbody>
            {sales.data?.rows.map((row) => (
              <tr key={`${row.day} ${row.merchantId}`}>
                <td>{row.day}</td>
                <td>{memberId(row.merchantId)}</td>
                <td>{row.payments}</td>
                <td>{formatWon(row.sales)}</td>
                <td>{formatWon(row.fees)}</td>
                <td>{formatWon(row.refunded)}</td>
                <td>{formatWon(row.feesGivenBack)}</td>
                <td>{row.payouts}</td>
                <td>{formatWon(row.paidOut)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Report>
      <Report
        title="Time from payment to settlement"
        about="Per day of settlement, over every merchant: how long the settled payments took from their approval."
        report={times.data}
        error={times.error}
      >
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Settled payments</th>
              <th>Median</th>
              <th>95th percentile</th>
              <th>Longest</th>
            </tr>
          </thead>
          <tbody>
            {times.data?.rows.map((row) => (
              <tr key={row.day}>
                <td>{row.day}</td>
                <td>{row.payments}</td>
                <td>{formatWaiting(Math.round(row.medianSeconds))}</td>
                <td>{formatWaiting(Math.round(row.p95Seconds))}</td>
                <td>{formatWaiting(row.longestSeconds)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Report>
      <Report
        title="Payables over time"
        about="Per day: what the ledger says is owed to merchants at the end of the day, and how much the day changed it. With a merchant id, of that merchant."
        report={payables.data}
        error={payables.error}
      >
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Change</th>
              <th>Owed at the end of the day</th>
            </tr>
          </thead>
          <tbody>
            {payables.data?.rows.map((row) => (
              <tr key={row.day}>
                <td>{row.day}</td>
                <td>{formatWon(row.change)}</td>
                <td>{formatWon(row.balance)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Report>
      <Report
        title="Failed payments"
        about="Per merchant and day of request: how many payments failed, of how many, and their amount."
        report={failed.data}
        error={failed.error}
      >
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Merchant</th>
              <th>Failed</th>
              <th>Of payments</th>
              <th>Failed amount</th>
            </tr>
          </thead>
          <tbody>
            {failed.data?.rows.map((row) => (
              <tr key={`${row.day} ${row.merchantId}`}>
                <td>{row.day}</td>
                <td>{memberId(row.merchantId)}</td>
                <td>{row.failed}</td>
                <td>{row.payments}</td>
                <td>{formatWon(row.failedAmount)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Report>
    </>
  )
}
