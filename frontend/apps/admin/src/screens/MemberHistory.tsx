import { StatusBadge } from '@jaypay/ui/StatusBadge'
import type { Tone } from '@jaypay/ui/tones'
import type { TopUp } from '@jaypay/api/money'
import type { MadePayment } from '@jaypay/api/payment'
import type { Remittance } from '@jaypay/api/remittance'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { TimelinePager } from '@jaypay/ui/TimelinePager'
import { useTimeline } from '@jaypay/ui/timeline'
import { useInfiniteQuery } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { Link } from 'react-router'
import type { FlowType } from '../api/eventFlow'
import { findPayments, findRemittances, findTopUps } from '../api/member'


type Outcome = { label: string; tone: Tone }

const topUpOutcomes: Record<TopUp['status'], Outcome> = {
  PENDING: { label: 'In progress', tone: 'warn' },
  SUCCEEDED: { label: 'Succeeded', tone: 'ok' },
  FAILED: { label: 'Failed', tone: 'danger' },
  ROLLBACK_UNCONFIRMED: { label: 'Rollback unconfirmed', tone: 'danger' },
  CHARGE_REFUSED_BUT_MOVED: { label: 'Charge refused but moved', tone: 'danger' },
}

const remittanceOutcomes: Record<Remittance['remittanceStatus'], Outcome> = {
  REQUESTED: { label: 'Requested', tone: 'warn' },
  DEBITED: { label: 'Debited', tone: 'warn' },
  TRANSFERRING: { label: 'Transferring', tone: 'warn' },
  REFUNDING: { label: 'Refunding', tone: 'warn' },
  COMPLETED: { label: 'Completed', tone: 'ok' },
  FAILED: { label: 'Failed', tone: 'danger' },
  REFUNDED: { label: 'Refunded', tone: 'off' },
  REFUND_CLOSED: { label: 'Refund closed by staff', tone: 'danger' },
}

const paymentOutcomes: Record<MadePayment['paymentStatus'], Outcome> = {
  REQUESTED: { label: 'Requested', tone: 'warn' },
  PAID: { label: 'Paid', tone: 'ok' },
  SETTLED: { label: 'Settled', tone: 'ok' },
  FAILED: { label: 'Failed', tone: 'danger' },
}

function paymentOutcome(payment: MadePayment): Outcome {
  const attempts = String(payment.sweepAttempts ?? 0)
  switch (payment.confirmation) {
    case 'CONFIRMING':
      return { label: 'Confirming', tone: 'warn' }
    case 'RETRYING':
      return { label: `Retrying, ${attempts} attempts`, tone: 'warn' }
    case 'IN_REVIEW':
      return { label: `In review after ${attempts} attempts`, tone: 'danger' }
    default:
      return paymentOutcomes[payment.paymentStatus]
  }
}

const kinds: Record<'RECHARGE' | 'REMITTANCE' | 'PAYMENT', string> = {
  RECHARGE: 'Top-up',
  REMITTANCE: 'Remittance',
  PAYMENT: 'Payment',
}

type Entry = {
  flowType: Extract<FlowType, keyof typeof kinds>
  requestId: string
  at: string | number
  details: ReactNode
  amount: number
  incoming: boolean
  outcome: Outcome
}

function MemberLink({ label, membershipId }: { label: string; membershipId: string }) {
  return (
    <>
      <span>{label}</span> <Link to={`/members/${encodeURIComponent(membershipId)}`}>{membershipId}</Link>
    </>
  )
}

function topUpEntry(topUp: TopUp): Entry {
  return {
    flowType: 'RECHARGE',
    requestId: topUp.requestId,
    at: topUp.requestedAt,
    details: null,
    amount: topUp.amount,
    incoming: true,
    outcome: topUpOutcomes[topUp.status],
  }
}

function remittanceEntry(remittance: Remittance, membershipId: string): Entry {
  const incoming = remittance.fromMembershipId !== membershipId
  const details = incoming ? (
    <MemberLink label="From member" membershipId={remittance.fromMembershipId} />
  ) : remittance.toMembershipId ? (
    <MemberLink label="To member" membershipId={remittance.toMembershipId} />
  ) : (
    `To ${remittance.toBankName ?? ''} ${remittance.toBankAccountNumber ?? ''}`.trim()
  )
  return {
    flowType: 'REMITTANCE',
    requestId: remittance.requestId,
    at: remittance.requestedAt,
    details,
    amount: remittance.amount,
    incoming,
    outcome: remittanceOutcomes[remittance.remittanceStatus],
  }
}

function paymentEntry(payment: MadePayment): Entry {
  return {
    flowType: 'PAYMENT',
    requestId: payment.requestId,
    at: payment.requestedAt,
    details: <MemberLink label="To merchant" membershipId={payment.franchiseId} />,
    amount: payment.requestPrice,
    incoming: false,
    outcome: paymentOutcome(payment),
  }
}

function timeOf(entry: Entry) {
  return new Date(entry.at).getTime()
}

const fromTheNewest = { initialPageParam: null as string | null }

function flowLink({ flowType, requestId }: Entry) {
  return `/event-flow?${new URLSearchParams({ flowType, flowId: requestId }).toString()}`
}

export function MemberHistory({ membershipId }: { membershipId: string }) {
  const topUps = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['top-ups', membershipId],
    queryFn: ({ pageParam }) => findTopUps(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const remittances = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['remittances', membershipId],
    queryFn: ({ pageParam }) => findRemittances(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const payments = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['payments', membershipId],
    queryFn: ({ pageParam }) => findPayments(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const sources = [topUps, remittances, payments]
  const loading = sources.some((source) => source.isPending)
  const timeline = useTimeline(
    loading
      ? []
      : [
          {
            rows: (topUps.data?.pages ?? []).map((page) => page.topUps.map(topUpEntry)),
            more: topUps.hasNextPage,
            fetchMore: topUps.fetchNextPage,
            fetching: topUps.isFetchingNextPage,
            failed: topUps.isFetchNextPageError,
          },
          {
            rows: (remittances.data?.pages ?? []).map((page) =>
              page.remittances.map((remittance) => remittanceEntry(remittance, membershipId)),
            ),
            more: remittances.hasNextPage,
            fetchMore: remittances.fetchNextPage,
            fetching: remittances.isFetchingNextPage,
            failed: remittances.isFetchNextPageError,
          },
          {
            rows: (payments.data?.pages ?? []).map((page) => page.payments.map(paymentEntry)),
            more: payments.hasNextPage,
            fetchMore: payments.fetchNextPage,
            fetching: payments.isFetchingNextPage,
            failed: payments.isFetchNextPageError,
          },
        ],
    timeOf,
  )
  const entries = timeline.shown
  const failed = sources.some((source) => source.isError)
  return (
    <Card title="History">
      <p className="muted">The top-ups, remittances and payments, newest first, a page at a time. Open a request to follow its steps.</p>
      {sources.map((source, index) => (
        <ErrorNotice key={index} error={source.error} />
      ))}
      {loading ? <p className="muted">Loading...</p> : null}
      {!loading && !failed && !timeline.hasOlder && entries.length === 0 ? <p className="empty">No top-ups, remittances or payments yet.</p> : null}
      {!loading && entries.length > 0 ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Time</th>
                <th>Type</th>
                <th>Details</th>
                <th>Amount</th>
                <th>Status</th>
                <th>Request</th>
              </tr>
            </thead>
            <tbody>
              {entries.map((entry) => (
                <tr key={`${entry.flowType}/${entry.requestId}`}>
                  <td>{formatDateTime(entry.at)}</td>
                  <td>{kinds[entry.flowType]}</td>
                  <td>{entry.details}</td>
                  <td className={entry.incoming ? 'amount-in' : undefined}>
                    {entry.incoming ? '+' : '-'}
                    {formatWon(entry.amount)}
                  </td>
                  <td>
                    <StatusBadge tone={entry.outcome.tone}>{entry.outcome.label}</StatusBadge>
                  </td>
                  <td>
                    <Link to={flowLink(entry)}>{entry.requestId}</Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <TimelinePager timeline={timeline} label="Pages of the history" />
    </Card>
  )
}
