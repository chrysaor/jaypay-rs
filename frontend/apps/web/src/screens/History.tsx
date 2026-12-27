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
import { topUpRefusalAdviceOf } from '@jaypay/ui/words'
import { useInfiniteQuery, useQueries } from '@tanstack/react-query'
import { Link } from 'react-router'
import { findMerchantsWith } from '../api/members'
import { findTopUps } from '../api/money'
import { findPayments } from '../api/payment'
import { findRemittances, toMembership } from '../api/remittance'
import { useMemberNames } from '../names'
import { useMember } from '../session'

type Outcome = { label: string; tone: Tone; moved: boolean }

const done: Outcome = { label: 'Done', tone: 'ok', moved: true }
const inProgress: Outcome = { label: 'In progress', tone: 'warn', moved: true }
const declined: Outcome = { label: 'Declined', tone: 'danger', moved: false }
const failed: Outcome = { label: 'Failed', tone: 'danger', moved: false }

const topUpOutcomes: Record<TopUp['status'], Outcome> = {
  PENDING: inProgress,
  SUCCEEDED: done,
  FAILED: failed,
  ROLLBACK_UNCONFIRMED: failed,
  CHARGE_REFUSED_BUT_MOVED: { label: 'Being checked', tone: 'warn', moved: false },
}

const remittanceOutcomes: Record<Remittance['remittanceStatus'], Outcome> = {
  REQUESTED: inProgress,
  DEBITED: inProgress,
  TRANSFERRING: inProgress,
  REFUNDING: inProgress,
  COMPLETED: done,
  FAILED: declined,
  REFUNDED: { label: 'Returned to your wallet', tone: 'danger', moved: false },
  REFUND_CLOSED: { label: 'Not delivered, settled by support', tone: 'danger', moved: true },
}

const paymentOutcomes: Record<MadePayment['paymentStatus'], Outcome> = {
  REQUESTED: inProgress,
  PAID: done,
  SETTLED: done,
  FAILED: declined,
}

const beingConfirmed: Outcome = { label: 'Being confirmed', tone: 'warn', moved: true }

const confirmationOutcomes: Record<NonNullable<MadePayment['confirmation']>, Outcome> = {
  CONFIRMING: beingConfirmed,
  RETRYING: beingConfirmed,
  IN_REVIEW: { label: 'Being checked by support', tone: 'warn', moved: true },
}

function paymentOutcome(payment: MadePayment): Outcome {
  return payment.confirmation ? confirmationOutcomes[payment.confirmation] : paymentOutcomes[payment.paymentStatus]
}

type Entry = { key: string; at: string | number; title: string; amount: number; incoming: boolean; outcome: Outcome; advice?: string }

type Activity =
  | { kind: 'top-up'; at: string | number; topUp: TopUp }
  | { kind: 'remittance'; at: string | number; remittance: Remittance }
  | { kind: 'payment'; at: string | number; payment: MadePayment }

type NameOf = (membershipId: string) => string

function topUpEntry(topUp: TopUp): Entry {
  return {
    key: `top-up-${topUp.requestId}`,
    at: topUp.requestedAt,
    title: 'Added money',
    amount: topUp.amount,
    incoming: true,
    outcome: topUpOutcomes[topUp.status],
    ...(topUp.status === 'FAILED' ? { advice: topUpRefusalAdviceOf(topUp.refusalCode) } : {}),
  }
}

function remittanceEntry(remittance: Remittance, membershipId: string, nameOf: NameOf): Entry {
  const incoming = remittance.fromMembershipId !== membershipId
  const title = incoming
    ? `Received from ${nameOf(remittance.fromMembershipId)}`
    : remittance.remittanceType === toMembership
      ? `Sent to ${nameOf(remittance.toMembershipId ?? '')}`
      : `Sent to ${remittance.toBankName ?? ''} ${remittance.toBankAccountNumber ?? ''}`
  return {
    key: `remittance-${remittance.remittanceId}`,
    at: remittance.requestedAt,
    title,
    amount: remittance.amount,
    incoming,
    outcome: remittanceOutcomes[remittance.remittanceStatus],
  }
}

function paymentEntry(payment: MadePayment, merchantOf: NameOf): Entry {
  return {
    key: `payment-${String(payment.paymentId)}`,
    at: payment.requestedAt,
    title: `Paid ${merchantOf(payment.franchiseId)}`,
    amount: payment.requestPrice,
    incoming: false,
    outcome: paymentOutcome(payment),
  }
}

const merchantsAskedAtOnce = 200

function batchesOf(ids: readonly string[]) {
  return Array.from({ length: Math.ceil(ids.length / merchantsAskedAtOnce) }, (_, index) =>
    ids.slice(index * merchantsAskedAtOnce, (index + 1) * merchantsAskedAtOnce),
  )
}

function timeOf(activity: Activity) {
  return new Date(activity.at).getTime()
}

const fromTheNewest = { initialPageParam: null as string | null }

function signOf(entry: Entry) {
  if (!entry.outcome.moved) return ''
  return entry.incoming ? '+' : '-'
}

function otherMembers(membershipId: string, activities: readonly Activity[]) {
  return activities
    .map((activity) => {
      if (activity.kind !== 'remittance') return null
      const { fromMembershipId, toMembershipId } = activity.remittance
      return fromMembershipId === membershipId ? toMembershipId : fromMembershipId
    })
    .filter((id): id is string => typeof id === 'string')
}

function EntryRow({ entry }: { entry: Entry }) {
  return (
    <li className="history-entry">
      <div>
        <p className="history-title">{entry.title}</p>
        <p className="muted history-time">{formatDateTime(entry.at)}</p>
        {entry.advice ? <p className="history-advice">{entry.advice}</p> : null}
      </div>
      <div className="history-side">
        <p className={entry.outcome.moved && entry.incoming ? 'history-amount history-in' : 'history-amount'}>
          {signOf(entry)}
          {formatWon(entry.amount)}
        </p>
        <StatusBadge tone={entry.outcome.tone}>{entry.outcome.label}</StatusBadge>
      </div>
    </li>
  )
}

export function History() {
  const { membershipId } = useMember()
  const topUps = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['top-ups', membershipId, 'history'],
    queryFn: ({ pageParam }) => findTopUps(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const remittances = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['remittances', membershipId, 'history'],
    queryFn: ({ pageParam }) => findRemittances(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const payments = useInfiniteQuery({
    ...fromTheNewest,
    queryKey: ['payments', membershipId, 'history'],
    queryFn: ({ pageParam }) => findPayments(membershipId, pageParam),
    getNextPageParam: (last) => last.nextBefore,
  })
  const sources = [topUps, remittances, payments]
  const loading = sources.some((source) => source.isPending)
  const timeline = useTimeline<Activity>(
    loading
      ? []
      : [
          {
            rows: (topUps.data?.pages ?? []).map((page) =>
              page.topUps.map((topUp): Activity => ({ kind: 'top-up', at: topUp.requestedAt, topUp })),
            ),
            more: topUps.hasNextPage,
            fetchMore: topUps.fetchNextPage,
            fetching: topUps.isFetchingNextPage,
            failed: topUps.isFetchNextPageError,
          },
          {
            rows: (remittances.data?.pages ?? []).map((page) =>
              page.remittances.map((remittance): Activity => ({ kind: 'remittance', at: remittance.requestedAt, remittance })),
            ),
            more: remittances.hasNextPage,
            fetchMore: remittances.fetchNextPage,
            fetching: remittances.isFetchingNextPage,
            failed: remittances.isFetchNextPageError,
          },
          {
            rows: (payments.data?.pages ?? []).map((page) =>
              page.payments.map((payment): Activity => ({ kind: 'payment', at: payment.requestedAt, payment })),
            ),
            more: payments.hasNextPage,
            fetchMore: payments.fetchNextPage,
            fetching: payments.isFetchingNextPage,
            failed: payments.isFetchNextPageError,
          },
        ],
    timeOf,
  )
  const activities = timeline.shown
  const nameOf = useMemberNames(otherMembers(membershipId, activities))
  const shownMerchants = [
    ...new Set(activities.flatMap((activity) => (activity.kind === 'payment' ? [activity.payment.franchiseId] : []))),
  ].toSorted((one, other) => Number(one) - Number(other))
  const merchants = useQueries({
    queries: batchesOf(shownMerchants).map((batch) => ({
      queryKey: ['merchants', 'with', batch],
      queryFn: () => findMerchantsWith(batch),
    })),
  }).flatMap((batch) => batch.data?.merchants ?? [])
  const merchantOf = (franchiseId: string) =>
    merchants.find((merchant) => merchant.membershipId === franchiseId)?.name ?? `member ${franchiseId}`
  const entries = activities.map((activity) => {
    switch (activity.kind) {
      case 'top-up':
        return topUpEntry(activity.topUp)
      case 'remittance':
        return remittanceEntry(activity.remittance, membershipId, nameOf)
      case 'payment':
        return paymentEntry(activity.payment, merchantOf)
    }
  })
  const unanswered = sources.some((source) => source.isError)
  return (
    <>
      <h1>History</h1>
      <Card title="Your history">
        {loading ? <p className="muted">Loading...</p> : null}
        {sources.map((source, index) => (
          <ErrorNotice key={index} error={source.error} />
        ))}
        {!loading && !unanswered && !timeline.hasOlder && entries.length === 0 ? (
          <p className="muted">
            Nothing has happened in your wallet yet. <Link to="/">Add money</Link>, then send it or pay a merchant.
          </p>
        ) : null}
        {entries.length > 0 ? (
          <ul className="history">
            {entries.map((entry) => (
              <EntryRow key={entry.key} entry={entry} />
            ))}
          </ul>
        ) : null}
        <TimelinePager timeline={timeline} label="Pages of your history" />
      </Card>
    </>
  )
}
