import { CursorPager } from '@jaypay/ui/CursorPager'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime } from '@jaypay/ui/format'
import { useTrail } from '@jaypay/ui/trail'
import { wordsOf } from '@jaypay/ui/words'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { Link } from 'react-router'
import {
  acceptPaymentFinding,
  findPaymentFindingActions,
  findPaymentLedgerFindings,
  findPaymentLedgerPasses,
  withdrawPaymentAcceptance,
  type PaymentFindingAction,
  type PaymentLedgerFinding,
  type PaymentLedgerPass,
} from '../api/paymentLedgerCheck'
import { useFindings, type LedgerCheck } from './ledgerCheck'
import { Findings } from './LedgerFindings'
import { useFindingDesk } from './useFindingDesk'

const kinds: Record<string, string> = {
  PAYMENT_WITHOUT_A_DEBIT: 'A paid payment without a debit in the ledger',
  DEBIT_OF_A_FAILED_PAYMENT: 'A failed payment whose payer was debited',
  DEBIT_DIFFERS: 'The debit differs from the payment',
  DEBIT_WITHOUT_A_PAYMENT: 'A debit without a payment',
  LEDGER_EVIDENCE_BROKEN: 'The records of the ledger disagree',
  REFUND_WITHOUT_AN_ENTRY: 'A refund that succeeded without an entry in the ledger',
  ENTRY_OF_A_REFUND_NOT_MADE: 'Money given back for a refund that did not happen',
  REFUND_DIFFERS: 'The entry differs from the refund',
  REFUND_ENTRY_WITHOUT_A_REFUND: 'Money given back without a refund',
  REFUNDS_OVER_THE_PAYMENT: 'More given back than the payment',
  REFUND_EVIDENCE_BROKEN: 'The records of the ledger about the refund disagree',
  PAYOUT_WITHOUT_AN_ENTRY: 'A payout without its entry in the ledger',
  ENTRY_OF_A_PAYOUT_NOT_MADE: 'An entry of a payout that payment-service did not make',
  PAYOUT_DIFFERS: 'The ledger keeps another payout than the payment',
  STILL_OPEN: 'The payment has not ended',
  NOT_COMPARED: 'Not compared',
  REFUND_STILL_OPEN: 'The refund has not ended',
  REFUND_NOT_COMPARED: 'The refund was not compared',
}

const results: Record<string, string> = {
  PASS: 'No difference in what it read',
  MISMATCH: 'Differences found',
  INCOMPLETE: 'Did not look at everything',
}

const phases: Record<string, string> = {
  WALKING: 'walks the journal',
  LOOKING_AT_ENTRIES: 'asks again for the entries that had no payment and no refund',
  LOOKING_BACK: 'looks again at what earlier passes left open',
  COMPARING: 'compares the new payments',
  LOOKING_AGAIN: 'looks again at what it could not compare',
  LOOKING_BACK_AT_REFUNDS: 'looks again at the refunds that earlier passes left open',
  COMPARING_REFUNDS: 'compares the new refunds',
  LOOKING_AGAIN_AT_REFUNDS: 'looks again at the refunds it could not compare',
}

const urgent: Record<string, string> = {
  DEBIT_OF_A_FAILED_PAYMENT: 'the payment failed, and the ledger took its price from the payer',
  ENTRY_OF_A_REFUND_NOT_MADE:
    'the ledger gave the money back, and payment-service says that the refund did not happen. Do not refund the payment again and do not close the refund',
  REFUND_ENTRY_WITHOUT_A_REFUND:
    'the ledger gave money back for a refund that payment-service does not have. Do not refund the payment again',
  REFUNDS_OVER_THE_PAYMENT: 'the ledger gave back more than the payment. Do not refund the payment again',
}

function named(what: string, id: number) {
  return Number.isSafeInteger(id) ? `${what} ${String(id)}` : `a ${what} whose id is too large to be shown exactly`
}

function subjectOf({ paymentId, refundId, entryKey }: PaymentLedgerFinding) {
  if (paymentId === null) return `the entry ${entryKey ?? 'without a key'}`
  const payment = named('payment', paymentId)
  if (refundId === null) return payment
  return `${named('refund', refundId)}${Number.isSafeInteger(refundId) ? '' : ','} of ${payment}`
}

function isUrgent({ kind }: PaymentLedgerFinding) {
  return kind in urgent
}

function tookFromAFailedPayment({ kind }: PaymentLedgerFinding) {
  return kind === 'DEBIT_OF_A_FAILED_PAYMENT'
}

function Name({ finding }: { finding: PaymentLedgerFinding }) {
  const { paymentId, entryKey, postingXid, kind } = finding
  const subject = subjectOf(finding).replace(/^the /, '')
  return (
    <>
      <div>
        {subject.charAt(0).toUpperCase()}
        {subject.slice(1)}
      </div>
      {paymentId === null || entryKey === null ? null : <div>Entry {entryKey}</div>}
      {postingXid === null ? null : <div>Posted by transaction {postingXid}</div>}
      {isUrgent(finding) ? <p className="notice notice-error">Urgent: {urgent[kind]}</p> : null}
    </>
  )
}

const check: LedgerCheck<PaymentLedgerFinding, PaymentFindingAction> = {
  key: 'payment-ledger-check',
  service: 'payment-service',
  kinds,
  subjectOf,
  nameOf: (finding) => <Name finding={finding} />,
  serviceSide: (shown) => shown.paymentService,
  findActions: findPaymentFindingActions,
  accept: acceptPaymentFinding,
  withdraw: withdrawPaymentAcceptance,
}

function readUpTo(compareFrom: number, comparedTo: number, compareUntil: number) {
  if (compareUntil === compareFrom) return 'no new one'
  const after = compareFrom === 0 ? 'from the first' : `after ${String(compareFrom)}`
  if (comparedTo === compareFrom) return `none of those ${after} up to ${String(compareUntil)}`
  const read = `${after} up to ${String(comparedTo)}`
  return comparedTo < compareUntil ? `${read}, of those up to ${String(compareUntil)}` : read
}

function paymentsReadBy({ compareFrom, comparedTo, compareUntil }: PaymentLedgerPass) {
  return readUpTo(compareFrom, comparedTo, compareUntil)
}

function refundsReadBy({ refundCompareFrom, refundComparedTo, refundCompareUntil }: PaymentLedgerPass) {
  return readUpTo(refundCompareFrom, refundComparedTo, refundCompareUntil)
}

function heldBack({ walkFrom, walkUntil }: PaymentLedgerPass) {
  return walkUntil !== null && walkUntil === walkFrom
}

function entriesReadBy(pass: PaymentLedgerPass) {
  const { walkFrom, walkUntil, walkAfter, walked } = pass
  if (walkUntil === null || heldBack(pass) || (!walked && walkAfter === null)) return 'none'
  const from = walkFrom === null ? 'from the first' : `from transaction ${walkFrom}`
  const range = `${from} up to transaction ${walkUntil}`
  return walked || walkAfter === null ? range : `${range}, only up to the place ${walkAfter}`
}

const entriesNoWalkSees = 'The journal holds entries of before 0.21.0 that no walk sees'

function whatAPersonHasToKnow(pass: PaymentLedgerPass) {
  const ended = pass.result !== null
  return [
    ...(pass.ledgerWentBack
      ? ['The ledger went back to an earlier state, or is another one than before, as after a restore. Treat it as a loss of data until the reason is known']
      : []),
    ...(pass.walkStoppedBy === null
      ? []
      : [`The walk of the journal stopped, so nobody looked for entries without a payment or a refund in the rest: ${pass.walkStoppedBy}`]),
    ...(heldBack(pass)
      ? [`A transaction that stays open at the ledger has held the walk of the journal back since ${formatDateTime(pass.walkBoundSince)}. The new entries wait behind it`]
      : []),
    ...(pass.entriesNotAsked > 0
      ? [`Entries without a payment or a refund that could not be asked for again, so that their findings stay as they were: ${String(pass.entriesNotAsked)}`]
      : []),
    ...(pass.gaveUp ? ['The ledger answered nothing for too long, so the pass gave up'] : []),
    ...(pass.stopped ? ['A pause of the check stopped the pass before its end. Scheduled jobs says who paused it and why'] : []),
    ...(pass.entriesWithoutATransactionId ? [entriesNoWalkSees] : []),
    ...(ended && !pass.walked && pass.walkStoppedBy === null ? ['The walk of the journal did not reach its end'] : []),
    ...(ended && pass.notCompared > 0 ? [`Payments that could not be compared: ${String(pass.notCompared)}`] : []),
    ...(ended && pass.refundsNotCompared > 0 ? [`Refunds that could not be compared: ${String(pass.refundsNotCompared)}`] : []),
    ...(!ended && pass.asksFailed > 0 ? [`The ledger did not answer the last ${String(pass.asksFailed)} requests`] : []),
  ]
}

function passesPage(before: number | null) {
  return {
    queryKey: [check.key, 'passes', before],
    queryFn: () => findPaymentLedgerPasses(before),
    placeholderData: keepPreviousData,
  }
}

function whatNoDifferenceMeans(newest: PaymentLedgerPass | undefined) {
  const nothingWaits = 'No difference waits for a person.'
  if (newest === undefined) return `${nothingWaits} No pass has ended yet, so nothing is known about the ledger.`
  const pass = `Pass ${String(newest.passId)}`
  switch (newest.result) {
    case 'PASS': {
      const read = `Payments: ${paymentsReadBy(newest)}. Refunds: ${refundsReadBy(newest)}. Entries of the journal: ${entriesReadBy(newest)}.`
      const unseen = newest.entriesWithoutATransactionId ? ` ${entriesNoWalkSees}.` : ''
      return `${nothingWaits} ${pass}, which ended ${formatDateTime(newest.endedAt)}, found no difference in what it read. ${read} It also looked again at what earlier passes left open, and at no other payment or refund.${unseen}`
    }
    case 'MISMATCH':
      return `${nothingWaits} ${pass}, the newest that ended, found differences. Each was accepted or cleared since.`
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
      <p className="summary">
        A pass speaks only for what it read: the new payments and refunds, the new entries of the journal, and what earlier
        passes left open.
      </p>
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
                <th>What it read</th>
                <th>Started</th>
                <th>Ended</th>
                <th>Findings</th>
                <th>Payments read</th>
                <th>Matched</th>
                <th>Not ended</th>
                <th>Differing</th>
                <th>Not compared</th>
                <th>Entries read</th>
                <th>Entries of payments</th>
                <th>Refunds</th>
              </tr>
            </thead>
            <tbody>
              {passes.map((pass) => (
                <tr key={pass.passId}>
                  <td>{pass.passId}</td>
                  <td className="evidence">
                    <div>{pass.result === null ? `Running: ${wordsOf(phases, pass.phase)}` : wordsOf(results, pass.result)}</div>
                    {whatAPersonHasToKnow(pass).map((fact) => (
                      <p key={fact}>
                        <strong>{fact}</strong>
                      </p>
                    ))}
                  </td>
                  <td className="evidence">
                    <div>Payments: {paymentsReadBy(pass)}</div>
                    <div>Refunds: {refundsReadBy(pass)}</div>
                    <div>Entries of the journal: {entriesReadBy(pass)}</div>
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
                  <td>{pass.paymentsRead}</td>
                  <td>{pass.matched}</td>
                  <td>{pass.stillOpen}</td>
                  <td>{pass.differing}</td>
                  <td>{pass.notCompared}</td>
                  <td>{pass.entriesRead}</td>
                  <td>{pass.paymentEntries}</td>
                  <td className="evidence">
                    <div>Read: {pass.refundsRead}</div>
                    <div>Matched: {pass.refundsMatched}</div>
                    <div>Not ended: {pass.refundsOpen}</div>
                    <div>Differing: {pass.refundsDiffering}</div>
                    <div>Not compared: {pass.refundsNotCompared}</div>
                    <div>Entries: {pass.refundEntries}</div>
                  </td>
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

function GiveTheMoneyBackFirst() {
  return (
    <p className="notice notice-error">
      An acceptance gives the payer no money back and only ends the alert. First see whether an adjustment that names this payment
      gave the price back already. If none did, record one on the <Link to="/ledger">Ledger page</Link> and wait until it is
      approved and recorded. Then give the id of its request as the evidence.
    </p>
  )
}

export function PaymentLedgerCheck() {
  const newest = useQuery(passesPage(null))
  const open = useFindings(check.key, findPaymentLedgerFindings, 'open', 'openTrail')
  const accepted = useFindings(check.key, findPaymentLedgerFindings, 'accepted', 'acceptedTrail')
  const notCompared = useFindings(check.key, findPaymentLedgerFindings, 'not-compared', 'notComparedTrail')
  const stillOpen = useFindings(check.key, findPaymentLedgerFindings, 'still-open', 'stillOpenTrail')
  const newestEnded = newest.data?.passes.find((pass) => pass.result !== null)
  const { notices, history, act } = useFindingDesk(check, [...open.findings, ...accepted.findings])
  const urgentFirst = [
    ...open.findings.filter(isUrgent),
    ...open.findings.filter((finding) => !isUrgent(finding)),
  ]
  const olderHoldMore = typeof open.listed.data?.nextBefore === 'number'

  const whatEmptyMeans = () => {
    if (newest.data?.passes.length === 0) return 'No pass has run yet, so nothing is known about the ledger.'
    if (newest.data) return whatNoDifferenceMeans(newestEnded)
    return newest.error ? 'No difference waits for a person. The passes could not be read, so it is not known whether one looked.' : null
  }
  return (
    <>
      <h1>Payment ledger check</h1>
      <p className="summary">
        Every hour a pass compares the new payments and refunds of payment-service with what the ledger keeps of them, looks for
        the payment or the refund of each new entry of the journal, and looks again at what earlier passes left open. It mends nothing. A
        difference stays until a later pass sees it mended, or until an operator accepts it as it is shown, with a reason and the
        evidence.
      </p>
      <p className="summary">
        While a difference of a payout is open, the next settlement run stops the payouts of each merchant it names, or of every
        merchant when it names none, so only an operator who is also a settlement manager accepts a difference of a payout. The run
        after that lets the payouts go on. No other difference stops a payout.
      </p>
      {notices}
      <Passes />
      <Findings
        check={check}
        title="Differences a person looks at"
        summary={[
          'What the alerts count, with the urgent ones above the others of the page. Mend what differs. Accept only what nothing can mend and whose cause is known: that moves no money.',
          ...(olderHoldMore ? ['Older pages hold more differences, and an urgent one can be among them.'] : []),
        ].join(' ')}
        empty={whatEmptyMeans()}
        pagesOf="the differences"
        shown={{ ...open, findings: urgentFirst }}
        newestEnded={newestEnded}
        history={history}
        act={
          act &&
          ((finding: PaymentLedgerFinding) => (
            <>
              {tookFromAFailedPayment(finding) ? <GiveTheMoneyBackFirst /> : null}
              {act(finding)}
            </>
          ))
        }
      />
      <Findings
        check={check}
        title="Accepted differences"
        summary="What a person accepted and still shows the same. Once a pass sees something else, also only another status of the payment or the refund, the finding is back above and the alert counts it. Withdraw an acceptance made by mistake."
        empty="No accepted difference."
        pagesOf="the accepted differences"
        shown={accepted}
        newestEnded={newestEnded}
        history={history}
        act={act}
      />
      <Findings
        check={check}
        title="Not compared"
        summary="Payments and refunds that moved while a pass looked at them, that it could not read, or that the ledger did not answer for. This is no difference and nobody accepts it: the next pass looks again."
        empty="Nothing is left that a pass could not compare."
        pagesOf="the ones not compared"
        shown={notCompared}
        newestEnded={newestEnded}
      />
      <Findings
        check={check}
        title="Not ended"
        summary="Payments and refunds that were still open when a pass looked. This is no difference and nobody accepts it. The sweep of payment-service ends a payment, and one it gave up on waits on the Reviews page. A refund can also wait for an approval or for a payer without a wallet."
        empty="Nothing is left that had not ended when a pass looked."
        pagesOf="the ones that have not ended"
        shown={stillOpen}
        newestEnded={newestEnded}
      />
    </>
  )
}
