import { Card } from '@jaypay/ui/Card'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { useSearchParams } from 'react-router'
import { aggregateMoneySum, closeWaitingRecharge, findWaitingRecharges, queryMoneySum, type WaitingRecharge } from '../api/money'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'

const waitingReasons: Record<string, string> = {
  MEMBERSHIP_NOT_ANSWERING: 'membership-service did not answer',
  MEMBER_NOT_FOUND: 'The member does not exist',
  MEMBER_WITHOUT_ADDRESS: 'The member has no address',
}

function CloseWaiting({ recharge }: { recharge: WaitingRecharge }) {
  const queryClient = useQueryClient()
  const [reasonCode, setReasonCode] = useState<ReasonCode>('OTHER')
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const close = useMutation({
    mutationFn: closeWaitingRecharge,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ['money-sum', 'waiting'] }),
  })
  const subject = `top-up ${recharge.rechargingRequestId}`
  return (
    <div className="stack">
      <label>
        Reason code for {subject}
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
        Reason for {subject}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Evidence for {subject}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <button
        type="button"
        disabled={close.isPending || reason.trim() === ''}
        onClick={() => {
          close.mutate({ messageId: recharge.messageId, reasonCode, reason: reason.trim(), reference: reference.trim() })
        }}
      >
        Close without counting
      </button>
      <ErrorNotice error={close.error} />
    </div>
  )
}

function WaitingRecharges() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('waitingAfter')
  const waiting = useQuery({
    queryKey: ['money-sum', 'waiting', mark.after],
    queryFn: () => findWaitingRecharges(mark.after),
    placeholderData: (previous) => previous,
  })
  const recharges = waiting.data?.recharges ?? []
  return (
    <>
      <h2>Top-ups not in the query model yet</h2>
      <p className="summary">
        A top-up whose member has no address, or whose address membership-service did not give, waits here and is tried
        again. The query model leaves it out until it is added.
      </p>
      <ErrorNotice error={waiting.error} />
      {waiting.data && waiting.data.total === 0 ? <p className="empty">Every top-up is in the query model.</p> : null}
      {waiting.data && waiting.data.total > 0 ? (
        <p role="status">
          {waiting.data.total} top-ups wait, the oldest first, so the query model is incomplete.
        </p>
      ) : null}
      {recharges.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Top-up</th>
              <th>Member</th>
              <th>Amount</th>
              <th>Why it waits</th>
              <th>Waiting since</th>
              <th>Tries</th>
              {editMembers ? <th>Action</th> : null}
            </tr>
          </thead>
          <tbody>
            {recharges.map((recharge) => (
              <tr key={recharge.messageId}>
                <td>{recharge.rechargingRequestId}</td>
                <td>{recharge.membershipId}</td>
                <td>{formatWon(recharge.amount)}</td>
                <td>{waitingReasons[recharge.reason] ?? recharge.reason}</td>
                <td>{formatDateTime(recharge.waitingSince)}</td>
                <td>{recharge.tries}</td>
                {editMembers ? (
                  <td>
                    <CloseWaiting recharge={recharge} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager mark={mark} nextAfter={waiting.data?.nextAfter} busy={waiting.isFetching} label="Pages of the waiting top-ups" />
    </>
  )
}

function Total({ title, source, region, load }: { title: string; source: string; region: string; load: (region: string) => Promise<number> }) {
  const total = useQuery({ queryKey: ['money-sum', title, region], queryFn: () => load(region), enabled: region !== '' })
  return (
    <Card title={title}>
      <p className="muted">{source}</p>
      {total.data === undefined ? null : <p className="amount">{formatWon(total.data)}</p>}
      {total.isFetching ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={total.error} />
    </Card>
  )
}

export function RegionalMoney() {
  const [params, setParams] = useSearchParams()
  const region = params.get('region') ?? ''
  return (
    <>
      <h1>Regional money</h1>
      <p className="summary">The money the members of one region hold, counted twice: summed now from the wallets, and read from the query model.</p>
      <form
        className="toolbar"
        onSubmit={(event) => {
          setParams({ region: readForm(event).text('region') })
        }}
      >
        <label className="grow">
          Region
          <input name="region" defaultValue={region} placeholder="Seoul" required />
        </label>
        <button className="primary">Look up</button>
      </form>
      {region === '' ? (
        <p className="empty">Enter a region to see the money its members hold.</p>
      ) : (
        <div className="grid">
          <Total
            title="Live aggregation"
            source="Summed now by money-aggregation-service from member balances."
            region={region}
            load={aggregateMoneySum}
          />
          <Total
            title="Query model"
            source="Read from the money-query-service projection."
            region={region}
            load={queryMoneySum}
          />
        </div>
      )}
      <WaitingRecharges />
    </>
  )
}
