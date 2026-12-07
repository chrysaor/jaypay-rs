import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { findStatementRevisions, type StatementRevision } from '../api/bankStatement'

function changesOf(revision: StatementRevision) {
  const changes = revision.changes
  if (changes === null) return ['First revision']
  const said: string[] = []
  if (changes.openingBalance !== null) {
    said.push(`Opening balance ${formatWon(changes.openingBalance.before)} to ${formatWon(changes.openingBalance.after)}`)
  }
  if (changes.closingBalance !== null) {
    said.push(`Closing balance ${formatWon(changes.closingBalance.before)} to ${formatWon(changes.closingBalance.after)}`)
  }
  for (const line of changes.linesAdded) said.push(`Added ${line.requestId} ${formatWon(line.amount)}`)
  for (const line of changes.linesRemoved) said.push(`Removed ${line.requestId} ${formatWon(line.amount)}`)
  for (const line of changes.amountsChanged) said.push(`${line.requestId} ${formatWon(line.before)} to ${formatWon(line.after)}`)
  return said.length === 0 ? ['Nothing changed'] : said
}

export function StatementRevisions({ day }: { day: string }) {
  const revisions = useQuery({ queryKey: ['bank-statement', 'revisions', day], queryFn: () => findStatementRevisions(day) })
  const kept = revisions.data?.revisions ?? []
  return (
    <>
      <ErrorNotice error={revisions.error} />
      {kept.length > 0 ? (
        <table aria-label={`Revisions of ${day}`}>
          <thead>
            <tr>
              <th>Revision</th>
              <th>Received at</th>
              <th>State</th>
              <th>Closing balance</th>
              <th>Lines</th>
              <th>Changed from the revision before</th>
            </tr>
          </thead>
          <tbody>
            {kept.map((revision) => (
              <tr key={revision.revision}>
                <td>{revision.revision}</td>
                <td>{formatDateTime(revision.receivedAt)}</td>
                <td>{revision.inForce ? 'In force' : 'Replaced'}</td>
                <td>{formatWon(revision.closingBalance)}</td>
                <td>{revision.lines.length}</td>
                <td>
                  <ul>
                    {changesOf(revision).map((change) => (
                      <li key={change}>{change}</li>
                    ))}
                  </ul>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </>
  )
}
