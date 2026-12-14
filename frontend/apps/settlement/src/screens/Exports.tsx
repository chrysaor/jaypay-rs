import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { exportPaths, findExports } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { roleLabels, settlementRoles, type SettlementRole } from '../roles'

const outcomes: Partial<Record<string, string>> = {
  EXPORTED: 'Exported',
  TOO_MANY_ROWS: 'Refused, too many rows',
}

const memberIds: Partial<Record<string, string>> = {
  WHOLE: 'Whole',
  MASKED: 'Masked',
}

function roleLabel(role: string) {
  return settlementRoles.includes(role as SettlementRole) ? roleLabels[role as SettlementRole] : role
}

export function Exports() {
  const trail = useTrail()
  const exports = useQuery({
    queryKey: ['exports', trail.before],
    queryFn: () => findExports(trail.before),
    placeholderData: keepPreviousData,
  })
  const rows = exports.data?.exports ?? []
  return (
    <>
      <h1>Export record</h1>
      <p className="summary">
        The exports of the settlement site, newest first and fifty a page, and the ones refused for holding too many rows. Each row says who
        exported which list with which filter, with how many rows, and whether the member ids left whole or masked. A
        row is written before the file is sent and is never changed or deleted.
      </p>
      <ExportMenu what="the export record" path={exportPaths.exports} />
      <ErrorNotice error={exports.error} />
      {exports.data?.exports.length === 0 ? <p className="empty">Nothing was exported yet.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Exported at</th>
              <th>Staff</th>
              <th>Role and groups</th>
              <th>List</th>
              <th>Filter</th>
              <th>Rows</th>
              <th>Member ids</th>
              <th>Outcome</th>
              <th>File</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.exportId}>
                <td>{formatDateTime(row.exportedAt)}</td>
                <td>{row.staff}</td>
                <td>
                  {roleLabel(row.role)}, {row.groups}
                </td>
                <td>
                  {row.list} of {row.view}
                </td>
                <td>{row.filter === '' ? 'None' : row.filter}</td>
                <td>{row.rows.toLocaleString('en-US')}</td>
                <td>{memberIds[row.memberIds] ?? row.memberIds}</td>
                <td>{outcomes[row.outcome] ?? row.outcome}</td>
                <td>
                  {row.fileName ?? '-'} ({row.format})
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={exports.data?.nextBefore} busy={exports.isFetching} />
    </>
  )
}
