import { useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { refundApprovalReasons, refundRefusalReasons, requesterKinds, wordsOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import {
  actOnRefund,
  findNegativeBalances,
  findRefunds,
  refundStatuses,
  type Refund,
  type RefundAction,
  type RefundStatus,
} from '../api/refund'
import { exportPaths, withFilter } from '../api/export'
import { EvidenceForm, type EvidenceButton } from '../EvidenceForm'
import { ExportMenu } from '../ExportMenu'
import { useAccess, useMemberId } from '../permissions'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'

const statusLabels: Record<RefundStatus, string> = {
  REQUESTED: 'Waiting for the ledger',
  AWAITING_APPROVAL: 'Over the limit of a day of the merchant',
  NO_WALLET_TO_RECEIVE: 'The payer has no wallet to receive it',
  SUCCEEDED: 'Refunded',
  REFUSED: 'Refused',
}

const actionsOf: Partial<Record<RefundStatus, EvidenceButton[]>> = {
  REQUESTED: [
    { key: 'ask-again', label: 'Ask the ledger again' },
    { key: 'close', label: 'Close without a refund' },
  ],
  NO_WALLET_TO_RECEIVE: [
    { key: 'ask-again', label: 'Ask the ledger again', needsReference: true },
    { key: 'close', label: 'Close without a refund', needsReference: true },
  ],
  AWAITING_APPROVAL: [
    { key: 'approve', label: 'Approve the refund' },
    { key: 'refuse', label: 'Refuse the refund' },
  ],
}

function isRefundStatus(value: string | null): value is RefundStatus {
  return refundStatuses.some((status) => status === value)
}

function Act({ refund, buttons }: { refund: Refund; buttons: EvidenceButton[] }) {
  const queryClient = useQueryClient()
  const act = useMutation({
    mutationFn: actOnRefund,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['refunds'] })
      void queryClient.invalidateQueries({ queryKey: ['negative-balances'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceForm
        subject={`refund ${String(refund.refundId)}`}
        buttons={buttons}
        pending={act.isPending}
        onAct={(action, evidence) => {
          act.mutate({ ...evidence, refundId: refund.refundId, action: action as RefundAction })
        }}
      />
      {act.data ? (
        <p className="notice notice-success" role="status">
          Refund {act.data.refundId} is {act.data.refundStatus}.
        </p>
      ) : null}
      <ErrorNotice error={act.error} />
    </div>
  )
}

function NegativeBalances() {
  const memberId = useMemberId()
  const negative = useQuery({ queryKey: ['negative-balances'], queryFn: findNegativeBalances })
  const merchants = negative.data?.merchants ?? []
  return (
    <section aria-label="Negative balances">
      <h2>Merchants that owe more than they are owed</h2>
      <ExportMenu what="the negative balances" path={exportPaths.negativeBalances} />
      <ErrorNotice error={negative.error} />
      {negative.data?.merchants.length === 0 ? <p className="empty">No merchant owes more than it is owed.</p> : null}
      {merchants.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Merchant</th>
              <th>Balance</th>
              <th>Owed for refunds</th>
              <th>Owed to it</th>
              <th>Negative since</th>
            </tr>
          </thead>
          <tbody>
            {merchants.map((merchant) => (
              <tr key={merchant.merchantId}>
                <td>{memberId(merchant.merchantId)}</td>
                <td>{formatWon(merchant.balance)}</td>
                <td>{formatWon(merchant.receivable)}</td>
                <td>{formatWon(merchant.owed)}</td>
                <td>
                  {formatDateTime(merchant.negativeSince)}
                  {merchant.overdue ? ', overdue' : ''}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}

export function Refunds() {
  const { acts } = useAccess()
  const memberId = useMemberId()
  const [params, setParams] = useSearchParams()
  const asked = params.get('status')
  const status: RefundStatus = isRefundStatus(asked) ? asked : 'REQUESTED'
  const trail = useTrail()
  const refunds = useQuery({
    queryKey: ['refunds', status, trail.before],
    queryFn: () => findRefunds(status, trail.before),
    placeholderData: (previous, query) => (query?.queryKey[1] === status ? previous : undefined),
  })
  const rows = refunds.data?.refunds ?? []
  const buttons = actionsOf[status]
  const said = useRowIdShortcut()
  return (
    <>
      <h1>Refunds</h1>
      <p className="summary">
        The refunds of payments by their state, newest first, fifty a page. A refund waits for the ledger, for an approval when it goes over the
        limit of a day of its merchant, or for a wallet of the payer. A settlement manager asks the ledger again, closes
        a refund without moving money, or approves or refuses one, with a reason, and a refund to a payer without a
        wallet with the reference of its evidence.
      </p>
      <div className="toolbar">
        <label>
          State
          <select
            value={status}
            onChange={(event) => {
              setParams({ status: event.target.value })
            }}
          >
            {refundStatuses.map((each) => (
              <option key={each} value={each}>
                {statusLabels[each]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <ExportMenu what="the refunds of this state" path={withFilter(exportPaths.refunds, { status })} />
      <ErrorNotice error={refunds.error} />
      {refunds.data?.refunds.length === 0 ? <p className="empty">No refund is in this state.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Refund</th>
              <th>Merchant</th>
              <th>Payer</th>
              <th>Amount</th>
              <th>Reason</th>
              <th>Asked by</th>
              <th>Requested</th>
              {acts && buttons ? <th>Refund action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((refund) => (
              <tr key={refund.refundId}>
                <td>
                  <PublicId id={refund.publicId ?? null} internal={refund.refundId} /> of payment{' '}
                  <PublicId id={refund.paymentPublicId ?? null} internal={refund.paymentId} />
                  {refund.afterPayout ? ', after the payout' : ''}
                  {refund.ledgerDefectAt ? (
                    <p>
                      The ledger cannot post it since {formatDateTime(refund.ledgerDefectAt)}, and it is not asked again by
                      itself. Ask the ledger again once the defect is fixed.
                    </p>
                  ) : null}
                </td>
                <td>{memberId(refund.merchantId)}</td>
                <td>{memberId(refund.payerId)}</td>
                <td>{formatWon(refund.amount)}</td>
                <td>
                  {refund.reason}
                  {refund.approvalReason === null ? '' : `, ${wordsOf(refundApprovalReasons, refund.approvalReason)}`}
                  {refund.refusalReason === null ? '' : `, ${wordsOf(refundRefusalReasons, refund.refusalReason)}`}
                </td>
                <td>
                  {wordsOf(requesterKinds, refund.requesterKind)} {refund.requester ?? ''}
                </td>
                <td>{formatDateTime(refund.requestedAt)}</td>
                {acts && buttons ? (
                  <td>
                    <Act refund={refund} buttons={buttons} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={refunds.data?.nextBefore} busy={refunds.isFetching} />
      <NegativeBalances />
      <CopiedNotice said={said} />
    </>
  )
}
