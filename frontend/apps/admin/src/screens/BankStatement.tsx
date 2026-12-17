import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { transferStatuses, wordsOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { actOnDifference, findDifferenceChanges, findStatementDifferences, findStatementRuns, type StatementDifference, type StatementRun } from '../api/bankStatement'
import { useAccess } from '../permissions'
import { BankBalance } from './BankBalance'
import { DifferenceAct, DifferenceHistory } from './DifferenceActions'
import { differenceStates } from './differenceStates'
import { StatementRevisions } from './StatementRevisions'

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
  return `${amount(difference.ourAmount)}, ${wordsOf(transferStatuses, difference.ourStatus)}`
}

function foundIn(difference: StatementDifference) {
  const revision = `Revision ${String(difference.revision)}`
  return difference.followsDifferenceId === null ? revision : `${revision}, after difference ${String(difference.followsDifferenceId)}`
}

function revisionOf(run: StatementRun) {
  if (run.revision === null) return 'None'
  if (run.rechecks === 0) return String(run.revision)
  const times = run.rechecks === 1 ? '1 time' : `${String(run.rechecks)} times`
  return `${String(run.revision)}, checked again ${times}`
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
  const [revisionsOf, setRevisionsOf] = useState<string | null>(null)
  const differencesTrail = useTrail('differencesTrail')
  const differences = useQuery({
    queryKey: [...['bank-statement', 'differences'], differencesTrail.before],
    queryFn: () => findStatementDifferences(differencesTrail.before),
    placeholderData: keepPreviousData,
  })
  const daysTrail = useTrail('daysTrail')
  const runs = useQuery({
    queryKey: [...['bank-statement', 'runs'], daysTrail.before],
    queryFn: () => findStatementRuns(daysTrail.before),
    placeholderData: keepPreviousData,
  })
  const open = differences.data?.differences ?? []
  const days = runs.data?.runs ?? []
  return (
    <>
      <h1>Bank statement</h1>
      <p className="summary">
        Once a day banking-service reads the statement of the company account at the bank for the day before and
        matches each line with the transfer of the same request id. A transfer the bank booked after midnight is
        matched on the next day. Nothing is corrected by itself: a difference stays until a later statement answers it
        or a person resolves it with a reason and the evidence, and every change of it is kept. A reconciled day is asked
        for again once a day for a few days: when the bank corrects its statement, the correction is kept as a new
        revision beside the old one and the day is reconciled again with it.
      </p>
      {done === '' ? null : (
        <p className="notice notice-success" role="status">
          {done}
        </p>
      )}
      <h2>Unresolved differences</h2>
      <ErrorNotice error={differences.error} />
      {differences.data && open.length === 0 ? <p className="empty">{differencesTrail.before === null ? 'The statements and the transfers agree.' : 'No unresolved difference is left on this page. Newer pages may still hold some.'}</p> : null}
      {open.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Transfer</th>
              <th>Kind</th>
              <th>Found on</th>
              <th>Statement</th>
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
                <td>{foundIn(difference)}</td>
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
      <CursorPager trail={differencesTrail} nextBefore={differences.data?.nextBefore} busy={differences.isFetching} label="Pages of the unresolved differences" />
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
              <th>Revision</th>
              <th>Revisions</th>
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
                <td>{revisionOf(run)}</td>
                <td>
                  {run.revision === null ? null : (
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => {
                        setRevisionsOf(run.day)
                      }}
                    >
                      Show revisions
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={daysTrail} nextBefore={runs.data?.nextBefore} busy={runs.isFetching} label="Pages of the days" />
      {revisionsOf === null ? null : (
        <>
          <h2>Revisions of {revisionsOf}</h2>
          <StatementRevisions day={revisionsOf} />
        </>
      )}
      <BankBalance onDone={setDone} />
    </>
  )
}
