import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useQuery } from '@tanstack/react-query'
import { findOpenDirectTopUps } from '../api/directTopUp'
import { findPendingAccounts } from '../api/membership'
import { findPaidDespiteClose, findPaymentReviews } from '../api/paymentReview'
import { findRemittanceReviews, reviewReasons } from '../api/remittanceReview'
import { findTopUpReviews, whyTopUpWaits } from '../api/topUpReview'
import { Paged } from './Paged'
import { useSearchParams } from 'react-router'
import { sections } from './waiting'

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
  const topUps = useQuery({
    queryKey: ['top-up-reviews', null],
    queryFn: () => findTopUpReviews(null),
  })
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
  const paidDespiteClose = useQuery({
    queryKey: ['paid-despite-close', null],
    queryFn: () => findPaidDespiteClose(null),
  })
  const [, setParams] = useSearchParams()
  const marks: Partial<Record<string, string>> = {
    [sections.pendingAccounts]: 'pendingAfter',
    [sections.remittances]: 'remittanceAfter',
    [sections.payments]: 'paymentAfter',
    [sections.paidDespiteClose]: 'paidDespiteCloseAfter',
    [sections.directTopUps]: 'directAfter',
    [sections.topUps]: 'topUpAfter',
  }
  const toOldest = (section: string) => {
    const name = marks[section]
    setParams((current) => {
      if (name === undefined || !current.has(name)) return current
      const next = new URLSearchParams(current)
      next.delete(name)
      return next
    })
  }
  const pendingAccounts = useQuery({
    queryKey: ['pending-accounts', null],
    queryFn: () => findPendingAccounts(null),
  })
  const sources = [topUps, directTopUps, remittances, payments, paidDespiteClose, pendingAccounts]
  const merged = oldestFirst([
    ...(topUps.data?.reviews ?? []).map((review) => ({
      key: `top-up ${review.requestId}`,
      kind: 'Top-up',
      id: review.requestId,
      member: review.membershipId,
      amount: review.amount,
      why: whyTopUpWaits(review),
      since: review.waitingSince,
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
    ...(paidDespiteClose.data?.payments ?? []).map((payment) => ({
      key: `paid ${String(payment.paymentId)}`,
      kind: 'Payment paid despite a close',
      id: String(payment.paymentId),
      member: payment.requestMembershipId,
      amount: payment.amount,
      why: 'Refund it or keep it as paid',
      since: payment.closeRequestedAt,
      section: sections.paidDespiteClose,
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
    { rows: topUps.data?.reviews.map((review) => review.waitingSince), more: topUps.data?.nextAfter },
    { rows: pendingAccounts.data?.pendingAccounts.map((account) => account.pendingSince), more: pendingAccounts.data?.nextAfter },
    { rows: remittances.data?.reviews.map((review) => review.requestedAt), more: remittances.data?.nextAfter },
    { rows: payments.data?.reviews.map((review) => review.requestedAt), more: payments.data?.nextAfter },
    { rows: paidDespiteClose.data?.payments.map((payment) => payment.closeRequestedAt), more: paidDespiteClose.data?.nextAfter },
    { rows: directTopUps.data?.directTopUps.map((item) => item.openedAt), more: directTopUps.data?.nextAfter },
  ]
  const cuts = queues.flatMap((queue) => (queue.more ? [Date.parse(queue.rows?.at(-1) ?? '')] : []))
  const cut = Math.min(...cuts)
  const rows = merged.filter((work) => Date.parse(work.since) <= cut)
  const counted = [
    { shown: topUps.data?.reviews.length ?? 0, total: topUps.data?.total ?? 0 },
    { shown: pendingAccounts.data?.pendingAccounts.length ?? 0, total: pendingAccounts.data?.total ?? 0 },
    { shown: remittances.data?.reviews.length ?? 0, total: remittances.data?.total ?? 0 },
    { shown: payments.data?.reviews.length ?? 0, total: payments.data?.total ?? 0 },
    { shown: paidDespiteClose.data?.payments.length ?? 0, total: paidDespiteClose.data?.total ?? 0 },
    { shown: directTopUps.data?.directTopUps.length ?? 0, total: directTopUps.data?.total ?? 0 },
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
