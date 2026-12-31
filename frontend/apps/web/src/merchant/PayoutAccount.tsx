import { OutcomeUnknown, ServerError } from '@jaypay/api/client'
import { banks } from '@jaypay/ui/banks'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatDateTime } from '@jaypay/ui/format'
import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { findMerchantOf, type Merchant } from '../api/merchant'
import { changePayoutAccount, findPayoutAccount, nameFirstPayoutAccount, type NamedAccount } from '../api/payoutAccount'
import { keptAccountOf, payoutAccountsAreSwitchedOff, type PayoutAccountDetail } from '../api/payoutAccountAnswers'
import { useMerchant } from './useMerchant'

const notOpen = 'JayPay does not take payout accounts yet, so nothing was saved. Send it again later.'
const outcomeUnknown =
  'It is not known whether the account was saved. Send the same account again: one that was saved is answered as it is, and nothing is saved twice.'

const whatToDo: Record<string, string> = {
  PAYOUT_ACCOUNT_CHANGED:
    'Your payout account changed since this page read it, so your change was not saved. Check the account shown now, and send your change again only if you still want it.',
  PAYOUT_ACCOUNT_ALREADY_DESIGNATED:
    'You already have a payout account, so the one you entered was not saved. Check the account on this page, and change it if you want to be paid to another one.',
  PAYOUT_ACCOUNT_BEING_DESIGNATED:
    'JayPay is still deciding your payout account from the bank account you registered, so the one you entered was not saved. Come back later.',
  PAYOUT_ACCOUNTS_NOT_OPEN: notOpen,
  OLD_PAYOUT_SENDER_NOT_CLOSED: notOpen,
  PAYOUT_ACCOUNT_NOT_ANSWERED: outcomeUnknown,
  PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT:
    'JayPay could not confirm that this request came from you, so nothing was saved. Sending it again does not help. Please contact JayPay.',
  BANK_ACCOUNT_HOLDER_MISMATCH: 'The bank says someone else holds this account, so it was not saved. Enter an account in the name of your business.',
  BANK_ACCOUNT_SUSPENDED: 'The bank has suspended this account, so it was not saved. Settle it with your bank, or enter another account.',
  BANK_ACCOUNT_UNKNOWN_TO_THE_BANK: 'The bank does not know this account, so it was not saved. Check the bank and the number.',
  INVALID_BANK_ACCOUNT: 'This account belongs to JayPay, so it was not saved. Enter an account of your business.',
  INVALID_PAYOUT_ACCOUNT: 'Choose a bank from the list, and enter an account number of up to 64 characters with at least one digit.',
  BANK_ACCOUNT_NOT_CONFIRMED: 'JayPay could not check the account with the bank just now, so it was not saved. Send it again.',
  BANK_HOLIDAYS_NOT_LISTED: 'JayPay cannot work out how long this account would have to wait, so it was not saved. Please contact JayPay.',
}

const whyRefused: Record<string, string> = {
  BANK_ACCOUNT_HOLDER_MISMATCH: 'The bank says someone other than your business holds the bank account you registered.',
  BANK_ACCOUNT_SUSPENDED: 'The bank has suspended the bank account you registered.',
  BANK_ACCOUNT_UNKNOWN_TO_THE_BANK: 'The bank does not know the bank account you registered.',
  BANK_NAME_NOT_LISTED: 'JayPay could not tell which bank you meant by the name of the bank account you registered.',
  INVALID_BANK_ACCOUNT: 'The bank account you registered belongs to JayPay.',
  REGISTERED_ACCOUNT_NOT_FOUND: 'The bank account you registered could not be found.',
  NO_FUNDING_ACCOUNT: 'You had no usable bank account registered when JayPay looked for one to pay you to.',
}

const refusedForAnotherReason = 'The bank account you registered could not be used for payouts.'

function explained(error: Error | null) {
  if (error instanceof OutcomeUnknown) return new Error(outcomeUnknown)
  if (payoutAccountsAreSwitchedOff(error)) return new Error(notOpen)
  if (!(error instanceof ServerError)) return error
  const words = whatToDo[error.code ?? '']
  if (words !== undefined) return new Error(words)
  return error.status >= 500 ? new Error(outcomeUnknown) : error
}

function withoutAnAccount(first: Merchant['payoutAccount']) {
  switch (first?.state) {
    case 'WAITING':
      return 'JayPay is deciding your payout account from the bank account you registered. You have nothing to do now. Come back later.'
    case 'DESIGNATED':
      return 'Your payout account was set a moment ago and does not show here yet. Reload this page.'
    default:
      return 'Your payout account is not decided yet. You have nothing to do now. Come back later.'
  }
}

type Refusals = { read: true; since: string | null } | { read: false }

function refusalsOf(account: PayoutAccountDetail, merchant: Merchant | null | undefined, failed: boolean): Refusals | null {
  if (failed) return { read: false }
  if (merchant === undefined) return null
  const needed = merchant?.newPayoutAccountNeeded
  return { read: true, since: needed?.accountId === account.accountId ? needed.since : null }
}

function Current({ account, readAt, refusals }: { account: PayoutAccountDetail; readAt: number; refusals: Refusals | null }) {
  const waits = Date.parse(account.eligibleAt) > readAt
  return (
    <Card title="Payout account">
      <dl className="details">
        <dt>Bank</dt>
        <dd>{account.bankName}</dd>
        <dt>Account number</dt>
        <dd>{account.bankAccountNumber}</dd>
        <dt>Set on</dt>
        <dd>{formatDateTime(account.designatedAt)}</dd>
        {waits ? (
          <>
            <dt>Status</dt>
            <dd>
              <StatusBadge tone="warn">Waiting</StatusBadge>
            </dd>
          </>
        ) : null}
      </dl>
      {waits ? <p className="notice notice-info">Nothing is paid out to you until {formatDateTime(account.eligibleAt)}.</p> : null}
      {refusals?.read === true && refusals.since !== null ? (
        <p className="notice notice-error">
          The bank did not take the payouts JayPay sent to this account. Nothing is paid out to you until you change to another account below. Your payouts have
          waited for it since {formatDateTime(refusals.since)}.
        </p>
      ) : null}
      {refusals?.read === false ? (
        <p className="notice notice-info">JayPay could not check whether the bank takes payouts to this account. Reload this page to check again.</p>
      ) : null}
    </Card>
  )
}

export function PayoutAccount() {
  const merchantId = useMerchant()
  const queryClient = useQueryClient()
  const accountKey = ['payout-account', merchantId]
  const merchantKey = ['merchant', merchantId]
  const account = useQuery({ queryKey: accountKey, queryFn: () => findPayoutAccount(merchantId) })
  const merchant = useQuery({ queryKey: merchantKey, queryFn: () => findMerchantOf(merchantId) })
  const [saved, setSaved] = useState(0)
  const save = useMutation({
    mutationFn: ({ named, expectedRevision }: { named: NamedAccount; expectedRevision: number | null }) =>
      expectedRevision === null ? nameFirstPayoutAccount(merchantId, named) : changePayoutAccount(merchantId, named, expectedRevision),
    onSuccess: (kept) => {
      queryClient.setQueryData(accountKey, kept)
      setSaved((times) => times + 1)
      return queryClient.invalidateQueries({ queryKey: merchantKey })
    },
    onError: async (error) => {
      if (!(error instanceof ServerError) || error.status !== 409) return
      const kept = keptAccountOf(error)
      if (kept === null) await queryClient.invalidateQueries({ queryKey: accountKey })
      else queryClient.setQueryData(accountKey, kept)
      await queryClient.invalidateQueries({ queryKey: merchantKey })
    },
  })
  const notOpenYet = account.data === 'NOT_OPEN'
  const now = account.data === 'NOT_OPEN' ? null : (account.data ?? null)
  const first = merchant.data?.payoutAccount
  const known = account.data !== undefined && !notOpenYet && (now !== null || merchant.data !== undefined)
  const naming = known && now === null && first?.state === 'REFUSED'
  return (
    <>
      {account.isPending || merchant.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={account.error ?? merchant.error} />
      {now ? <Current account={now} readAt={account.dataUpdatedAt} refusals={refusalsOf(now, merchant.data, merchant.isError)} /> : null}
      {notOpenYet ? (
        <Card title="Payout account">
          <p className="muted">Payout accounts are not open yet, so there is none to show or to change here. You have nothing to do now. Come back later.</p>
        </Card>
      ) : null}
      {known && now === null && !naming ? (
        <Card title="Payout account">
          <p className="muted">{withoutAnAccount(first)}</p>
        </Card>
      ) : null}
      {now || naming ? (
        <Card key={saved} title={now ? 'Change the payout account' : 'Name your payout account'}>
          {now ? null : <p>{whyRefused[first?.reason ?? ''] ?? refusedForAnotherReason}</p>}
          <p className="muted">
            {now
              ? 'Payouts wait two banking days again after a change, and nothing is paid out to you until then. The bank account you top up from stays as it is.'
              : 'Enter the account your payouts go to. It has to be in the name of your business. The first payout to it waits two banking days.'}
          </p>
          <form
            className="stack"
            onSubmit={(event) => {
              const form = readForm(event)
              save.mutate({
                named: { bankCode: form.text('bankCode'), bankAccountNumber: form.text('bankAccountNumber') },
                expectedRevision: now?.revision ?? null,
              })
            }}
          >
            <label>
              Bank
              <select name="bankCode" defaultValue="" required>
                <option value="" disabled>
                  Choose a bank
                </option>
                {banks.map((bank) => (
                  <option key={bank.code} value={bank.code}>
                    {bank.name}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Account number
              <input
                name="bankAccountNumber"
                inputMode="numeric"
                autoComplete="off"
                maxLength={64}
                pattern=".*[0-9].*"
                title="Up to 64 characters with at least one digit"
                required
              />
            </label>
            {now ? (
              <label className="check">
                <input key={now.revision} name="confirmed" type="checkbox" required />I checked the payout account above, and I know that payouts wait again
              </label>
            ) : null}
            <button className="primary" disabled={save.isPending}>
              {now ? 'Change account' : 'Save payout account'}
            </button>
          </form>
        </Card>
      ) : null}
      <ErrorNotice error={explained(save.error)} />
    </>
  )
}
