import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { Pager, PastLastPage } from '@jaypay/ui/Pager'
import { pageOf, rowsOfPage } from '@jaypay/ui/pages'
import { ledgerDomains, wordsOf } from '@jaypay/ui/words'
import { useQuery } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import {
  findByDomain,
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

function copiedAt(value: string | null) {
  return value === null ? 'Never' : formatDateTime(value)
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
            <td>{copiedAt(copy.copiedAt)}</td>
            <td>{formatWaiting(copy.ageSeconds)}</td>
            <td>{took(copy.tookMilliseconds)}</td>
            <td>{copy.failure ?? 'None'}</td>
          </tr>
        ))}
      </tbody>
    </table>
  )
}

const reports = {
  sales: {
    title: 'Sales, fees and payouts',
    about:
      'Per merchant and day: the payments that were paid, by the day of their request, and the payouts the bank paid, by the day of its answer.',
    merchant: true,
    domain: false,
  },
  'settlement-times': {
    title: 'Time from payment to settlement',
    about: 'Per day of settlement, over every merchant: how long the settled payments took from their approval.',
    merchant: false,
    domain: false,
  },
  payables: {
    title: 'Payables over time',
    about:
      'Per day: what the ledger says is owed to merchants at the end of the day, and how much the day changed it. With a merchant id, of that merchant.',
    merchant: true,
    domain: false,
  },
  'failed-payments': {
    title: 'Failed payments',
    about: 'Per merchant and day of request: how many payments failed, of how many, and their amount.',
    merchant: true,
    domain: false,
  },
  'by-domain': {
    title: 'Ledger by domain',
    about:
      'Per day and domain: how many entries the ledger recorded for top-ups, payments, refunds, payouts, remittances, withdrawals and adjustments, and the money they moved. Answers of the bank are the confirmations of money already moved, so they are not counted again in their domain.',
    merchant: false,
    domain: true,
  },
} as const

type ReportKey = keyof typeof reports

function reportOf(value: string | null): ReportKey {
  return value !== null && value in reports ? (value as ReportKey) : 'sales'
}

function Report<Row>({
  title,
  about,
  report,
  error,
  page,
  onOpen,
  children,
}: {
  title: string
  about: string
  report: (AsOf & { rows: Row[] }) | undefined
  error: Error | null
  page: number
  onOpen: (page: number) => void
  children: (rows: Row[]) => ReactNode
}) {
  const failing = report?.copies.filter((copy) => copy.failure !== null) ?? []
  const rows = report?.rows ?? []
  const shown = rowsOfPage(rows, page)
  return (
    <section aria-label={title}>
      <h2>{title}</h2>
      <p className="summary">{about}</p>
      <ErrorNotice error={error} />
      {report ? (
        <>
          <p className={report.state === 'CURRENT' ? 'notice notice-info' : 'notice notice-error'} role="status">
            As of {copiedAt(report.copiedAt)}, {formatWaiting(report.ageSeconds)} ago, read from the copies{' '}
            {report.copies.map((copy) => copy.copy).join(' and ')}.
            {report.state === 'CURRENT' ? '' : ' The copy is behind, so newer payments are missing.'}
            {failing.length > 0 ? ` The last copy of ${failing.map((copy) => copy.copy).join(' and ')} failed.` : ''}
            {report.truncated ? ' Only the newest 1000 rows are shown. Ask for fewer days.' : ''}
          </p>
          {rows.length === 0 ? <p className="empty">Nothing in these days.</p> : null}
          {rows.length > 0 && shown.length === 0 ? (
            <PastLastPage page={page} total={rows.length} onOpen={onOpen} />
          ) : null}
          {shown.length > 0 ? (
            <>
              <div className="table-scroll">{children(shown)}</div>
              <Pager page={page} total={rows.length} onOpen={onOpen} />
            </>
          ) : null}
        </>
      ) : null}
    </section>
  )
}

export function Reports() {
  const memberId = useMemberId()
  const [params, setParams] = useSearchParams()
  const chosen = reportOf(params.get('report'))
  const about = reports[chosen]
  const page = pageOf(params.get('page'))
  const days: Asked = {
    from: params.get('from') ?? '',
    to: params.get('to') ?? '',
    merchantId: params.get('merchant') ?? '',
    domain: params.get('domain') ?? '',
  }
  const keep = (changes: Record<string, string>) => {
    const next = new URLSearchParams(params)
    for (const [name, value] of Object.entries(changes)) {
      if (value === '') next.delete(name)
      else next.set(name, value)
    }
    return next
  }
  const open = (nextPage: number) => {
    setParams(keep({ page: nextPage > 1 ? String(nextPage) : '' }))
  }
  const copies = useQuery({
    queryKey: ['report-copies'],
    queryFn: findCopies,
    refetchInterval: 30_000,
  })
  const sales = useQuery({
    queryKey: ['report-sales', days],
    queryFn: () => findSales(days),
    enabled: chosen === 'sales',
  })
  const times = useQuery({
    queryKey: ['report-settlement-times', days.from, days.to],
    queryFn: () => findSettlementTimes(days),
    enabled: chosen === 'settlement-times',
  })
  const payables = useQuery({
    queryKey: ['report-payables', days],
    queryFn: () => findPayables(days),
    enabled: chosen === 'payables',
  })
  const failed = useQuery({
    queryKey: ['report-failed-payments', days],
    queryFn: () => findFailedPayments(days),
    enabled: chosen === 'failed-payments',
  })
  const byDomain = useQuery({
    queryKey: ['report-by-domain', days.from, days.to, days.domain],
    queryFn: () => findByDomain(days),
    enabled: chosen === 'by-domain',
  })
  const shared = { title: about.title, about: about.about, page, onOpen: open }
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
      <nav className="tabs" aria-label="Reports">
        {Object.entries(reports).map(([key, report]) => (
          <button
            key={key}
            type="button"
            aria-current={key === chosen ? 'page' : undefined}
            onClick={() => {
              setParams(keep({ report: key === 'sales' ? '' : key, page: '' }))
            }}
          >
            {report.title}
          </button>
        ))}
      </nav>
      <form
        className="toolbar"
        key={params.toString()}
        onSubmit={(event) => {
          const form = readForm(event)
          setParams(
            keep({
              from: form.text('from'),
              to: form.text('to'),
              ...(about.merchant ? { merchant: form.text('merchant') } : {}),
              ...(about.domain ? { domain: form.text('domain') } : {}),
              page: '',
            }),
          )
        }}
      >
        <label>
          From
          <input type="date" name="from" defaultValue={days.from} />
        </label>
        <label>
          To
          <input type="date" name="to" defaultValue={days.to} />
        </label>
        {about.merchant ? (
          <label>
            Merchant id
            <input name="merchant" inputMode="numeric" pattern="[0-9]*" defaultValue={days.merchantId} />
          </label>
        ) : null}
        {about.domain ? (
          <label>
            Domain
            <select name="domain" defaultValue={days.domain}>
              <option value="">Every domain</option>
              {Object.entries(ledgerDomains).map(([code, label]) => (
                <option key={code} value={code}>
                  {label}
                </option>
              ))}
            </select>
          </label>
        ) : null}
        <button type="submit">Show</button>
      </form>
      {chosen === 'sales' ? (
        <Report {...shared} report={sales.data} error={sales.error}>
          {(rows) => (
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
                {rows.map((row) => (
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
          )}
        </Report>
      ) : null}
      {chosen === 'settlement-times' ? (
        <Report {...shared} report={times.data} error={times.error}>
          {(rows) => (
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
                {rows.map((row) => (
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
          )}
        </Report>
      ) : null}
      {chosen === 'payables' ? (
        <Report {...shared} report={payables.data} error={payables.error}>
          {(rows) => (
            <table>
              <thead>
                <tr>
                  <th>Day</th>
                  <th>Change</th>
                  <th>Owed at the end of the day</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row) => (
                  <tr key={row.day}>
                    <td>{row.day}</td>
                    <td>{formatWon(row.change)}</td>
                    <td>{formatWon(row.balance)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </Report>
      ) : null}
      {chosen === 'failed-payments' ? (
        <Report {...shared} report={failed.data} error={failed.error}>
          {(rows) => (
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
                {rows.map((row) => (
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
          )}
        </Report>
      ) : null}
      {chosen === 'by-domain' ? (
        <Report {...shared} report={byDomain.data} error={byDomain.error}>
          {(rows) => (
            <table>
              <thead>
                <tr>
                  <th>Day</th>
                  <th>Domain</th>
                  <th>Entries</th>
                  <th>Money moved</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row) => (
                  <tr key={`${row.day} ${row.domain}`}>
                    <td>{row.day}</td>
                    <td>{wordsOf(ledgerDomains, row.domain)}</td>
                    <td>{row.entries}</td>
                    <td>{formatWon(row.amount)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </Report>
      ) : null}
    </>
  )
}
