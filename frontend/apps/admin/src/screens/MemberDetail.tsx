import { findMembership, type Membership } from '@jaypay/api/membership'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Link, useParams } from 'react-router'
import { findBankAccount, findWallet } from '../api/member'
import { modifyMembership } from '../api/membership'
import { changeMerchant, findMerchant, findMerchantChanges } from '../api/merchant'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { MemberHistory } from './MemberHistory'

function ProfileForm({ member }: { member: Membership }) {
  const { editMembers } = useAccess()
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: modifyMembership,
    onSuccess: (saved) => {
      queryClient.setQueryData(['membership', saved.membershipId], saved)
    },
  })
  return (
    <Card title="Profile">
      <form
        className="stack"
        onSubmit={(event) => {
          const form = readForm(event)
          save.mutate({
            membershipId: member.membershipId,
            name: form.text('name'),
            email: form.text('email'),
            address: form.text('address'),
            valid: form.checked('valid'),
            corp: form.checked('corp'),
          })
        }}
      >
        <fieldset disabled={!editMembers}>
          <label>
            Name
            <input name="name" defaultValue={member.name ?? ''} required />
          </label>
          <label>
            Email
            <input name="email" type="email" defaultValue={member.email ?? ''} required />
          </label>
          <label>
            Address
            <input name="address" defaultValue={member.address ?? ''} required />
          </label>
          <label className="check">
            <input name="valid" type="checkbox" defaultChecked={member.valid} />
            Active
          </label>
          <label className="check">
            <input name="corp" type="checkbox" defaultChecked={member.corp} />
            Corporate account
          </label>
        </fieldset>
        {editMembers ? (
          <button className="primary" disabled={save.isPending}>
            Save changes
          </button>
        ) : null}
      </form>
      {save.isSuccess ? (
        <p className="notice notice-success" role="status">
          Saved.
        </p>
      ) : null}
      <ErrorNotice error={save.error} />
    </Card>
  )
}

function Wallet({ membershipId }: { membershipId: string }) {
  const wallet = useQuery({ queryKey: ['wallet', membershipId], queryFn: () => findWallet(membershipId) })
  return (
    <Card title="Wallet">
      {wallet.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={wallet.error} />
      {wallet.data ? <p className="amount">{formatWon(wallet.data.balance)}</p> : null}
      {wallet.data === null ? <p className="muted">No wallet yet.</p> : null}
    </Card>
  )
}

function BankAccount({ membershipId }: { membershipId: string }) {
  const account = useQuery({ queryKey: ['bank-account', membershipId], queryFn: () => findBankAccount(membershipId) })
  return (
    <Card title="Bank account">
      {account.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={account.error} />
      {account.data ? (
        <dl className="facts">
          <dt>Bank</dt>
          <dd>{account.data.bankName}</dd>
          <dt>Account number</dt>
          <dd>{account.data.bankAccountNumber}</dd>
          <dt>Status</dt>
          <dd>
            <span className={account.data.linkedStatusIsValid ? 'badge badge-ok' : 'badge badge-off'}>
              {account.data.linkedStatusIsValid ? 'Linked' : 'Not valid'}
            </span>
          </dd>
        </dl>
      ) : null}
      {account.data === null ? <p className="muted">No bank account linked.</p> : null}
    </Card>
  )
}

const terms: Record<string, string> = {
  FEE_RATE: 'Fee rate',
  STATUS: 'Status',
}

function MerchantChanges({ membershipId }: { membershipId: string }) {
  const changes = useQuery({ queryKey: ['merchant-changes', membershipId], queryFn: () => findMerchantChanges(membershipId) })
  return (
    <>
      <h3>History of the terms</h3>
      <ErrorNotice error={changes.error} />
      {changes.data && changes.data.changes.length > 0 ? (
        <table>
          <thead>
            <tr>
              <th>Changed</th>
              <th>Term</th>
              <th>From</th>
              <th>To</th>
              <th>Reason</th>
              <th>By</th>
            </tr>
          </thead>
          <tbody>
            {changes.data.changes.map((change) => (
              <tr key={change.changeId}>
                <td>{formatDateTime(change.changedAt)}</td>
                <td>{terms[change.term] ?? change.term}</td>
                <td>{change.valueBefore ?? '-'}</td>
                <td>{change.valueAfter}</td>
                <td>
                  {change.reasonCode}: {change.reason}
                  {change.reference ? ` (${change.reference})` : ''}
                </td>
                <td>{change.staff ?? change.changedBy}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      {changes.data?.changes.length === 0 ? <p className="muted">No change recorded yet.</p> : null}
    </>
  )
}

function MerchantTerms({ membershipId }: { membershipId: string }) {
  const { editMembers } = useAccess()
  const queryClient = useQueryClient()
  const merchant = useQuery({ queryKey: ['merchant', membershipId], queryFn: () => findMerchant(membershipId) })
  const save = useMutation({
    mutationFn: changeMerchant,
    onSuccess: (saved) => {
      queryClient.setQueryData(['merchant', saved.merchantId], saved)
      void queryClient.invalidateQueries({ queryKey: ['merchant-changes', saved.merchantId] })
    },
  })
  return (
    <Card title="Merchant">
      {merchant.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={merchant.error} />
      {merchant.data === null ? <p className="muted">No merchant record yet. The first payment makes one at the server's fee rate.</p> : null}
      {merchant.data?.suspendedAt ? (
        <p className="notice" role="note">
          Switched off since {formatDateTime(merchant.data.suspendedAt)}: {merchant.data.suspensionReason}
        </p>
      ) : null}
      {merchant.data || (merchant.data === null && editMembers) ? (
        <form
          className="stack"
          onSubmit={(event) => {
            const form = readForm(event)
            save.mutate({
              merchantId: membershipId,
              feeRateBasisPoints: form.number('feeRateBasisPoints'),
              merchantStatus: form.checked('active') ? 'ACTIVE' : 'SUSPENDED',
              reasonCode: form.text('reasonCode') as ReasonCode,
              reason: form.text('reason'),
              reference: form.text('reference'),
            })
          }}
        >
          <fieldset disabled={!editMembers}>
            <label>
              Fee rate in basis points
              <input
                name="feeRateBasisPoints"
                type="number"
                min={0}
                max={10000}
                step={1}
                defaultValue={merchant.data?.feeRateBasisPoints}
                required
              />
            </label>
            <label className="check">
              <input name="active" type="checkbox" defaultChecked={merchant.data?.merchantStatus !== 'SUSPENDED'} />
              Takes payments and gets payouts
            </label>
            {editMembers ? (
              <>
                <label>
                  Reason code
                  <select name="reasonCode" defaultValue="CUSTOMER_REQUEST">
                    {Object.entries(reasonCodes).map(([code, label]) => (
                      <option key={code} value={code}>
                        {label}
                      </option>
                    ))}
                  </select>
                </label>
                <label>
                  Reason
                  <input name="reason" maxLength={1000} required />
                </label>
                <label>
                  Reference
                  <input name="reference" maxLength={200} />
                </label>
              </>
            ) : null}
          </fieldset>
          {editMembers ? (
            <button className="primary" disabled={save.isPending}>
              Save merchant
            </button>
          ) : null}
        </form>
      ) : null}
      {save.isSuccess ? (
        <p className="notice notice-success" role="status">
          Saved.
        </p>
      ) : null}
      <ErrorNotice error={save.error} />
      {merchant.data ? <MerchantChanges membershipId={membershipId} /> : null}
    </Card>
  )
}

export function MemberDetail() {
  const { membershipId = '' } = useParams()
  const member = useQuery({ queryKey: ['membership', membershipId], queryFn: () => findMembership(membershipId) })
  return (
    <>
      <Link to="/members" className="back">
        Back to members
      </Link>
      <h1>Member #{membershipId}</h1>
      {member.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={member.error} />
      {member.data ? (
        <div className="member-layout">
          <ProfileForm key={membershipId} member={member.data} />
          <div>
            <Wallet membershipId={membershipId} />
            <BankAccount membershipId={membershipId} />
            {member.data.corp ? <MerchantTerms membershipId={membershipId} /> : null}
          </div>
          <div className="member-history">
            <MemberHistory membershipId={membershipId} />
          </div>
        </div>
      ) : null}
    </>
  )
}
