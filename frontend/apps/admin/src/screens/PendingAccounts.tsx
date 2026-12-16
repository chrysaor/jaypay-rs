import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { Sending } from '@jaypay/ui/Sending'
import { formatDateTime } from '@jaypay/ui/format'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router'
import { checkPendingAccountAgain, findPendingAccounts, type PendingAccount } from '../api/membership'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { QueuePager } from '@jaypay/ui/QueuePager'
import { useQueueMark } from '@jaypay/ui/queueMark'
import { sections } from './waiting'

const outcomes = {
  ACCOUNT_CREATED: 'The account exists, so the sign-up is complete.',
  SIGN_UP_UNDONE: 'The account does not exist, so the sign-up was undone. The member signs up again.',
}

function Actions({ pending }: { pending: PendingAccount }) {
  const queryClient = useQueryClient()
  const evidence = useEvidence<ReasonCode>('SYSTEM_FAULT')
  const check = useMutation({
    mutationFn: checkPendingAccountAgain,
    onSuccess: () => {
      evidence.clear()
      void queryClient.invalidateQueries({ queryKey: ['pending-accounts'] })
    },
  })
  return (
    <div className="stack">
      <EvidenceFields subject={`member ${pending.membershipId}`} codes={reasonCodes} evidence={evidence} />
      <div className="toolbar">
        <button
          type="button"
          disabled={check.isPending || !evidence.given}
          onClick={() => {
            check.mutate({
              membershipId: pending.membershipId,
              ...evidence.taken(),
            })
          }}
        >
          Ask the sign-in service again
        </button>
      </div>
      {check.data ? (
        <p className="notice notice-success" role="status">
          {outcomes[check.data.outcome]}
        </p>
      ) : null}
      <Sending pending={check.isPending} />
      <ErrorNotice error={check.error} />
    </div>
  )
}

export function PendingAccounts() {
  const { editMembers } = useAccess()
  const mark = useQueueMark('pendingAfter')
  const pending = useQuery({
    queryKey: ['pending-accounts', mark.after],
    queryFn: () => findPendingAccounts(mark.after),
    placeholderData: keepPreviousData,
  })
  const rows = pending.data?.pendingAccounts ?? []
  const total = pending.data?.total ?? 0
  return (
    <section aria-labelledby={sections.pendingAccounts}>
      <h2 id={sections.pendingAccounts}>Pending accounts</h2>
      <p className="summary">
        Members whose sign-up stopped after the member was stored and before the sign-in service confirmed the account.
        membership-service asks the sign-in service about each one five minutes after its sign-up, up to five times. An
        account that exists completes the sign-up, and a missing one undoes it. Asking again records the reason code,
        the reason and the reference.
      </p>
      <ErrorNotice error={pending.error} />
      {pending.data?.total === 0 ? <p className="empty">No sign-up waits for its account.</p> : null}
      {total === 1 ? <p className="muted">1 sign-up waits for its account.</p> : null}
      {total > 1 ? <p className="muted">{total} sign-ups wait for their account, the oldest first.</p> : null}
      {rows.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Member</th>
              <th>Name</th>
              <th>Pending since</th>
              <th>Checks</th>
              {editMembers ? <th>Account action</th> : null}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.membershipId}>
                <td>
                  <Link to={`/members/${encodeURIComponent(row.membershipId)}`}>{row.membershipId}</Link>
                </td>
                <td>{row.name}</td>
                <td>{formatDateTime(row.pendingSince)}</td>
                <td>{row.givenUp ? `${String(row.checks)}, given up` : String(row.checks)}</td>
                {editMembers ? (
                  <td>
                    <Actions pending={row} />
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <QueuePager mark={mark} nextAfter={pending.data?.nextAfter} busy={pending.isFetching} label="Pages of the pending accounts" />
    </section>
  )
}
