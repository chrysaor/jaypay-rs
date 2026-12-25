import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import {
  acceptFinding,
  findFindingActions,
  findLedgerFindings,
  findLedgerPasses,
  withdrawAcceptance,
  type FindingAction,
  type LedgerFinding,
  type LedgerPass,
} from '../api/ledgerCheck'
import { useFindings, type LedgerCheck } from './ledgerCheck'
import { Findings } from './LedgerFindings'
import { useFindingDesk } from './useFindingDesk'

const kinds: Record<string, string> = {
  MISSING: 'The ledger lacks a record',
  UNEXPECTED: 'The ledger holds more than the top-up allows',
  MISMATCH: 'The two sides differ',
  LEDGER_RECORDS_DISAGREE: 'The records of the ledger disagree',
  WALLET_RECORDS_DISAGREE: 'The records of wallet-service disagree',
  NOT_COMPARED: 'Not compared',
  ENTRY_WITHOUT_A_TOP_UP: 'An entry without a top-up',
}

const check: LedgerCheck<LedgerFinding, FindingAction> = {
  key: 'top-up-ledger-check',
  service: 'wallet-service',
  kinds,
  subjectOf: (finding) => finding.requestId,
  nameOf: (finding) => <div>{finding.requestId}</div>,
  serviceSide: (shown) => shown.walletService,
  findActions: findFindingActions,
  accept: acceptFinding,
  withdraw: withdrawAcceptance,
}

const results: Record<string, string> = {
  PASS: 'No difference',
  MISMATCH: 'Differences found',
  INCOMPLETE: 'Did not look at everything',
}

const phases: Record<string, string> = {
  WALKING: 'walks the journal',
  COMPARING: 'compares the top-ups',
  LOOKING_AGAIN: 'looks again at what it could not compare',
}

function resultOf(pass: LedgerPass) {
  return pass.result === null ? `Running: ${wordsOf(phases, pass.phase)}` : wordsOf(results, pass.result)
}

function whyOf(pass: LedgerPass) {
  if (pass.result === null) {
    return pass.asksFailed === 0 ? [] : [`The ledger did not answer the last ${String(pass.asksFailed)} requests`]
  }
  if (pass.result !== 'INCOMPLETE') return []
  return [
    ...(pass.walkVerified ? [] : ['The walk of the journal did not reach its end']),
    ...(pass.notCompared > 0 ? [`${String(pass.notCompared)} top-ups could not be compared`] : []),
    ...(pass.ledgerWentBack ? ['The ledger answered from an earlier state than before'] : []),
  ]
}

function passesPage(before: number | null) {
  return {
    queryKey: [check.key, 'passes', before],
    queryFn: () => findLedgerPasses(before),
    placeholderData: keepPreviousData,
  }
}

function whatNoDifferenceMeans(newest: LedgerPass | undefined) {
  const nothingWaits = 'No difference waits for a person.'
  if (newest === undefined) return `${nothingWaits} No pass has ended yet, so nothing is known about the ledger.`
  const pass = `Pass ${String(newest.passId)}`
  switch (newest.result) {
    case 'PASS':
      return `${nothingWaits} ${pass}, which ended ${formatDateTime(newest.endedAt)}, looked at everything and found no difference.`
    case 'MISMATCH':
      return `${nothingWaits} ${pass}, the newest that ended, found differences. Each was accepted or mended since.`
    default:
      return `${nothingWaits} ${pass}, the newest that ended, did not look at everything, so this does not say that the two sides agree.`
  }
}

function Passes() {
  const trail = useTrail('passesTrail')
  const listed = useQuery(passesPage(trail.before))
  const passes = listed.data?.passes ?? []
  return (
    <section aria-label="Recent passes">
      <h2>Recent passes</h2>
      <ErrorNotice error={listed.error} />
      {listed.data && passes.length === 0 ? <p className="empty">No pass has run yet.</p> : null}
      {passes.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Pass</th>
                <th>Result</th>
                <th>Started</th>
                <th>Ended</th>
                <th>Findings</th>
                <th>Top-ups read</th>
                <th>Matched</th>
                <th>In progress</th>
                <th>Refused by the ledger</th>
                <th>Differing</th>
                <th>Not compared</th>
                <th>Entries walked</th>
                <th>Entries of top-ups</th>
              </tr>
            </thead>
            <tbody>
              {passes.map((pass) => (
                <tr key={pass.passId}>
                  <td>{pass.passId}</td>
                  <td>
                    <div>{resultOf(pass)}</div>
                    {whyOf(pass).map((why) => (
                      <div key={why}>{why}</div>
                    ))}
                  </td>
                  <td>{formatDateTime(pass.startedAt)}</td>
                  <td>
                    <div>{pass.endedAt === null ? 'Not yet' : formatDateTime(pass.endedAt)}</div>
                    {pass.endedAt === null ? <div>Last moved {formatDateTime(pass.movedAt)}</div> : null}
                  </td>
                  <td>{pass.findings ?? '-'}</td>
                  <td>{pass.topUpsRead}</td>
                  <td>{pass.matched}</td>
                  <td>{pass.inProgress}</td>
                  <td>{pass.refused}</td>
                  <td>{pass.differing}</td>
                  <td>{pass.notCompared}</td>
                  <td>{pass.entriesWalked}</td>
                  <td>{pass.entriesOfTopUps}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <CursorPager trail={trail} nextBefore={listed.data?.nextBefore} busy={listed.isFetching} label="Pages of the passes" />
    </section>
  )
}

export function TopUpLedgerCheck() {
  const newest = useQuery(passesPage(null))
  const open = useFindings(check.key, findLedgerFindings, 'open', 'openTrail')
  const accepted = useFindings(check.key, findLedgerFindings, 'accepted', 'acceptedTrail')
  const notCompared = useFindings(check.key, findLedgerFindings, 'not-compared', 'notComparedTrail')
  const newestEnded = newest.data?.passes.find((pass) => pass.result !== null)
  const { notices, history, act } = useFindingDesk(check, [...open.findings, ...accepted.findings])

  const whatEmptyMeans = () => {
    if (newest.data?.passes.length === 0) return 'No pass has run yet, so nothing is known about the ledger.'
    if (newest.data) return whatNoDifferenceMeans(newestEnded)
    return newest.error ? 'No difference waits for a person. The passes could not be read, so it is not known whether one looked.' : null
  }
  return (
    <>
      <h1>Top-up ledger check</h1>
      <p className="summary">
        Every hour a pass compares each top-up of wallet-service with what the ledger keeps of it, and each entry of a
        top-up in the journal with the top-ups. It stops and mends nothing. A difference stays until a later pass sees it
        mended, or until an operator accepts it as it is shown, with a reason and the evidence.
      </p>
      {notices}
      <Passes />
      <Findings
        check={check}
        title="Differences a person looks at"
        summary="What the alert counts. Mend what differs. Accept only what nothing can mend and whose cause is known: that moves no money and settles nothing."
        empty={whatEmptyMeans()}
        pagesOf="the differences"
        shown={open}
        newestEnded={newestEnded}
        history={history}
        act={act}
      />
      <Findings
        check={check}
        title="Accepted differences"
        summary="What a person accepted and still shows the same. Once a pass sees something else, the finding is back above and the alert counts it. Withdraw an acceptance made by mistake."
        empty="No accepted difference."
        pagesOf="the accepted differences"
        shown={accepted}
        newestEnded={newestEnded}
        history={history}
        act={act}
      />
      <Findings
        check={check}
        title="Top-ups not compared"
        summary="Top-ups that moved while a pass looked at them or that the ledger did not answer for. Nobody accepts them: the next pass looks again."
        empty="No top-up is left that a pass could not compare."
        pagesOf="the top-ups not compared"
        shown={notCompared}
        newestEnded={newestEnded}
      />
    </>
  )
}
