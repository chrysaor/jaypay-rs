import { OutcomeUnknown, ServerError } from '@jaypay/api/client'
import { findMembership } from '@jaypay/api/membership'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatBusinessNumber, formatDateTime } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Link } from 'react-router'
import { findBankAccount } from '../api/banking'
import { applyAsMerchant, type Merchant } from '../api/merchant'

const nothingStored = 'Nothing was stored. Send the application again.'

const whatToDo: Record<string, string> = {
  INVALID_BUSINESS_NUMBER: 'This is not a business registration number. Check the ten digits on the registration certificate of the business and apply again.',
  INVALID_REPRESENTATIVE_NAME: 'Enter the name of the representative, up to 100 characters, and apply again.',
  TERMS_NOT_ACCEPTED: 'Accept the merchant terms of JayPay to apply.',
  INVALID_MERCHANT: 'Only a valid corporate member becomes a merchant. Link a bank account, ask JayPay to mark your membership as corporate, and apply again.',
  NO_BANK_ACCOUNT: 'No bank account is linked. Link one on the Bank account page and apply again.',
  BANK_ACCOUNT_UNKNOWN_TO_THE_BANK: 'The bank does not know your linked account. Link another account and apply again.',
  BANK_ACCOUNT_SUSPENDED: 'The bank says your linked account is suspended. Settle it with your bank or link another account, and apply again.',
  BANK_ACCOUNT_HOLDER_MISMATCH: 'The bank says the holder of your linked account is not the business with this registration number. Check the number, or link an account of the business, and apply again.',
  INVALID_BANK_ACCOUNT: 'Your linked account cannot take payouts. Link another account and apply again.',
  BUSINESS_NUMBER_TAKEN: 'Another merchant holds this business registration number. Check the number, and contact JayPay if it is yours.',
  MERCHANT_ALREADY_ADMITTED:
    'This membership is already a merchant with another business registration number or representative, and that is not changed here. The console shows what is stored, so contact JayPay if it is wrong.',
  MEMBERSHIP_NOT_CONFIRMED: `JayPay could not check your membership just now. ${nothingStored}`,
  BANK_ACCOUNT_NOT_CONFIRMED: `JayPay could not check your bank account with the bank just now. ${nothingStored}`,
}

function explained(error: Error | null) {
  if (error instanceof OutcomeUnknown) {
    return new Error(
      'No answer arrived, so it is not known whether the application was stored. Send the same application again: one that was stored answers with the merchant and writes nothing twice.',
    )
  }
  if (!(error instanceof ServerError)) return error
  const words = whatToDo[error.code ?? '']
  if (words !== undefined) return new Error(words)
  return error.status === 503 ? new Error(`${error.message} ${nothingStored}`) : error
}

export function Business({ merchant }: { merchant: Merchant }) {
  return (
    <Card title="Business">
      <dl className="details">
        <dt>Business number</dt>
        <dd>{formatBusinessNumber(merchant.businessNumber)}</dd>
        {merchant.representativeName ? (
          <>
            <dt>Representative</dt>
            <dd>{merchant.representativeName}</dd>
          </>
        ) : null}
        <dt>Merchant since</dt>
        <dd>{formatDateTime(merchant.admittedAt)}</dd>
      </dl>
    </Card>
  )
}

export function Admission({ membershipId }: { membershipId: string }) {
  const queryClient = useQueryClient()
  const merchantKey = ['merchant', membershipId]
  const membership = useQuery({ queryKey: ['membership', membershipId], queryFn: () => findMembership(membershipId) })
  const account = useQuery({ queryKey: ['bank-account', membershipId], queryFn: () => findBankAccount(membershipId) })
  const apply = useMutation({
    mutationFn: applyAsMerchant,
    onSuccess: (admitted) => {
      queryClient.setQueryData(merchantKey, admitted)
    },
    onError: () => queryClient.invalidateQueries({ queryKey: merchantKey }),
  })
  return (
    <Card title="Apply as a merchant">
      {membership.isPending || account.isPending ? <p className="muted">Loading...</p> : null}
      <ErrorNotice error={membership.error} />
      <ErrorNotice error={account.error} />
      {membership.data?.corp === false ? (
        <p className="muted">
          Only a corporate member becomes a merchant, and this membership is not corporate. Ask JayPay to mark it as corporate. Once it is, apply here
          with the business registration number and the name of the representative.
        </p>
      ) : null}
      {membership.data?.corp && account.data === null ? (
        <>
          <p className="muted">No bank account is linked. When you apply, JayPay asks the bank about your linked account and sets up your payouts from it, so link one first and come back to apply.</p>
          <p>
            <Link to="/account">Link a bank account</Link>
          </p>
        </>
      ) : null}
      {membership.data?.corp && account.data ? (
        <>
          <p className="muted">
            JayPay checks the business registration number, asks the bank about the bank account below, and sets up your payouts from it. You take payments as
            soon as the application is accepted.
          </p>
          <dl className="details">
            <dt>Linked bank account</dt>
            <dd>
              {account.data.bankName} {account.data.bankAccountNumber}
            </dd>
          </dl>
          <p>
            <Link to="/account">Change the account</Link>
          </p>
          <form
            className="stack"
            onSubmit={(event) => {
              const form = readForm(event)
              apply.mutate({
                merchantId: membershipId,
                businessNumber: form.text('businessNumber'),
                representativeName: form.text('representativeName'),
                termsAccepted: form.checked('termsAccepted'),
              })
            }}
          >
            <label>
              Business registration number
              <input
                name="businessNumber"
                inputMode="numeric"
                autoComplete="off"
                pattern="[0-9]{10}|[0-9]{3}-[0-9]{2}-[0-9]{5}"
                title="Ten digits, with or without the two hyphens"
                placeholder="000-00-00000"
                required
              />
            </label>
            <label>
              Name of the representative
              <input name="representativeName" autoComplete="off" maxLength={100} required />
            </label>
            <label className="check">
              <input name="termsAccepted" type="checkbox" required />I accept the merchant terms of JayPay
            </label>
            <button className="primary" disabled={apply.isPending}>
              Apply
            </button>
          </form>
          <ErrorNotice error={explained(apply.error)} />
        </>
      ) : null}
    </Card>
  )
}
