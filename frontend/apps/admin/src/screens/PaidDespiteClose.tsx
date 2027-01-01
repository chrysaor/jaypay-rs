import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { PublicId } from '@jaypay/ui/PublicId'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { Link } from 'react-router'
import { acknowledgePaidDespiteClose, findPaidDespiteClose, type PaidDespiteClose as Paid } from '../api/paymentReview'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { sections } from './waiting'

function refunded(payment: Paid) {
  const given = payment.refundedAmount === 0 ? 'Nothing' : formatWon(payment.refundedAmount)
  return payment.refundOpen ? `${given}, and a refund is not finished` : given
}

function Acknowledge({ payment }: { payment: Paid }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('CUSTOMER_REQUEST')
  const act = useMutation({
    mutationFn: acknowledgePaidDespiteClose,
    onSuccess: () => {
      evidence.clear()
      void queryClient.invalidateQueries({ queryKey: ['paid-despite-close'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceFields subject={payment.requestId} codes={reasonCodes} evidence={evidence} />
      <div className="toolbar">
        <button
          type="button"
          disabled={act.isPending || !evidence.given || !evidence.referenced}
          onClick={() => {
            act.mutate({ paymentId: payment.paymentId, ...evidence.taken() })
          }}
        >
          Keep the payment as paid
        </button>
      </div>
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </div>
  )
}

export function PaidDespiteClose() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('paidDespiteCloseAfter')
  const paid = useQuery({
    queryKey: ['paid-despite-close', mark.after],
    queryFn: () => findPaidDespiteClose(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = paid.data?.payments ?? []
  const total = paid.data?.total ?? 0
  return (
    <section aria-labelledby={sections.paidDespiteClose}>
      <h2 id={sections.paidDespiteClose}>Payments paid despite a close</h2>
      <p className="summary">
        A staff member started to close these payments and the debit was applied all the same, so the payer paid once
        and the merchant is owed. Read why the close was asked. A payment leaves the list when its whole price is
        refunded, or when a person keeps it as paid with a reason and a reference.
      </p>
      <ErrorNotice error={paid.error} />
      {total === 1 ? <p className="muted">1 payment was paid despite a close.</p> : null}
      {total > 1 ? <p className="muted">{total} payments were paid despite a close, the oldest close first.</p> : null}
      {paid.data?.total === 0 ? <p className="empty">No payment was paid despite a close.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payment</th>
              <th>Payer</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Close asked</th>
              <th>Why it was to be closed</th>
              <th>Refunded</th>
              {editMembers ? <th>Payment action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((payment) => (
              <tr key={payment.paymentId}>
                <td>
                  <PublicId id={payment.publicId ?? null} internal={payment.paymentId} />{' '}
                  <span className="muted">{payment.requestId}</span>
                </td>
                <td>
                  <Link to={`/members/${encodeURIComponent(payment.requestMembershipId)}`}>
                    {payment.requestMembershipId}
                  </Link>
                </td>
                <td>{payment.franchiseId}</td>
                <td>{formatWon(payment.amount)}</td>
                <td>
                  {formatDateTime(payment.closeRequestedAt)}
                  {payment.closedBy === null ? null : ` by ${payment.closedBy}`}
                </td>
                <td>
                  {payment.closeReason ?? 'Not kept'}{' '}
                  {payment.closeReference === null ? null : <span className="muted">{payment.closeReference}</span>}
                </td>
                <td>{refunded(payment)}</td>
                {editMembers ? (
                  <td>
                    <Acknowledge payment={payment} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager
        mark={mark}
        nextAfter={paid.data?.nextAfter}
        busy={paid.isFetching}
        label="Pages of the payments paid despite a close"
      />
    </section>
  )
}
