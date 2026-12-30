import { StatusBadge } from '@jaypay/ui/StatusBadge'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { bankAccountChangedSchema } from '@jaypay/api/banking'
import { ServerError } from '@jaypay/api/client'
import { useState } from 'react'
import { findBankAccount, registerBankAccount } from '../api/banking'
import { useMember } from '../session'

function changedMeanwhile(error: unknown) {
  if (!(error instanceof ServerError) || error.code !== 'BANK_ACCOUNT_CHANGED') return null
  const told = bankAccountChangedSchema.safeParse(error.body)
  return told.success ? told.data : null
}

export function BankAccount() {
  const { membershipId } = useMember()
  const queryClient = useQueryClient()
  const accountKey = ['bank-account', membershipId]
  const account = useQuery({ queryKey: accountKey, queryFn: () => findBankAccount(membershipId) })
  const [changeWithoutAccount, setChangeWithoutAccount] = useState<number | null>(null)
  const link = useMutation({
    mutationFn: registerBankAccount,
    onSuccess: (linked) => {
      queryClient.setQueryData(accountKey, linked)
      return queryClient.invalidateQueries({ queryKey: ['membership', membershipId] })
    },
    onError: (error) => {
      const now = changedMeanwhile(error)
      if (now === null) return
      setChangeWithoutAccount(now.changeId)
      queryClient.setQueryData(accountKey, now.account)
    },
  })
  return (
    <>
      <h1>Bank account</h1>
      {account.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={account.error} />
      {account.data ? (
        <Card title="Linked account">
          <dl className="details">
            <dt>Bank</dt>
            <dd>{account.data.bankName}</dd>
            <dt>Account number</dt>
            <dd>{account.data.bankAccountNumber}</dd>
            <dt>Status</dt>
            <dd>
              <StatusBadge tone={account.data.linkedStatusIsValid ? 'ok' : 'warn'}>
                {account.data.linkedStatusIsValid ? 'Linked' : 'Not linked'}
              </StatusBadge>
            </dd>
          </dl>
        </Card>
      ) : null}
      {account.isPending ? null : (
        <Card key={account.data?.registeredBankAccountId ?? 'none'} title={account.data ? 'Link another account' : 'Link a bank account'}>
          <p className="muted">
            {account.data
              ? 'It replaces the account linked now. Money you add comes from the new one.'
              : 'Link an account to move money between your bank and JayPay.'}
          </p>
          <form
            className="stack"
            onSubmit={(event) => {
              const form = readForm(event)
              link.mutate({
                membershipId,
                bankName: form.text('bankName'),
                bankAccountNumber: form.text('bankAccountNumber'),
                expectedChangeId: account.data ? (account.data.changeId ?? null) : changeWithoutAccount,
              })
            }}
          >
            <label>
              Bank name
              <input name="bankName" required />
            </label>
            <label>
              Account number
              <input name="bankAccountNumber" inputMode="numeric" required />
            </label>
            <button className="primary" disabled={link.isPending}>
              Link account
            </button>
          </form>
          <ErrorNotice error={link.error} />
        </Card>
      )}
    </>
  )
}
