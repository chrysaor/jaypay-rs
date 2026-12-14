import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { findPendingAccounts } from '../api/membership'
import { findPaymentReviews } from '../api/paymentReview'
import { findLateDeadlines, findLateMessages, findSetAside } from '../api/lateWork'
import { findRemittanceReviews, reviewReasons } from '../api/remittanceReview'
import { findOpenDirectTopUps, findReviews } from '../api/review'
import { Paged } from './Paged'
import { useSearchParams } from 'react-router'
import { sections, topUpStates } from './waiting'

type Work = {
  key: string
  kind: string
  id: string
  member: string | null
  amount: number | null
  why: string
  since: string
  section: string
}

function oldestFirst(rows: Work[]) {
  return [...rows].sort((left, right) => Date.parse(left.since) - Date.parse(right.since))
}

export function WaitingWork() {
  const topUps = useQuery({ queryKey: ['reviews', null], queryFn: () => findReviews(null) })
  const directTopUps = useQuery({
    queryKey: ['direct-top-ups', null],
    queryFn: () => findOpenDirectTopUps(null),
  })
  const remittances = useQuery({
    queryKey: ['remittance-reviews', null],
    queryFn: () => findRemittanceReviews(null),
  })
  const payments = useQuery({
    queryKey: ['payment-reviews', null],
    queryFn: () => findPaymentReviews(null),
  })
  const lateDeadlines = useQuery({
    queryKey: ['late-work', 'deadlines', null],
    queryFn: () => findLateDeadlines(null),
  })
  const lateMessages = useQuery({
    queryKey: ['late-work', 'messages', null],
    queryFn: () => findLateMessages(null),
  })
  const setAside = useQuery({
    queryKey: ['late-work', 'set-aside', null],
    queryFn: () => findSetAside(null),
  })
  const [, setParams] = useSearchParams()
  const marks: Partial<Record<string, string[]>> = {
    [sections.pendingAccounts]: ['pendingAfter'],
    [sections.remittances]: ['remittanceAfter'],
    [sections.payments]: ['paymentAfter'],
    [sections.topUps]: ['topUpAfter'],
    [sections.directTopUps]: ['directAfter'],
    [sections.lateWork]: ['deadlinesAfter', 'messagesAfter', 'setAsideAfter'],
  }
  const toOldest = (section: string) => {
    const names = marks[section] ?? []
    setParams((current) => {
      if (!names.some((name) => current.has(name))) return current
      const next = new URLSearchParams(current)
      for (const name of names) next.delete(name)
      return next
    })
  }
  const pendingAccounts = useQuery({
    queryKey: ['pending-accounts', null],
    queryFn: () => findPendingAccounts(null),
  })
  const sources = [topUps, directTopUps, remittances, payments, lateDeadlines, lateMessages, setAside, pendingAccounts]
  const merged = oldestFirst([
    ...(topUps.data?.reviews ?? []).map((review) => ({
      key: `top-up ${review.requestId}`,
      kind: 'Top-up',
      id: review.requestId,
      member: review.membershipId,
      amount: review.amount,
      why: topUpStates[review.state] ?? review.state,
      since: review.reviewNeededAt,
      section: sections.topUps,
    })),
    ...(directTopUps.data?.directTopUps ?? []).map((item) => ({
      key: `direct ${item.requestId}`,
      kind: 'Direct top-up',
      id: item.requestId,
      member: item.membershipId,
      amount: item.amount,
      why: 'Open in the clearing account',
      since: item.openedAt,
      section: sections.directTopUps,
    })),
    ...(remittances.data?.reviews ?? []).map((review) => ({
      key: `remittance ${review.remittanceId}`,
      kind: 'Remittance',
      id: review.remittanceId,
      member: review.fromMembershipId,
      amount: review.amount,
      why: reviewReasons[review.reviewReason],
      since: review.requestedAt,
      section: sections.remittances,
    })),
    ...(payments.data?.reviews ?? []).map((review) => ({
      key: `payment ${String(review.paymentId)}`,
      kind: 'Payment',
      id: String(review.paymentId),
      member: review.requestMembershipId,
      amount: review.amount,
      why: review.lastError,
      since: review.requestedAt,
      section: sections.payments,
    })),
    ...(lateDeadlines.data?.deadlines ?? []).map((deadline) => ({
      key: `deadline ${deadline.deadlineId}`,
      kind: 'Late deadline',
      id: deadline.requestId ?? deadline.deadlineId,
      member: null,
      amount: null,
      why: deadline.failed ? 'Stopped after its attempts' : 'Past its time',
      since: deadline.dueAt,
      section: sections.lateWork,
    })),
    ...(lateMessages.data?.messages ?? []).map((message) => ({
      key: `message ${message.messageId}`,
      kind: 'Unsent message',
      id: message.requestId ?? message.messageId,
      member: null,
      amount: null,
      why: message.lastError ?? 'Not sent yet',
      since: message.publishedAt,
      section: sections.lateWork,
    })),
    ...(setAside.data?.setAside ?? []).map((message) => ({
      key: `set-aside ${message.messageId}`,
      kind: 'Set-aside message',
      id: message.requestId,
      member: message.membershipId,
      amount: null,
      why: message.lastError ?? 'Set aside',
      since: message.setAsideAt,
      section: sections.lateWork,
    })),
    ...(pendingAccounts.data?.pendingAccounts ?? []).map((account) => ({
      key: `account ${account.membershipId}`,
      kind: 'Pending account',
      id: account.membershipId,
      member: account.membershipId,
      amount: null,
      why: account.givenUp ? 'Checks given up' : 'Account not confirmed',
      since: account.pendingSince,
      section: sections.pendingAccounts,
    })),
  ])
  const queues = [
    { rows: pendingAccounts.data?.pendingAccounts.map((account) => account.pendingSince), more: pendingAccounts.data?.nextAfter },
    { rows: remittances.data?.reviews.map((review) => review.requestedAt), more: remittances.data?.nextAfter },
    { rows: payments.data?.reviews.map((review) => review.requestedAt), more: payments.data?.nextAfter },
    { rows: topUps.data?.reviews.map((review) => review.reviewNeededAt), more: topUps.data?.nextAfter },
    { rows: directTopUps.data?.directTopUps.map((item) => item.openedAt), more: directTopUps.data?.nextAfter },
    { rows: lateDeadlines.data?.deadlines.map((deadline) => deadline.dueAt), more: lateDeadlines.data?.nextAfter },
    { rows: lateMessages.data?.messages.map((message) => message.publishedAt), more: lateMessages.data?.nextAfter },
    { rows: setAside.data?.setAside.map((message) => message.setAsideAt), more: setAside.data?.nextAfter },
  ]
  const cuts = queues.flatMap((queue) => (queue.more ? [Date.parse(queue.rows?.at(-1) ?? '')] : []))
  const cut = Math.min(...cuts)
  const rows = merged.filter((work) => Date.parse(work.since) <= cut)
  const counted = [
    { shown: pendingAccounts.data?.pendingAccounts.length ?? 0, total: pendingAccounts.data?.total ?? 0 },
    { shown: remittances.data?.reviews.length ?? 0, total: remittances.data?.total ?? 0 },
    { shown: payments.data?.reviews.length ?? 0, total: payments.data?.total ?? 0 },
    { shown: topUps.data?.reviews.length ?? 0, total: topUps.data?.total ?? 0 },
    { shown: directTopUps.data?.directTopUps.length ?? 0, total: directTopUps.data?.total ?? 0 },
    { shown: lateDeadlines.data?.deadlines.length ?? 0, total: lateDeadlines.data?.total ?? 0 },
    { shown: lateMessages.data?.messages.length ?? 0, total: lateMessages.data?.total ?? 0 },
    { shown: setAside.data?.setAside.length ?? 0, total: setAside.data?.total ?? 0 },
  ]
  const total = counted.reduce((sum, queue) => sum - queue.shown + queue.total, merged.length)
  const loading = sources.some((source) => source.isPending)
  return (
    <section aria-labelledby="waiting-work">
      <h2 id="waiting-work">Waiting work</h2>
      <p className="summary">
        Everything below that waits for a person, in one list, oldest first. Open a row to act on it in its section.
      </p>
      {sources.map((source, index) => (
        <ErrorNotice key={index} error={source.error} />
      ))}
      {!loading && rows.length === 0 ? <p className="empty">Nothing waits for a person.</p> : null}
      {cuts.length > 0 ? (
        <p className="muted">{total} rows wait in all. The oldest are listed here, and every row is in its section below.</p>
      ) : null}
      {rows.length > 0 ? (
        <Paged rows={rows}>
          {(shown) => (
            <div className="table-scroll">
              <table>
                <thead>
                  <tr>
                    <th>Waiting since</th>
                    <th>Kind</th>
                    <th>Item</th>
                    <th>Member</th>
                    <th>Amount</th>
                    <th>Why</th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((work) => (
                    <tr key={work.key}>
                      <td>{formatDateTime(work.since)}</td>
                      <td>{work.kind}</td>
                      <td>
                        <a
                          href={`#${work.section}`}
                          aria-label={`Open ${work.kind.toLowerCase()} ${work.id}`}
                          onClick={() => {
                            toOldest(work.section)
                          }}
                        >
                          {work.id}
                        </a>
                      </td>
                      <td>{work.member ?? 'None'}</td>
                      <td>{work.amount === null ? 'None' : formatWon(work.amount)}</td>
                      <td>{work.why}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Paged>
      ) : null}
    </section>
  )
}
