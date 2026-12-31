import { useRowIdShortcut } from '@jaypay/ui/ids'
import { CopiedNotice, PublicId } from '@jaypay/ui/PublicId'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { bankRefusalOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useSearchParams } from 'react-router'
import { isApproval, waitingFor } from '../api/approval'
import { actOnPayout, findPayouts, isPayoutMark, payoutStatuses, type Payout, type PayoutAction, type PayoutStatus } from '../api/payout'
import { EvidenceForm } from '../EvidenceForm'
import { exportPaths, withFilter } from '../api/export'
import { ExportMenu } from '../ExportMenu'
import { formatWaiting } from '../format'
import { useAccess, useMemberId } from '../permissions'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useStepTrail } from '@jaypay/ui/trail'

const statusLabels: Record<PayoutStatus, string> = {
  CLOSED_BUT_PAID: 'Paid by the bank after a close as not paid',
  UNCONFIRMED: 'Unconfirmed',
  PROCESSING: 'Processing',
  NEEDS_REVIEW: 'Needs review',
  REFUSED: 'Refused',
  PAID_DESPITE_REFUSAL: 'Paid despite a refusal',
  NOT_SENT: 'Not sent',
  PAID: 'Paid',
  CLOSED_AS_PAID: 'Closed as paid',
  CLOSED_AS_NOT_PAID: 'Closed as not paid',
}

const answers: Record<string, string> = {
  PAID: 'The bank paid the payout.',
  REFUSED: 'The bank refused the payout.',
  UNCONFIRMED: 'The bank still has not answered.',
  PROCESSING: 'The bank still processes the payout.',
  NEEDS_REVIEW: 'The bank still has not answered, so the payout needs review.',
  NOT_SENT: 'The bank never received the payout, so the next run sends a new attempt.',
  PAID_DESPITE_REFUSAL: 'The bank refused the payout, and its money moved.',
  CLOSED_AS_PAID: 'The payout is closed as paid.',
  CLOSED_AS_NOT_PAID: 'The payout is closed as not paid, so the next run sends a new attempt.',
  CLOSED_WITHOUT_THE_BANK:
    'The payout is closed as not paid without the bank, so no new attempt is sent until the bank answers that it did not pay.',
  CLOSED_BUT_PAID: 'The bank paid the payout after it was closed as not paid.',
}

const outcomes: Record<string, string> = {
  BANK_VOIDED: 'The bank voided it',
  BANK_SAID_NOT_PAID: 'The bank said it was not paid',
  CLOSED_WITHOUT_THE_BANK: 'Closed without the bank',
}

const actionLabels: Record<PayoutAction, string> = {
  'ask-again': 'Ask the bank again',
  'new-attempt': 'Send a new attempt',
  acknowledge: 'Acknowledge',
  'acknowledge-closed-but-paid': 'Acknowledge the late payment',
  'close-as-paid': 'Close as paid',
  'close-as-not-paid': 'Close as not paid',
}

function answerOf(payout: Payout): string {
  const closedWithoutTheBank =
    payout.payoutStatus === 'CLOSED_AS_NOT_PAID' && payout.outcome === 'CLOSED_WITHOUT_THE_BANK'
  const answer = closedWithoutTheBank ? 'CLOSED_WITHOUT_THE_BANK' : payout.payoutStatus
  return answers[answer] ?? answer
}

function payoutStatusOf(value: string | null): PayoutStatus {
  return payoutStatuses.find((status) => status === value) ?? 'UNCONFIRMED'
}

function actionsOf(payout: Payout): PayoutAction[] {
  if (payout.payoutId === null) return []
  if (payout.payoutStatus === 'PAID_DESPITE_REFUSAL') return payout.acknowledgedAt === null ? ['acknowledge'] : []
  if (payout.payoutStatus === 'CLOSED_BUT_PAID') {
    return payout.acknowledgedAt === null ? ['acknowledge-closed-but-paid'] : []
  }
  if (!payout.lastAttempt || payout.paymentStatus !== 'PAID') return []
  switch (payout.payoutStatus) {
    case 'UNCONFIRMED':
    case 'PROCESSING':
      return ['ask-again']
    case 'NEEDS_REVIEW':
      return ['ask-again', 'close-as-paid', 'close-as-not-paid']
    case 'REFUSED':
      return ['new-attempt']
    default:
      return []
  }
}

function movementOf(payout: Payout): string | null {
  if (payout.transactionNumber === null || payout.transactionNumber === undefined) return null
  const moved = `bank transaction ${String(payout.transactionNumber)}`
  return payout.returnNumber === null || payout.returnNumber === undefined
    ? moved
    : `${moved}, returned as ${String(payout.returnNumber)}`
}

function accountOf(payout: Payout): string {
  return payout.bankName === null || payout.bankAccountNumber === null
    ? 'Registered payout account'
    : `${payout.bankName} ${payout.bankAccountNumber}`
}

function paymentsOf(payout: Payout): string {
  if (payout.paymentId !== null) return `#${String(payout.paymentId)}, attempt ${String(payout.attempt)}`
  return payout.paymentCount === 1 ? '1 payment' : `${String(payout.paymentCount)} payments`
}

function paymentStatusOf(payout: Payout): string {
  if (payout.paymentStatus === null) return '-'
  return payout.lastAttempt ? payout.paymentStatus : `${payout.paymentStatus}, a later attempt followed`
}

function Act({ payout, payoutId, actions }: { payout: Payout; payoutId: number; actions: PayoutAction[] }) {
  const queryClient = useQueryClient()
  const act = useMutation({
    mutationFn: actOnPayout,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payouts'] })
      void queryClient.invalidateQueries({ queryKey: ['unpaid-payments'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceForm
        subject={payout.requestId}
        buttons={actions.map((action) => ({
          key: action,
          label: actionLabels[action],
          needsReference: action === 'acknowledge-closed-but-paid',
        }))}
        pending={act.isPending}
        onAct={(action, evidence) => {
          act.mutate({ ...evidence, payoutId, action: action as PayoutAction })
        }}
      />
      {act.data ? (
        <p className="notice notice-success" role="status">
          {isApproval(act.data)
            ? waitingFor(act.data)
            : `${answerOf(act.data)} The payment is ${act.data.paymentStatus ?? '-'}.`}
        </p>
      ) : null}
      <ErrorNotice error={act.error} />
    </div>
  )
}

export function Payouts() {
  const { acts: mayAct } = useAccess()
  const memberId = useMemberId()
  const queryClient = useQueryClient()
  const [params, setParams] = useSearchParams()
  const status = payoutStatusOf(params.get('status'))
  const trail = useStepTrail(isPayoutMark)
  const payouts = useQuery({
    queryKey: ['payouts', status, trail.before],
    queryFn: () => findPayouts(status, trail.before),
    placeholderData: (previous, query) => (query?.queryKey[1] === status ? previous : undefined),
  })
  const rows = payouts.data?.payouts ?? []
  const acts = mayAct && rows.some((payout) => actionsOf(payout).length > 0)
  const said = useRowIdShortcut()
  return (
    <>
      <div className="heading-row">
        <h1>Payouts</h1>
        <button
          type="button"
          onClick={() => {
            void queryClient.invalidateQueries({ queryKey: ['payouts'] })
          }}
        >
          Refresh
        </button>
      </div>
      <p className="summary">
        The payouts of a status, newest first, fifty a page. A payout is one transfer to the bank account of a merchant, under one request
        id. Asking the bank again asks about that request id and sends nothing. A new attempt follows only a payout the
        bank never received or refused without moving the money. A payout that needs review is closed as paid or as not
        paid with the evidence in its reference, after the bank is asked once more. A refusal whose money moved stays
        flagged until it is acknowledged, and so does a payout the bank paid after a person closed it as not paid without
        the bank, which needs the reference of the evidence. Every action is recorded with its reason code, reason and
        reference.
      </p>
      <p className="summary">
        A batch pays the payments of one merchant for one payout day in one transfer. banking-service sends it once the
        ledger lets it go, and the ledger confirms it from the evidence of the bank. It stands before the payouts of
        single payments and has no action here. While it is unconfirmed it waits for the ledger, which a stop, a
        verification of the round or a limit that is missing or used up holds back, or for the answer of the bank. This
        page cannot tell which. The payments of a batch that was refused, not sent or closed as not paid go into a later
        batch. A batch the bank sent back stays paid and names the transaction of its return.
      </p>
      <div className="toolbar">
        <label>
          Payout status
          <select
            value={status}
            onChange={(event) => {
              const next = new URLSearchParams(params)
              next.set('status', event.target.value)
              next.delete('trail')
              setParams(next)
            }}
          >
            {payoutStatuses.map((each) => (
              <option key={each} value={each}>
                {statusLabels[each]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <ExportMenu what="the payouts of this status" path={withFilter(exportPaths.payouts, { status })} />
      <ErrorNotice error={payouts.error} />
      {payouts.data?.payouts.length === 0 ? <p className="empty">No payout has this status.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Payout</th>
              <th>Payment</th>
              <th>Merchant</th>
              <th>Amount</th>
              <th>Account</th>
              <th>Requested</th>
              <th>Answered</th>
              <th>Refusal</th>
              <th>Closed as not paid</th>
              <th>Payment status</th>
              {acts ? <th>Payout action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((payout) => (
              <tr key={payout.requestId}>
                <td>
                  {payout.payoutId === null ? (
                    <strong>Batch of {payout.payoutDay}</strong>
                  ) : (
                    <PublicId id={payout.publicId ?? null} internal={payout.payoutId} />
                  )}{' '}
                  <span className="muted">{payout.requestId}</span>
                </td>
                <td>{paymentsOf(payout)}</td>
                <td>{memberId(payout.merchantId)}</td>
                <td>{formatWon(payout.amount)}</td>
                <td>{accountOf(payout)}</td>
                <td>{formatDateTime(payout.requestedAt)}</td>
                <td>
                  {payout.answeredAt === null
                    ? `Not yet, ${formatWaiting(payout.waitingSeconds)}`
                    : formatDateTime(payout.answeredAt)}
                  {movementOf(payout) === null ? null : <div className="muted">{movementOf(payout)}</div>}
                </td>
                <td>{payout.refusalCode === null ? 'None' : bankRefusalOf(payout.refusalCode, payout.refusalMessage)}</td>
                <td>{payout.outcome === null ? '-' : (outcomes[payout.outcome] ?? payout.outcome)}</td>
                <td>{paymentStatusOf(payout)}</td>
                {acts ? (
                  <td>
                    {payout.payoutId !== null && actionsOf(payout).length > 0 ? (
                      <Act payout={payout} payoutId={payout.payoutId} actions={actionsOf(payout)} />
                    ) : null}
                    {payout.acknowledgedAt === null ? null : `Acknowledged ${formatDateTime(payout.acknowledgedAt)}`}
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={payouts.data?.nextBefore} busy={payouts.isFetching} />
      <CopiedNotice said={said} />
    </>
  )
}
