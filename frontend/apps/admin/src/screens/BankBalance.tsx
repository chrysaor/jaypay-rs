import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import {
  actOnBalanceDifference,
  findBalanceComparisons,
  findBalanceDifferenceChanges,
  findBalanceDifferences,
  type BalanceComparison,
} from '../api/bankBalance'
import { useAccess } from '../permissions'
import { Checkpoint } from './Checkpoint'
import { DifferenceAct, DifferenceHistory } from './DifferenceActions'
import { differenceStates } from './differenceStates'

const outcomes: Record<string, string> = {
  STATEMENT_NOT_RECONCILED: 'Statement not reconciled yet',
  BANKING_DID_NOT_ANSWER: 'banking-service did not answer',
  LEDGER_NOT_READ: 'The ledger was not read in time',
  AGREES: 'Agrees',
  EXPLAINED: 'Explained by work in flight',
  DIFFERENCE_FOUND: 'Difference found',
}

const parts: [keyof BalanceComparison, string][] = [
  ['openingBalances', 'Opening balances'],
  ['statementDifferences', 'Statement differences'],
  ['bookedAfterTheCutOff', 'Booked after the cut-off'],
  ['payoutsInFlight', 'Payouts in flight'],
  ['remittancesInFlight', 'Remittances in flight'],
  ['topUpsInFlight', 'Top-ups in flight'],
  ['unexplained', 'Unexplained'],
]

function balance(value: number | null) {
  return value === null ? '-' : formatWon(value)
}

function explanation(comparison: BalanceComparison) {
  const named = parts.flatMap(([key, label]) => {
    const value = comparison[key]
    return typeof value === 'number' && value !== 0 ? [`${label} ${formatWon(value)}`] : []
  })
  return named.length === 0 ? ['-'] : named
}

export function BankBalance({ onDone }: { onDone: (message: string) => void }) {
  const { editMembers } = useAccess()
  const [shown, setShown] = useState<number | null>(null)
  const comparedTrail = useTrail('comparedTrail')
  const comparisons = useQuery({
    queryKey: [...['bank-statement', 'balance', 'comparisons'], comparedTrail.before],
    queryFn: () => findBalanceComparisons(comparedTrail.before),
    placeholderData: keepPreviousData,
  })
  const balanceTrail = useTrail('balanceTrail')
  const differences = useQuery({
    queryKey: [...['bank-statement', 'balance', 'differences'], balanceTrail.before],
    queryFn: () => findBalanceDifferences(balanceTrail.before),
    placeholderData: keepPreviousData,
  })
  const days = comparisons.data?.comparisons ?? []
  const open = differences.data?.differences ?? []
  return (
    <>
      <h2>Balance of the bank</h2>
      <p className="summary">
        Once banking-service has reconciled a day, money-service compares the BANK account of the ledger at the end of
        that day with the closing balance of the statement. Work in flight at the cut-off explains a gap under its own
        name. What nothing explains stays a difference until a later day agrees or a person resolves it with evidence.
        No entry is booked by itself.
      </p>
      <h3>Unresolved balance differences</h3>
      <ErrorNotice error={differences.error} />
      {differences.data && open.length === 0 ? <p className="empty">{balanceTrail.before === null ? 'The ledger and the balance of the bank agree.' : 'No unresolved balance difference is left on this page. Newer pages may still hold some.'}</p> : null}
      {open.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Unexplained</th>
              <th>State</th>
              <th>History</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {open.map((difference) => (
              <tr key={difference.differenceId}>
                <td>{difference.day}</td>
                <td>{formatWon(difference.amount)}</td>
                <td>{differenceStates[difference.state] ?? difference.state}</td>
                <td>
                  {shown === difference.differenceId ? (
                    <DifferenceHistory
                      queryKey={['bank-statement', 'balance', 'changes', difference.differenceId]}
                      load={() => findBalanceDifferenceChanges(difference.differenceId)}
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
                      subject={`balance difference ${String(difference.differenceId)}`}
                      actOn={actOnBalanceDifference}
                      done={(changed) =>
                        `The balance difference of ${changed.day} is ${(differenceStates[changed.state] ?? changed.state).toLowerCase()}.`
                      }
                      onDone={onDone}
                    />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={balanceTrail} nextBefore={differences.data?.nextBefore} busy={differences.isFetching} label="Pages of the unresolved balance differences" />
      <h3>Compared days</h3>
      <ErrorNotice error={comparisons.error} />
      {comparisons.data && days.length === 0 ? <p className="empty">No day has been compared yet.</p> : null}
      {days.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Day</th>
              <th>Outcome</th>
              <th>Ledger</th>
              <th>Bank</th>
              <th>Explained by</th>
              <th>Attempts</th>
              <th>Compared at</th>
            </tr>
          </thead>
          <tbody>
            {days.map((comparison) => (
              <tr key={comparison.comparisonId}>
                <td>{comparison.day}</td>
                <td>{outcomes[comparison.outcome] ?? comparison.outcome}</td>
                <td>{balance(comparison.ledgerBalance)}</td>
                <td>{balance(comparison.bankBalance)}</td>
                <td>
                  {explanation(comparison).map((line) => (
                    <div key={line}>{line}</div>
                  ))}
                </td>
                <td>{comparison.attempts}</td>
                <td>{comparison.comparedAt === null ? 'Not yet' : formatDateTime(comparison.comparedAt)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={comparedTrail} nextBefore={comparisons.data?.nextBefore} busy={comparisons.isFetching} label="Pages of the compared days" />
      <Checkpoint onDone={onDone} />
    </>
  )
}
