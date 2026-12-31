import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { findMembership, type Membership } from '@jaypay/api/membership'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatBusinessNumber, formatDateTime, formatWon } from '@jaypay/ui/format'
import { CursorPager } from '@jaypay/ui/CursorPager'
import { useTrail } from '@jaypay/ui/trail'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { Link, useParams } from 'react-router'
import { findBankAccount, findBankAccountChanges, findWallet } from '../api/member'
import { findMembershipChanges, modifyMembership } from '../api/membership'
import { changeMerchant, findApiKeyChanges, findApiKeys, findMerchant, findMerchantChanges, revokeApiKey, type ApiKey, type Merchant } from '../api/merchant'
import { reasonCodes, type ReasonCode } from '../api/remittanceReview'
import { useAccess } from '../permissions'
import { ChangeHistory } from './ChangeHistory'
import { MemberHistory } from './MemberHistory'

function ReasonFields() {
  return (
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
  )
}

function ProfileForm({ member }: { member: Membership }) {
  const { editMembers } = useAccess()
  const queryClient = useQueryClient()
  const save = useMutation({
    mutationFn: modifyMembership,
    onSuccess: (saved) => {
      queryClient.setQueryData(['membership', saved.membershipId], saved)
      void queryClient.invalidateQueries({ queryKey: ['membership-changes', saved.membershipId] })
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
            corp: form.checked('corp'),
            reasonCode: form.text('reasonCode') as ReasonCode,
            reason: form.text('reason'),
            reference: form.text('reference'),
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
          <p>
            <StatusBadge tone={member.valid ? 'ok' : 'off'}>{member.valid ? 'Active' : 'Inactive'}</StatusBadge>
          </p>
          <label className="check">
            <input name="corp" type="checkbox" defaultChecked={member.corp} />
            Corporate account
          </label>
          {editMembers ? <ReasonFields /> : null}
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
            <StatusBadge tone={account.data.linkedStatusIsValid ? 'ok' : 'off'}>
              {account.data.linkedStatusIsValid ? 'Linked' : 'Not valid'}
            </StatusBadge>
          </dd>
        </dl>
      ) : null}
      {account.data === null ? <p className="muted">No bank account linked.</p> : null}
    </Card>
  )
}

const fields: Record<string, string> = {
  NAME: 'Name',
  EMAIL: 'Email',
  ADDRESS: 'Address',
  VALID: 'Active',
  CORP: 'Corporate account',
}

function ProfileChanges({ membershipId }: { membershipId: string }) {
  const trail = useTrail('profileTrail')
  const changes = useQuery({
    queryKey: ['membership-changes', membershipId, trail.before],
    queryFn: () => findMembershipChanges(membershipId, trail.before),
    placeholderData: keepPreviousData,
  })
  return (
    <ChangeHistory
      title="History of the profile"
      pager={<CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label="Pages of the history of the profile" />}
      what="Field"
      error={changes.error}
      rows={changes.data?.changes.map((change) => ({
        ...change,
        what: fields[change.field] ?? change.field,
        from: change.valueBefore ?? '-',
        to: change.valueAfter ?? '-',
      }))}
    />
  )
}

function accountText(account: { bankName?: string | null; bankAccountNumber?: string | null } | null) {
  return account ? `${account.bankName ?? ''} ${account.bankAccountNumber ?? ''}`.trim() : '-'
}

function BankAccountChanges({ membershipId }: { membershipId: string }) {
  const trail = useTrail('accountTrail')
  const changes = useQuery({
    queryKey: ['bank-account-changes', membershipId, trail.before],
    queryFn: () => findBankAccountChanges(membershipId, trail.before),
    placeholderData: keepPreviousData,
  })
  return (
    <ChangeHistory
      title="History of the bank account"
      pager={<CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label="Pages of the history of the bank account" />}
      what="Account"
      error={changes.error}
      rows={changes.data?.changes.map((change) => ({
        ...change,
        what: 'Registered',
        from: accountText(change.accountBefore),
        to: accountText(change.accountAfter),
      }))}
    />
  )
}

function ApiKeyChanges({ membershipId }: { membershipId: string }) {
  const trail = useTrail('keyTrail')
  const changes = useQuery({
    queryKey: ['api-key-changes', membershipId, trail.before],
    queryFn: () => findApiKeyChanges(membershipId, trail.before),
    placeholderData: keepPreviousData,
  })
  return (
    <ChangeHistory
      title="History of the API keys"
      pager={<CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label="Pages of the history of the API keys" />}
      what="Key"
      error={changes.error}
      rows={changes.data?.changes.map((change) => ({
        ...change,
        what: `${change.prefix} (#${String(change.keyId)})`,
        from: change.action === 'ISSUED' ? '-' : 'Active',
        to: change.action === 'ISSUED' ? 'Active' : 'Revoked',
      }))}
    />
  )
}

function Changes({ membershipId, corp }: { membershipId: string; corp: boolean }) {
  return (
    <Card title="Change history">
      <ProfileChanges membershipId={membershipId} />
      <BankAccountChanges membershipId={membershipId} />
      {corp ? <ApiKeyChanges membershipId={membershipId} /> : null}
    </Card>
  )
}

const terms: Record<string, string> = {
  FEE_RATE: 'Fee rate',
  STATUS: 'Status',
}

function MerchantChanges({ membershipId }: { membershipId: string }) {
  const trail = useTrail('termsTrail')
  const changes = useQuery({
    queryKey: ['merchant-changes', membershipId, trail.before],
    queryFn: () => findMerchantChanges(membershipId, trail.before),
    placeholderData: keepPreviousData,
  })
  return (
    <ChangeHistory
      title="History of the terms"
      pager={<CursorPager trail={trail} nextBefore={changes.data?.nextBefore} busy={changes.isFetching} label="Pages of the history of the terms" />}
      what="Term"
      error={changes.error}
      rows={changes.data?.changes.map((change) => ({
        ...change,
        what: terms[change.term] ?? change.term,
        from: change.valueBefore ?? '-',
        to: change.valueAfter,
      }))}
    />
  )
}

const firstAccountStates: Record<string, string> = {
  WAITING: 'Waiting for the decision',
  DESIGNATED: 'Designated',
  REFUSED: 'Refused',
}

const whyRefused: Record<string, string> = {
  BANK_ACCOUNT_HOLDER_MISMATCH: 'Someone other than the business holds the registered account.',
  BANK_ACCOUNT_SUSPENDED: 'The bank has suspended the registered account.',
  BANK_ACCOUNT_UNKNOWN_TO_THE_BANK: 'The bank does not know the registered account.',
  BANK_NAME_NOT_LISTED: 'The bank name of the registered account names no listed bank for sure.',
  INVALID_BANK_ACCOUNT: 'The registered account belongs to JayPay.',
  REGISTERED_ACCOUNT_NOT_FOUND: 'The registered account could not be found.',
  NO_FUNDING_ACCOUNT: 'The merchant had no valid bank account registered.',
}

function FirstPayoutAccount({ first }: { first: Merchant['payoutAccount'] }) {
  if (!first) return 'Not recorded'
  return (
    <>
      <StatusBadge tone={first.state === 'DESIGNATED' ? 'ok' : 'warn'}>{firstAccountStates[first.state] ?? first.state}</StatusBadge>
      {first.reason ? <> {whyRefused[first.reason] ?? first.reason}</> : null}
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
      {merchant.data === null ? (
        <p className="muted">Not admitted as a merchant. The member applies in its merchant console on the customer site, and has no terms until then.</p>
      ) : null}
      {merchant.data ? (
        <dl className="facts">
          <dt>Business registration number</dt>
          <dd>{formatBusinessNumber(merchant.data.businessNumber)}</dd>
          {merchant.data.representativeName ? (
            <>
              <dt>Representative</dt>
              <dd>{merchant.data.representativeName}</dd>
            </>
          ) : null}
          <dt>Admitted</dt>
          <dd>{formatDateTime(merchant.data.admittedAt)}</dd>
          <dt>First payout account</dt>
          <dd>
            <FirstPayoutAccount first={merchant.data.payoutAccount} />
          </dd>
        </dl>
      ) : null}
      {merchant.data?.newPayoutAccountNeeded ? (
        <p className="notice" role="note">
          The bank did not take the payouts sent to payout account #{merchant.data.newPayoutAccountNeeded.accountId}, and the payouts of the merchant have waited
          since {formatDateTime(merchant.data.newPayoutAccountNeeded.since)}. This was found by the last run of the batches, so the merchant may have changed its
          account since. Only the merchant changes it, in its merchant console.
        </p>
      ) : null}
      {merchant.data?.suspendedAt ? (
        <p className="notice" role="note">
          Switched off since {formatDateTime(merchant.data.suspendedAt)}: {merchant.data.suspensionReason}
        </p>
      ) : null}
      {merchant.data ? (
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
                max={1000}
                step={1}
                defaultValue={merchant.data.feeRateBasisPoints}
                required
              />
            </label>
            <label className="check">
              <input name="active" type="checkbox" defaultChecked={merchant.data.merchantStatus !== 'SUSPENDED'} />
              Takes payments and gets payouts
            </label>
            {editMembers ? <ReasonFields /> : null}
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

function ApiKeys({ membershipId }: { membershipId: string }) {
  const { editMembers } = useAccess()
  const queryClient = useQueryClient()
  const [revoking, setRevoking] = useState<ApiKey | null>(null)
  const trail = useTrail('keysTrail')
  const keys = useQuery({
    queryKey: ['api-keys', membershipId, trail.before],
    queryFn: () => findApiKeys(membershipId, trail.before),
    placeholderData: keepPreviousData,
  })
  const revoke = useMutation({
    mutationFn: revokeApiKey,
    onSuccess: () => {
      setRevoking(null)
      void queryClient.invalidateQueries({ queryKey: ['api-keys', membershipId] })
      void queryClient.invalidateQueries({ queryKey: ['api-key-changes', membershipId] })
    },
  })
  const shown = (key: { prefix: string }) => `${key.prefix}...`
  return (
    <Card title="API keys">
      <p className="muted">The merchant issues its keys in its console. Staff sees them by prefix and can revoke one.</p>
      {keys.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={keys.error} />
      {keys.data?.keys.length === 0 ? (
        <p className="muted">{trail.before === null ? 'No API key yet.' : 'No API key is left on this page. Newer pages may still hold some.'}</p>
      ) : null}
      {keys.data?.keys.length ? (
        <div className="table-scroll">
          <table>
            <thead>
              <tr>
                <th>Key</th>
                <th>Scopes</th>
                <th>Created</th>
                <th>Revoked</th>
                <th aria-label="Actions" />
              </tr>
            </thead>
            <tbody>
              {keys.data.keys.map((key) => (
                <tr key={key.keyId}>
                  <td>{shown(key)}</td>
                  <td>{key.scopes.join(', ')}</td>
                  <td>{formatDateTime(key.createdAt)}</td>
                  <td>{key.revokedAt ? formatDateTime(key.revokedAt) : <StatusBadge tone="ok">Active</StatusBadge>}</td>
                  <td>
                    {editMembers && !key.revokedAt ? (
                      <button
                        type="button"
                        disabled={revoke.isPending}
                        onClick={() => {
                          setRevoking(key)
                        }}
                      >
                        Revoke {shown(key)}
                      </button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <CursorPager trail={trail} nextBefore={keys.data?.nextBefore} busy={keys.isFetching} label="Pages of the API keys" />
      {revoking ? (
        <form
          className="stack"
          aria-label={`Revoke ${shown(revoking)}`}
          onSubmit={(event) => {
            const form = readForm(event)
            revoke.mutate({
              merchantId: membershipId,
              keyId: revoking.keyId,
              reasonCode: form.text('reasonCode') as ReasonCode,
              reason: form.text('reason'),
              reference: form.text('reference'),
            })
          }}
        >
          <p className="notice notice-info">Revoke {shown(revoking)}? Requests with this key are refused at once.</p>
          <ReasonFields />
          <div>
            <button className="primary" disabled={revoke.isPending}>
              Revoke the key
            </button>{' '}
            <button
              type="button"
              onClick={() => {
                setRevoking(null)
              }}
            >
              Keep the key
            </button>
          </div>
        </form>
      ) : null}
      <ErrorNotice error={revoke.error} />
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
            {member.data.corp ? <ApiKeys key={membershipId} membershipId={membershipId} /> : null}
            <Changes membershipId={membershipId} corp={member.data.corp} />
          </div>
          <div className="member-history">
            <MemberHistory key={membershipId} membershipId={membershipId} />
          </div>
        </div>
      ) : null}
    </>
  )
}
