import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { approvalWhys, wordsOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  approvalPlaces,
  decideApproval,
  findApprovals,
  neededLabels,
  type Approval,
  type ApprovalDecision,
  type ApprovalPlace,
} from '../api/approval'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { useStaff } from '../session'

function Decide({
  place,
  approval,
}: {
  place: ApprovalPlace
  approval: Approval
}) {
  const queryClient = useQueryClient()
  const { staff } = useStaff()
  const [reasonCode, setReasonCode] = useState<ReasonCode>(
    'CONFIRMED_WITH_THE_OTHER_SIDE',
  )
  const [reason, setReason] = useState('')
  const [reference, setReference] = useState('')
  const decide = useMutation({
    mutationFn: decideApproval,
    onSuccess: () => {
      setReason('')
      setReference('')
      void queryClient.invalidateQueries({ queryKey: ['approvals', place] })
    },
  })
  const send = (decision: ApprovalDecision) => {
    decide.mutate({
      place,
      approvalId: approval.approvalId,
      decision,
      reasonCode,
      reason: reason.trim(),
      reference: reference.trim(),
    })
  }
  const blocked =
    decide.isPending || reason.trim() === '' || approval.status !== 'WAITING'
  const own = approval.requestedBy === staff.username
  const name = `approval ${String(approval.approvalId)}`
  return (
    <div className="stack">
      <label>
        Reason code for {name}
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
        Reason for {name}
        <input
          value={reason}
          maxLength={1000}
          onChange={(event) => {
            setReason(event.target.value)
          }}
        />
      </label>
      <label>
        Reference for {name}
        <input
          value={reference}
          maxLength={200}
          onChange={(event) => {
            setReference(event.target.value)
          }}
        />
      </label>
      <div className="toolbar">
        {own ? (
          <button
            type="button"
            disabled={blocked}
            onClick={() => {
              send('cancel')
            }}
          >
            Cancel the request
          </button>
        ) : (
          <>
            <button
              type="button"
              disabled={blocked}
              onClick={() => {
                send('approve')
              }}
            >
              Approve
            </button>
            {staff.role === 'ADMIN' &&
            approval.needed === 'SECOND_PERSON_AND_ADMIN' ? (
              <button
                type="button"
                disabled={blocked}
                onClick={() => {
                  send('approve-as-admin')
                }}
              >
                Approve as admin
              </button>
            ) : null}
            <button
              type="button"
              disabled={blocked}
              onClick={() => {
                send('refuse')
              }}
            >
              Refuse
            </button>
          </>
        )}
      </div>
      {decide.data ? (
        <p className="notice notice-success" role="status">
          Approval {decide.data.approvalId} is now {decide.data.status}
          {decide.data.outcome === null ? '.' : `, ${decide.data.outcome}.`}
        </p>
      ) : null}
      <ErrorNotice error={decide.error} />
    </div>
  )
}

function Place({ place }: { place: ApprovalPlace }) {
  const { editMembers } = useAccess()
  const trail = useTrail(`${place}Trail`)
  const approvals = useQuery({
    queryKey: ['approvals', place, trail.before],
    queryFn: () => findApprovals(place, trail.before),
    placeholderData: (previous) => previous,
  })
  const rows = approvals.data?.approvals ?? []
  const { label } = approvalPlaces[place]
  return (
    <section aria-label={label}>
      <h3>{label}</h3>
      <ErrorNotice error={approvals.error} />
      {approvals.data?.approvals.length === 0 ? (
        <p className="empty">No request waits.</p>
      ) : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Request</th>
              <th>Action</th>
              <th>Amount</th>
              <th>Requested</th>
              <th>Needs</th>
              <th>Status</th>
              <th>Approved by</th>
              {editMembers ? <th>Decision</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((approval) => (
              <tr key={approval.approvalId}>
                <td>
                  {approval.approvalId}
                  <br />
                  {approval.subject}
                </td>
                <td>
                  {approval.action}
                  <br />
                  {approval.reason} {approval.reference}
                </td>
                <td>{formatWon(approval.amount)}</td>
                <td>
                  {approval.requestedBy}
                  <br />
                  {formatDateTime(approval.requestedAt)}
                </td>
                <td>
                  {neededLabels[approval.needed]}
                  <br />
                  {wordsOf(approvalWhys, approval.why)}
                </td>
                <td>{approval.status}</td>
                <td>
                  {approval.decisions
                    .filter((decision) =>
                      decision.decision.startsWith('APPROVED'),
                    )
                    .map((decision) => decision.staff ?? '')
                    .join(', ')}
                </td>
                {editMembers ? (
                  <td>
                    <Decide place={place} approval={approval} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={approvals.data?.nextBefore} busy={approvals.isFetching} label={`Pages of the ${place} approvals`} />
    </section>
  )
}

export function Approvals() {
  return (
    <>
      <h2>Approvals</h2>
      <p className="summary">
        Actions of staff that move money without an answer of the bank wait here
        when their amount or the total a staff member acted on alone today needs
        more people. A small amount needs one person with the reference of the
        evidence, a larger one a second person, and the largest a second person
        and an admin. Nobody approves their own request. An approved action runs
        once, and a request the bank answers first ends as overtaken. Every
        decision is recorded with who made it, the reason and the reference, and
        the record is never changed.
      </p>
      {(Object.keys(approvalPlaces) as ApprovalPlace[]).map((place) => (
        <Place key={place} place={place} />
      ))}
    </>
  )
}
