import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { actOnDifference, findDifferenceChanges, findStatementDifferences, findStatementRuns, type StatementDifference } from '../api/bankStatement'
import { useAccess } from '../permissions'
import { BankBalance } from './BankBalance'
import { DifferenceAct, DifferenceHistory, differenceStates } from './DifferenceActions'

const kinds: Record<string, string> = {
  ONLY_AT_THE_BANK: 'Only at the bank',
  ONLY_IN_OUR_RECORDS: 'Only in our records',
  AMOUNT_DIFFERS: 'Amount differs',
  BOOKED_TWICE_AT_THE_BANK: 'Booked twice at the bank',
}

const outcomes: Record<string, string> = {
  STATEMENT_NOT_ISSUED: 'Statement not issued yet',
  BANK_DID_NOT_ANSWER: 'Bank did not answer',
  STATEMENT_DOES_NOT_ADD_UP: 'Statement does not add up',
  MATCHED: 'Matched',
  DIFFERENCES_FOUND: 'Differences found',
}

const states = differenceStates

function amount(value: number | null) {
  return value === null ? 'None' : formatWon(value)
}

function ours(difference: StatementDifference) {
  if (difference.ourStatus === null) return 'No transfer'
  return `${amount(difference.ourAmount)}, ${difference.ourStatus}`
}

function bank(difference: StatementDifference) {
  if (difference.bankLines === 0) return 'No line'
  const lines = difference.bankLines === 1 ? '1 line' : `${String(difference.bankLines)} lines`
  return `${amount(difference.bankAmount)}, ${lines}`
}

export function BankStatement() {
  const { editMembers } = useAccess()
  const [done, setDone] = useState('')
  const [shown, setShown] = useState<number | null>(null)
  const differences = useQuery({ queryKey: ['bank-statement', 'differences'], queryFn: findStatementDifferences })
  const runs = useQuery({ queryKey: ['bank-statement', 'runs'], queryFn: findStatementRuns })
  const open = differences.data?.differences ?? []
  const days = runs.data?.runs ?? []
  return (
    <>
      <h1>Bank statement</h1>
      <p className="summary">
        Once a day banking-service reads the statement of the company account at the bank for the day before and
        matches each line with the transfer of the same request id. A transfer the bank booked after midnight is
        matched on the next day. Nothing is corrected by itself: a difference stays until a later statement answers it
        or a person resolves it with a reason and the evidence, and every change of it is kept.
      </p>
      {done === '' ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      <h2>Unresolved differences</h2>
      <ErrorNotice error={differences.error} />
      {differences.data && open.length === 0 ? <p className="empty">The statements and the transfers agree.</p> : null}
      {open.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Transfer</th>
              <th>Kind</th>
              <th>Found on</th>
              <th>Our record</th>
              <th>The bank</th>
              <th>State</th>
              <th>History</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {open.map((difference) => (
              <tr key={difference.differenceId}>
                <td>{difference.requestId}</td>
                <td>{kinds[difference.kind] ?? difference.kind}</td>
                <td>{difference.day}</td>
                <td>{ours(difference)}</td>
                <td>{bank(difference)}</td>
                <td>{states[difference.state] ?? difference.state}</td>
                <td>
                  {shown === difference.differenceId ? (
                    <DifferenceHistory
                      queryKey={['bank-statement', 'changes', difference.differenceId]}
                      load={() => findDifferenceChanges(difference.differenceId)}
                    />
                  ) : (
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => {
                        setShown(difference.differenceId)
                      }}
                    >
                      Show history
                    </button>
                  )}
                </td>
                {editMembers ? (
                  <td>
                    <DifferenceAct
                      differenceId={difference.differenceId}
                      state={difference.state}
                      subject={`difference ${String(difference.differenceId)}`}
                      actOn={actOnDifference}
                      done={(changed) => `The difference of ${changed.requestId} is ${(states[changed.state] ?? changed.state).toLowerCase()}.`}
                      onDone={setDone}
                    />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <h2>Days</h2>
      <ErrorNotice error={runs.error} />
      {runs.data && days.length === 0 ? <p className="empty">No day has been reconciled yet.</p> : null}
      {days.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Outcome</th>
              <th>Matched</th>
              <th>Differences</th>
              <th>Attempts</th>
              <th>Reconciled at</th>
            </tr>
          </thead>
          <tbody>
            {days.map((run) => (
              <tr key={run.runId}>
                <td>{run.day}</td>
                <td>{outcomes[run.outcome] ?? run.outcome}</td>
                <td>{run.matched}</td>
                <td>{run.differences}</td>
                <td>{run.attempts}</td>
                <td>{run.reconciledAt === null ? 'Not yet' : formatDateTime(run.reconciledAt)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <BankBalance onDone={setDone} />
    </>
  )
}
