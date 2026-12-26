import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { Link } from 'react-router'
import {
  acceptRemittanceFinding,
  findRemittanceFindingActions,
  findRemittanceLedgerFindings,
  findRemittanceLedgerPasses,
  withdrawRemittanceAcceptance,
  type RemittanceFindingAction,
  type RemittanceLedgerFinding,
  type RemittanceLedgerLap,
  type RemittanceLedgerPass,
  type RemittancesWaiting,
} from '../api/remittanceLedgerCheck'
import { useFindings, type LedgerCheck } from './ledgerCheck'
import { Findings } from './LedgerFindings'
import { useFindingDesk } from './useFindingDesk'

const kinds: Record<string, string> = {
  MISSING: 'The ledger lacks a record',
  UNEXPECTED: 'The ledger holds more than the remittance allows',
  MISMATCH: 'The two sides differ',
  ENTRY_WITHOUT_A_REMITTANCE: 'An entry without a remittance',
  NOT_COMPARED: 'Not compared',
}

const check: LedgerCheck<RemittanceLedgerFinding, RemittanceFindingAction> = {
  key: 'remittance-ledger-check',
  service: 'remittance-service',
  kinds,
  subjectOf: (finding) => finding.namedId,
  nameOf: (finding) => <div>{finding.namedId}</div>,
  serviceSide: (shown) => shown.remittanceService,
  findActions: findRemittanceFindingActions,
  accept: acceptRemittanceFinding,
  withdraw: withdrawRemittanceAcceptance,
}

const results: Record<string, string> = {
  PASS: 'No difference',
  MISMATCH: 'Differences found',
  INCOMPLETE: 'Did not look at everything',
}

const phases: Record<string, string> = {
  WALKING: 'walks the new entries of the journal',
  COMPARING: 'compares the remittances',
  LOOKING_AGAIN: 'looks again at what it could not compare',
}

function resultOf(pass: RemittanceLedgerPass) {
  if (pass.result !== null) return wordsOf(results, pass.result)
  return `Running: ${pass.lap === null ? wordsOf(phases, pass.phase) : 'reads the old remittances again'}`
}

function whyOf(pass: RemittanceLedgerPass) {
  if (pass.result === null) {
    return pass.asksFailed === 0 ? [] : [`The ledger did not answer the last ${String(pass.asksFailed)} requests`]
  }
  if (pass.result !== 'INCOMPLETE') return []
  return [
    ...(pass.stopped ? ['A pause of the check stopped the pass before its end. Scheduled jobs says who paused it and why'] : []),
    ...(pass.walked ? [] : ['The walk of the journal did not reach its end']),
    ...(pass.entriesNotAsked > 0 ? [`The ledger did not answer about ${String(pass.entriesNotAsked)} entries without a remittance`] : []),
    ...(pass.notCompared > 0 ? [`${String(pass.notCompared)} remittances could not be compared`] : []),
    ...(pass.ledgerWentBack ? ['The ledger answered from an earlier state than before'] : []),
  ]
}

function passesPage(before: number | null) {
  return {
    queryKey: [check.key, 'passes', before],
    queryFn: () => findRemittanceLedgerPasses(before),
    placeholderData: keepPreviousData,
  }
}

function whatNoDifferenceMeans(newest: RemittanceLedgerPass | undefined) {
  const nothingWaits = 'No difference waits for a person.'
  if (newest === undefined) return `${nothingWaits} No pass has ended yet, so nothing is known about the ledger.`
  const pass = `Pass ${String(newest.passId)}`
  switch (newest.result) {
    case 'PASS':
      return `${nothingWaits} ${pass}, which ended ${formatDateTime(newest.endedAt)}, looked at what was new or listed and found no difference.`
    case 'MISMATCH':
      return `${nothingWaits} ${pass}, the newest that ended, found differences. Each was accepted or mended since.`
    default:
      return `${nothingWaits} ${pass}, the newest that ended, did not look at everything, so this does not say that the two sides agree.`
  }
}

function Waiting({ listed }: { listed: RemittancesWaiting | undefined }) {
  const said = () => {
    if (listed === undefined) return null
    if (listed.remittances === 0) return 'No remittance waits to be compared.'
    const since = formatDateTime(listed.oldestListedAt)
    return listed.remittances === 1
      ? `1 remittance waits to be compared, listed ${since}.`
      : `${String(listed.remittances)} remittances wait to be compared, the oldest listed ${since}.`
  }
  return (
    <section aria-label="Remittances that wait to be compared">
      <h2>Remittances that wait to be compared</h2>
      <p className="summary">
        A remittance is listed when it begins and each time it changes, and leaves the list once a pass saw that it agrees with the
        ledger and can move no more. One that stays listed for long has not ended, or keeps a difference.
      </p>
      {listed === undefined ? null : <p>{said()}</p>}
    </section>
  )
}

function placeOf(lap: RemittanceLedgerLap) {
  const name = `Lap ${String(lap.lapId)}`
  const began = formatDateTime(lap.startedAt)
  const read = `${String(lap.remittancesRead)} remittances and ${String(lap.entriesRead)} entries`
  if (lap.givenUpBy !== null) return `${name} was given up ${formatDateTime(lap.endedAt)} after ${read}: ${lap.givenUpBy}`
  if (lap.endedAt !== null) return `${name} read every old remittance and every entry of the journal from ${began} to ${formatDateTime(lap.endedAt)}: ${read}.`
  if (lap.reads === 'REMITTANCES') return `${name}, begun ${began}, reads the old remittances: ${String(lap.remittancesRead)} read.`
  return `${name}, begun ${began}, read ${String(lap.remittancesRead)} old remittances and reads the journal: ${String(lap.entriesRead)} entries read.`
}

function OldRemittances({ passes }: { passes: RemittanceLedgerPass[] | undefined }) {
  const last = passes?.find((pass) => pass.lap !== null)
  const lap = last?.lap ?? null
  return (
    <section aria-label="Old remittances read again">
      <h2>Old remittances read again</h2>
      <p className="summary">
        A remittance that agreed and rests is not read by the next pass. At its end a pass reads the remittances that are not listed
        and then the whole journal a part at a time, and a lap is one round over both. What the ledger loses or changes of an old
        remittance is found when the lap comes to it, and the remittance is listed again. An old entry that names no remittance is found
        when the lap comes to it, and is accepted only after the next pass asked the ledger about it.
      </p>
      {passes !== undefined && lap === null ? <p className="empty">No pass on this page read an old remittance.</p> : null}
      {last !== undefined && lap !== null ? (
        <>
          <p>{placeOf(lap)}</p>
          <p>{`Pass ${String(last.passId)} read it last.${lap.endedAt === null ? ` It last moved ${formatDateTime(lap.movedAt)}.` : ''}`}</p>
          {lap.heldBy === null ? null : <p>{`It stands still: ${lap.heldBy}`}</p>}
          {lap.afterTheLedgerWentBack && lap.endedAt === null ? (
            <p>It began because the ledger went back, so each pass reads it until the pass is 55 minutes old.</p>
          ) : null}
        </>
      ) : null}
    </section>
  )
}

function Passes() {
  const trail = useTrail('passesTrail')
  const listed = useQuery(passesPage(trail.before))
  const passes = listed.data?.passes ?? []
  return (
    <section aria-label="Recent passes">
      <h2>Recent passes</h2>
      <p className="summary">
        <Link to="/scheduled-jobs">Scheduled jobs</Link> shows what the check does now, who paused it or asked for a pass, and why.
      </p>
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
                <th>Remittances read</th>
                <th>Matched</th>
                <th>In progress</th>
                <th>Differing</th>
                <th>Not compared</th>
                <th>Entries walked</th>
                <th>Entries of remittances</th>
                <th>Lap read</th>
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
                  <td>
                    <div>{formatDateTime(pass.startedAt)}</div>
                    {pass.startedBy === 'STAFF' ? (
                      <div>{`Asked for by a staff member${pass.askedByChange === null ? '' : `, change ${String(pass.askedByChange)}`}`}</div>
                    ) : null}
                  </td>
                  <td>
                    <div>{pass.endedAt === null ? 'Not yet' : formatDateTime(pass.endedAt)}</div>
                    {pass.endedAt === null ? <div>Last moved {formatDateTime(pass.movedAt)}</div> : null}
                  </td>
                  <td>{pass.findings ?? '-'}</td>
                  <td>{pass.remittancesRead}</td>
                  <td>{pass.matched}</td>
                  <td>{pass.inProgress}</td>
                  <td>{pass.differing}</td>
                  <td>{pass.notCompared}</td>
                  <td>{pass.entriesWalked}</td>
                  <td>{pass.entriesOfRemittances}</td>
                  <td>{pass.lap?.lapId ?? '-'}</td>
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

export function RemittanceLedgerCheck() {
  const newest = useQuery(passesPage(null))
  const open = useFindings(check.key, findRemittanceLedgerFindings, 'open', 'openTrail')
  const accepted = useFindings(check.key, findRemittanceLedgerFindings, 'accepted', 'acceptedTrail')
  const notCompared = useFindings(check.key, findRemittanceLedgerFindings, 'not-compared', 'notComparedTrail')
  const newestEnded = newest.data?.passes.find((pass) => pass.result !== null)
  const { notices, history, act } = useFindingDesk(check, [...open.findings, ...accepted.findings])

  const whatEmptyMeans = () => {
    if (newest.data?.passes.length === 0) return 'No pass has run yet, so nothing is known about the ledger.'
    if (newest.data) return whatNoDifferenceMeans(newestEnded)
    return newest.error ? 'No difference waits for a person. The passes could not be read, so it is not known whether one looked.' : null
  }
  return (
    <>
      <h1>Remittance ledger check</h1>
      <p className="summary">
        Every hour a pass reads the new entries of a remittance in the journal of the ledger, and compares the remittances that
        have not agreed yet and those with an open difference with what the ledger keeps of them. Then it reads a part of the
        remittances that agreed long ago. It stops and mends nothing:
        a remittance is mended on the Reviews page or by an adjustment of the ledger. A difference stays until a later pass
        sees it mended, or until an operator accepts it as it is shown, with a reason and the evidence.
      </p>
      {notices}
      <Passes />
      <Waiting listed={newest.data?.listed} />
      <OldRemittances passes={newest.data?.passes} />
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
        title="Remittances not compared"
        summary="Remittances that moved while a pass looked at them or that the ledger did not answer for. Nobody accepts them: the next pass looks again."
        empty="No remittance is left that a pass could not compare."
        pagesOf="the remittances not compared"
        shown={notCompared}
        newestEnded={newestEnded}
      />
    </>
  )
}
