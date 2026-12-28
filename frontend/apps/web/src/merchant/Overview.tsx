import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { timeZone } from '@jaypay/ui/timeZone'
import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { findMerchantOf, findReconciliation, findStatistics, findSummary, type Figures, type Unit } from '../api/merchant'
import { Business } from './Admission'
import { BarChart } from './Chart'
import { useMerchant } from './useMerchant'
import { averagePayoutTime, change, daysOf, lastDays, periodOf, previousPeriod, share } from './period'

const measures = [
  { key: 'sales', label: 'Sales', money: true },
  { key: 'count', label: 'Payments paid', money: false },
  { key: 'fees', label: 'Fees', money: true },
  { key: 'paidOut', label: 'Paid out', money: true },
] as const

type Measure = (typeof measures)[number]['key']

const summaryRows: { key: keyof Figures; label: string; money: boolean }[] = [
  { key: 'sales', label: 'Sales', money: true },
  { key: 'refunds', label: 'Refunds', money: true },
  { key: 'fees', label: 'Fees', money: true },
  { key: 'paidOut', label: 'Paid out', money: true },
  { key: 'notPaidOut', label: 'Not paid out yet', money: true },
  { key: 'receivable', label: 'Owed back to JayPay', money: true },
  { key: 'count', label: 'Payments paid', money: false },
]

const reconciliationText: Record<string, string> = {
  RECONCILED: 'Your payments, payouts and the ledger agree.',
  NOT_RECONCILED: 'Your payments, payouts and the ledger do not agree. JayPay holds your payouts until an operator settles it.',
  NOT_CHECKED: 'Not checked yet.',
}

function shown(value: number, money: boolean) {
  return money ? formatWon(value) : String(value)
}

const bucketDate = {
  DAY: { dateStyle: 'medium' },
  WEEK: { dateStyle: 'medium' },
  MONTH: { year: 'numeric', month: 'long' },
} as const

export function Overview() {
  const merchantId = useMerchant()
  const [range, setRange] = useState(lastDays(30))
  const [unit, setUnit] = useState<Unit>('DAY')
  const [measure, setMeasure] = useState<Measure>('sales')
  const period = periodOf(range.first, range.last)
  const before = previousPeriod(period)
  const zone = timeZone()
  const summary = useQuery({ queryKey: ['merchant-summary', merchantId, period], queryFn: () => findSummary(merchantId, period) })
  const earlier = useQuery({ queryKey: ['merchant-summary', merchantId, before], queryFn: () => findSummary(merchantId, before) })
  const statistics = useQuery({
    queryKey: ['merchant-statistics', merchantId, period, unit, zone],
    queryFn: () => findStatistics(merchantId, period, unit, zone),
  })
  const reconciliation = useQuery({ queryKey: ['merchant-reconciliation', merchantId], queryFn: () => findReconciliation(merchantId) })
  const merchant = useQuery({ queryKey: ['merchant', merchantId], queryFn: () => findMerchantOf(merchantId) })
  const chosen = measures.find((item) => item.key === measure) ?? measures[0]
  const buckets = statistics.data?.buckets ?? []
  const labelOf = (start: string) => new Intl.DateTimeFormat('en-US', { ...bucketDate[unit], timeZone: zone }).format(new Date(start))
  return (
    <>
      <Card title="Period">
        <form
          className="inline-form"
          onSubmit={(event) => {
            const form = readForm(event)
            setRange({ first: form.text('first'), last: form.text('last') })
          }}
        >
          <label>
            First day
            <input type="date" name="first" defaultValue={range.first} required />
          </label>
          <label>
            Last day
            <input type="date" name="last" defaultValue={range.last} required />
          </label>
          <button className="primary">Show</button>
        </form>
        <p className="muted">Days start at midnight in {zone}. The comparison is with the {String(daysOf(period))} days before.</p>
      </Card>
      <Card title="Summary">
        <ErrorNotice error={summary.error ?? earlier.error} />
        {summary.data ? (
          <table className="table">
            <thead>
              <tr>
                <th scope="col">Figure</th>
                <th scope="col">This period</th>
                <th scope="col">Period before</th>
                <th scope="col">Change</th>
              </tr>
            </thead>
            <tbody>
              {summaryRows.map((row) => (
                <tr key={row.key}>
                  <th scope="row">{row.label}</th>
                  <td>{shown(summary.data[row.key], row.money)}</td>
                  <td>{earlier.data ? shown(earlier.data[row.key], row.money) : '-'}</td>
                  <td>{earlier.data ? change(summary.data[row.key], earlier.data[row.key]) : '-'}</td>
                </tr>
              ))}
              <tr>
                <th scope="row">Failed payments</th>
                <td>{share(summary.data.failed, summary.data.payments)}</td>
                <td>{earlier.data ? share(earlier.data.failed, earlier.data.payments) : '-'}</td>
                <td />
              </tr>
              <tr>
                <th scope="row">Paid payments not paid out</th>
                <td>{share(summary.data.waitingForPayout, summary.data.count)}</td>
                <td>{earlier.data ? share(earlier.data.waitingForPayout, earlier.data.count) : '-'}</td>
                <td />
              </tr>
              <tr>
                <th scope="row">Average time from payment to payout</th>
                <td>{averagePayoutTime(summary.data)}</td>
                <td>{earlier.data ? averagePayoutTime(earlier.data) : '-'}</td>
                <td />
              </tr>
            </tbody>
          </table>
        ) : null}
      </Card>
      <Card title="Statistics">
        <div className="inline-form">
          <label>
            Unit
            <select value={unit} onChange={(event) => { setUnit(event.target.value as Unit); }}>
              <option value="DAY">Day</option>
              <option value="WEEK">Week</option>
              <option value="MONTH">Month</option>
            </select>
          </label>
          <label>
            Chart
            <select value={measure} onChange={(event) => { setMeasure(event.target.value as Measure); }}>
              {measures.map((item) => (
                <option key={item.key} value={item.key}>
                  {item.label}
                </option>
              ))}
            </select>
          </label>
        </div>
        <ErrorNotice error={statistics.error} />
        {statistics.data ? (
          <>
            <BarChart
              title={`${chosen.label} by ${unit.toLowerCase()}`}
              bars={buckets.map((bucket) => ({ label: labelOf(bucket.start), value: bucket[chosen.key] }))}
              format={(value) => shown(value, chosen.money)}
            />
            <table className="table" aria-label={`Statistics by ${unit.toLowerCase()}`}>
              <thead>
                <tr>
                  <th scope="col">{unit === 'MONTH' ? 'Month' : unit === 'WEEK' ? 'Week from' : 'Day'}</th>
                  <th scope="col">Sales</th>
                  <th scope="col">Payments paid</th>
                  <th scope="col">Fees</th>
                  <th scope="col">Paid out</th>
                  <th scope="col">Failed</th>
                  <th scope="col">Not paid out</th>
                </tr>
              </thead>
              <tbody>
                {buckets.map((bucket) => (
                  <tr key={bucket.start}>
                    <th scope="row">{labelOf(bucket.start)}</th>
                    <td>{formatWon(bucket.sales)}</td>
                    <td>{bucket.count}</td>
                    <td>{formatWon(bucket.fees)}</td>
                    <td>{formatWon(bucket.paidOut)}</td>
                    <td>{share(bucket.failed, bucket.payments)}</td>
                    <td>{share(bucket.waitingForPayout, bucket.count)}</td>
                  </tr>
                ))}
              </tbody>
              <tfoot>
                <tr>
                  <th scope="row">Total</th>
                  <td>{formatWon(statistics.data.total.sales)}</td>
                  <td>{statistics.data.total.count}</td>
                  <td>{formatWon(statistics.data.total.fees)}</td>
                  <td>{formatWon(statistics.data.total.paidOut)}</td>
                  <td>{share(statistics.data.total.failed, statistics.data.total.payments)}</td>
                  <td>{share(statistics.data.total.waitingForPayout, statistics.data.total.count)}</td>
                </tr>
              </tfoot>
            </table>
            {buckets.length === 0 ? <p className="muted">No payments in this period.</p> : null}
          </>
        ) : null}
      </Card>
      <Card title="Reconciliation">
        <ErrorNotice error={reconciliation.error} />
        {reconciliation.data ? (
          <>
            <p>{reconciliationText[reconciliation.data.status] ?? reconciliation.data.status}</p>
            <p className="muted">
              Last checked {formatDateTime(reconciliation.data.checkedAt)}
              {reconciliation.data.since ? `, apart since ${formatDateTime(reconciliation.data.since)}` : ''}
            </p>
          </>
        ) : null}
      </Card>
      {merchant.data ? <Business merchant={merchant.data} /> : null}
    </>
  )
}
