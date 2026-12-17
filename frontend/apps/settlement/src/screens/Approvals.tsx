import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { approvalWhys, wordsOf } from '@jaypay/ui/words'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { decideApproval, findApprovals, neededLabels, type Approval, type ApprovalDecision } from '../api/approval'
import { exportPaths } from '../api/export'
import { EvidenceForm, type EvidenceButton } from '../EvidenceForm'
import { ExportMenu } from '../ExportMenu'
import { useAccess } from '../permissions'
import { useStaff } from '../session'

function buttonsFor(approval: Approval, own: boolean): EvidenceButton[] {
  if (own) return [{ key: 'cancel', label: 'Cancel the request' }]
  return [
    { key: 'approve', label: 'Approve' },
    ...(approval.needed === 'SECOND_PERSON_AND_ADMIN' ? [{ key: 'approve-as-admin', label: 'Approve as admin' }] : []),
    { key: 'refuse', label: 'Refuse' },
  ]
}

function Decide({ approval }: { approval: Approval }) {
  const queryClient = useQueryClient()
  const { staff } = useStaff()
  const decide = useMutation({
    mutationFn: decideApproval,
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['approvals'] })
      void queryClient.invalidateQueries({ queryKey: ['payouts'] })
    },
  })
  if (approval.status !== 'WAITING') return null
  return (
    <div className="stack">
      <EvidenceForm
        subject={`approval ${String(approval.approvalId)}`}
        buttons={buttonsFor(approval, approval.requestedBy === staff.username)}
        pending={decide.isPending}
        onAct={(decision, evidence) => {
          decide.mutate({ ...evidence, approvalId: approval.approvalId, decision: decision as ApprovalDecision })
        }}
      />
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

export function Approvals() {
  const { acts } = useAccess()
  const trail = useTrail()
  const approvals = useQuery({
    queryKey: ['approvals', trail.before],
    queryFn: () => findApprovals(trail.before),
    placeholderData: (previous) => previous,
  })
  const rows = approvals.data?.approvals ?? []
  return (
    <>
      <h1>Approvals</h1>
      <p className="summary">
        A close of a payout without an answer of the bank waits here when its amount, or what a settlement manager closed
        alone today, needs more people. A small amount needs one person with the reference of the evidence, a larger one
        a second settlement manager, and the largest also one who approves as admin. Nobody approves their own request.
        An approved close runs once, in the name of the settlement manager who asked for it, and a request the bank
        answers first ends as overtaken. Every decision is kept with who made it, the reason and the reference.
      </p>
      <ExportMenu what="the open requests" path={exportPaths.approvals} />
      <ErrorNotice error={approvals.error} />
      {approvals.data?.approvals.length === 0 ? <p className="empty">No request waits.</p> : null}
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
              {acts ? <th>Decision</th> : null}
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
                    .filter((decision) => decision.decision.startsWith('APPROVED'))
                    .map((decision) => decision.staff ?? '')
                    .join(', ')}
                </td>
                {acts ? (
                  <td>
                    <Decide approval={approval} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <CursorPager trail={trail} nextBefore={approvals.data?.nextBefore} busy={approvals.isFetching} label="Pages of the approvals" />
    </>
  )
}
