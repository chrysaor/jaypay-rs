import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link } from 'react-router'
import { isApproval, waitingFor } from '../api/approval'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import {
  findOpenDirectTopUps,
  settleDirectTopUp,
  type DirectTopUpSettlement,
  type OpenDirectTopUp,
} from '../api/review'
import { useAccess } from '../permissions'
import { sections } from './waiting'

const outcomes: Record<string, string> = {
  RECEIVED_BY_THE_BANK: 'The ledger counts the amount in the bank account, and the top-up left this list.',
  WRITTEN_OFF: 'The amount was written off against the adjustments, and the top-up left this list.',
}

const lateAfterSeconds = 3600

function Settle({ item }: { item: OpenDirectTopUp }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('CONFIRMED_WITH_THE_OTHER_SIDE')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const act = useMutation({
    mutationFn: settleDirectTopUp,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['direct-top-ups'] })
    },
  })
  const send = (outcome: DirectTopUpSettlement['outcome']) => {
    act.mutate({ requestId: item.requestId, outcome, reasonCode, reason: reason.trim(), reference: reference.trim() })
  }
  const blocked = act.isPending || reason.trim() === '' || reference.trim() === ''
  return (
    <div className="stack">
      <label>
        Reason code for {item.requestId}
        <select
          value={reasonCode}
          onChange={(event) => {
            setReasonCode(event.target.value as ReasonCode)
          }}
        >
          {Object.entries(reasonCodes).map(([code, label]) => (
            <option key={code} value={code}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Reason for {item.requestId}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Evidence for {item.requestId}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        <button
          type="button"
          disabled={blocked}
          onClick={() => {
            send('RECEIVED_BY_THE_BANK')
          }}
        >
          Settle as received by the bank
        </button>
        <button
          type="button"
          disabled={blocked}
          onClick={() => {
            send('WRITTEN_OFF')
          }}
        >
          Write off
        </button>
      </div>
      {act.data ? (
        <p className="notice notice-success" role="status">
          {isApproval(act.data) ? waitingFor(act.data) : (outcomes[act.data.outcome] ?? act.data.outcome)}
        </p>
      ) : null}
      <Sending pending={act.isPending} />
      <ErrorNotice error={act.error} />
    </div>
  )
}

export function DirectTopUps() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('directAfter')
  const items = useQuery({
    queryKey: ['direct-top-ups', mark.after],
    queryFn: () => findOpenDirectTopUps(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = items.data?.directTopUps ?? []
  const total = items.data?.total ?? 0
  return (
    <section aria-labelledby={sections.directTopUps}>
      <h2 id={sections.directTopUps}>Direct top-ups</h2>
      <p className="summary">
        Top-ups that no bank transfer brought. Each stays open in the clearing account of the ledger until a person
        settles it: as received by the bank, with the line of the statement that shows the money, or written off, when
        the money never came. One that is open for more than an hour is late. Above the limit a second person approves
        the settlement.
      </p>
      <ErrorNotice error={items.error} />
      {total > 0 ? (
        <p>
          {String(total)} open direct top-up{total === 1 ? '' : 's'}, the oldest first.
        </p>
      ) : null}
      {items.data && rows.length === 0 ? <p className="empty">No direct top-up is open.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Member</th>
              <th>Amount</th>
              <th>Open since</th>
              <th>State</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((item) => (
              <tr key={item.requestId}>
                <td>{item.requestId}</td>
                <td>
                  {item.membershipId === null ? (
                    'Unknown'
                  ) : (
                    <Link to={`/members/${encodeURIComponent(item.membershipId)}`}>{item.membershipId}</Link>
                  )}
                </td>
                <td>{formatWon(item.amount)}</td>
                <td>{formatDateTime(item.openedAt)}</td>
                <td>{item.ageSeconds > lateAfterSeconds ? 'Late' : 'Open'}</td>
                {editMembers ? (
                  <td>
                    <Settle item={item} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager mark={mark} nextAfter={items.data?.nextAfter} busy={items.isFetching} label="Pages of the direct top-ups" />
    </section>
  )
}
