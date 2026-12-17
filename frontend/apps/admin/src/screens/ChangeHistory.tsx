import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import type { ReactNode } from 'react'

export type ChangeRow = {
  changeId: number
  changedAt: string
  what: string
  from: string
  to: string
  reasonCode: string | null
  reason: string | null
  reference: string | null
  changedBy: string
  staff: string | null
  service?: string | null
}

function changedBy(row: ChangeRow) {
  if (row.staff) return row.staff
  if (row.changedBy === 'SYSTEM' && row.service) return `System (${row.service})`
  return row.changedBy
}

type Props = { title: string; what: string; rows: ChangeRow[] | undefined; error: Error | null; pager?: ReactNode }

export function ChangeHistory({ title, what, rows, error, pager }: Props) {
  return (
    <>
      <h3>{title}</h3>
      <ErrorNotice error={error} />
      {rows && rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Changed</th>
              <th>{what}</th>
              <th>From</th>
              <th>To</th>
              <th>Reason</th>
              <th>By</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.changeId}>
                <td>{formatDateTime(row.changedAt)}</td>
                <td>{row.what}</td>
                <td>{row.from}</td>
                <td>{row.to}</td>
                <td>
                  {row.reasonCode ? `${row.reasonCode}: ${row.reason ?? ''}` : '-'}
                  {row.reference ? ` (${row.reference})` : ''}
                </td>
                <td>{changedBy(row)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      {rows?.length === 0 ? <p className="muted">No change recorded yet.</p> : null}
      {pager}
    </>
  )
}
