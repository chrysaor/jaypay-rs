import type { Remittance } from '@jaypay/api/remittance'
import { Card } from '@jaypay/ui/Card'
import { ServerError } from '@jaypay/api/client'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatWon } from '@jaypay/ui/format'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useId, useRef, useState } from 'react'
import { findRemittances, requestRemittance, toBankAccount, toMembership } from '../api/remittance'
import { useMemberName, useMemberNames } from '../names'
import { useMember } from '../session'

const recentShown = 5
const lookupDelay = 300
const memberNumber = /^[0-9]+$/

type Transfer = { amount: number } & (
  | { remittanceType: typeof toMembership; toMembershipId: string }
  | { remittanceType: typeof toBankAccount; toBankName: string; toBankAccountNumber: string }
)

function memberIdOf(typed: string) {
  return typed.replace(/^0+(?=[0-9])/, '')
}

function useSettled(value: string) {
  const [settled, setSettled] = useState(value)
  useEffect(() => {
    const timer = setTimeout(() => {
      setSettled(value)
    }, lookupDelay)
    return () => {
      clearTimeout(timer)
    }
  }, [value])
  return settled
}

function withoutAccount(error: Error | null) {
  return error instanceof ServerError && error.code === 'INVALID_SENDER'
    ? new Error('Link a bank account first. You can send money once it is linked.', { cause: error })
    : error
}

function recentRecipients(membershipId: string, remittances: readonly Remittance[]) {
  const sent = remittances
    .filter((remittance) => remittance.fromMembershipId === membershipId && remittance.remittanceType === toMembership)
    .map((remittance) => remittance.toMembershipId)
    .filter((id): id is string => typeof id === 'string')
  return [...new Set(sent)].slice(0, recentShown)
}

function Recipient({ recipient, own, name }: { recipient: string; own: boolean; name: ReturnType<typeof useMemberName> }) {
  if (own) return <p className="recipient">This is your own ID. Send money to another member.</p>
  if (name.isPending) return null
  if (name.isError) return <p className="recipient">The name of member {recipient} could not be checked. {name.error.message}</p>
  if (name.data === null) {
    return (
      <p className="recipient">
        No JayPay member with the ID {recipient} can receive money. A member receives money once it has linked a bank account.
      </p>
    )
  }
  return (
    <p className="recipient">
      Sending to <strong>{name.data.name ?? `member ${recipient}`}</strong>
    </p>
  )
}

function Outcome({ remittance }: { remittance: Remittance }) {
  const member = useMemberName(remittance.remittanceType === toMembership ? (remittance.toMembershipId ?? null) : null)
  const receiverOf = (sent: Remittance) =>
    sent.remittanceType === toMembership
      ? (member.data?.name ?? `member ${sent.toMembershipId ?? ''}`)
      : `${sent.toBankName ?? ''} ${sent.toBankAccountNumber ?? ''}`
  const amount = formatWon(remittance.amount)
  switch (remittance.remittanceStatus) {
    case 'COMPLETED':
      return (
        <p className="notice notice-success" role="status">
          Sent {amount} to {receiverOf(remittance)}.
        </p>
      )
    case 'FAILED':
      return (
        <p className="notice notice-error" role="alert">
          The remittance was declined: your wallet holds less than {amount}.
        </p>
      )
    case 'REFUNDED':
      return (
        <p className="notice notice-error" role="alert">
          The money could not be delivered to {receiverOf(remittance)}. {amount} is back in your wallet.
        </p>
      )
    case 'TRANSFERRING':
      return (
        <p className="notice" role="status">
          {amount} left your wallet, and the bank has not confirmed the transfer yet. It will not be sent twice.
        </p>
      )
    default:
      return (
        <p className="notice" role="status">
          Status: {remittance.remittanceStatus}
        </p>
      )
  }
}

export function Send() {
  const { membershipId } = useMember()
  const queryClient = useQueryClient()
  const [target, setTarget] = useState<typeof toMembership | typeof toBankAccount>(toMembership)
  const [recipient, setRecipient] = useState('')
  const settledRecipient = useSettled(recipient)
  const recipientId = memberIdOf(recipient)
  const own = recipientId === membershipId
  const recipientName = useMemberName(settledRecipient === recipient && memberNumber.test(recipient) && !own ? recipientId : null)
  const confirmed = target === toBankAccount || Boolean(recipientName.data)
  const sent = useQuery({ queryKey: ['remittances', membershipId], queryFn: () => findRemittances(membershipId, null) })
  const recent = recentRecipients(membershipId, sent.data?.remittances ?? [])
  const nameOf = useMemberNames(recent)
  const recentLabel = useId()
  const pending = useRef<{ transfer: string; requestId: string } | null>(null)
  const remit = useMutation({
    mutationFn: (transfer: Transfer) => {
      const key = JSON.stringify(transfer)
      if (pending.current?.transfer !== key) pending.current = { transfer: key, requestId: crypto.randomUUID() }
      return requestRemittance({ ...transfer, requestId: pending.current.requestId, fromMembershipId: membershipId })
    },
    onSuccess: () => {
      pending.current = null
      return Promise.all([
        queryClient.invalidateQueries({ queryKey: ['balance', membershipId] }),
        queryClient.invalidateQueries({ queryKey: ['remittances', membershipId] }),
      ])
    },
  })
  return (
    <>
      <h1>Send</h1>
      <Card title="Send money">
        <form
          className="stack"
          onSubmit={(event) => {
            const form = readForm(event)
            const amount = form.number('amount')
            remit.mutate(
              target === toMembership
                ? { amount, remittanceType: toMembership, toMembershipId: recipientId }
                : {
                    amount,
                    remittanceType: toBankAccount,
                    toBankName: form.text('toBankName'),
                    toBankAccountNumber: form.text('toBankAccountNumber'),
                  },
            )
          }}
        >
          <fieldset className="segmented">
            <legend>Send to</legend>
            <label>
              <input
                type="radio"
                name="target"
                checked={target === toMembership}
                onChange={() => {
                  setTarget(toMembership)
                }}
              />
              JayPay member
            </label>
            <label>
              <input
                type="radio"
                name="target"
                checked={target === toBankAccount}
                onChange={() => {
                  setTarget(toBankAccount)
                }}
              />
              Bank account
            </label>
          </fieldset>
          {target === toMembership ? (
            <>
              {recent.length > 0 ? (
                <div className="stack">
                  <span id={recentLabel} className="muted">
                    Recent recipients
                  </span>
                  <div role="group" aria-labelledby={recentLabel} className="recent">
                    {recent.map((id) => (
                      <button
                        key={id}
                        type="button"
                        aria-pressed={recipientId === id}
                        onClick={() => {
                          setRecipient(id)
                        }}
                      >
                        {nameOf(id)}
                      </button>
                    ))}
                  </div>
                </div>
              ) : null}
              <label>
                Recipient membership ID
                <input
                  name="toMembershipId"
                  inputMode="numeric"
                  pattern="[0-9]+"
                  required
                  value={recipient}
                  onChange={(event) => {
                    setRecipient(event.target.value.trim())
                  }}
                />
              </label>
              <Recipient recipient={recipientId} own={own} name={recipientName} />
            </>
          ) : (
            <>
              <label>
                Bank name
                <input name="toBankName" maxLength={64} required />
              </label>
              <label>
                Account number
                <input name="toBankAccountNumber" inputMode="numeric" maxLength={64} required />
              </label>
            </>
          )}
          <label>
            Amount
            <input name="amount" type="number" min="1" step="1" required />
          </label>
          <button className="primary" disabled={remit.isPending || !confirmed}>
            Send money
          </button>
        </form>
        {remit.data ? <Outcome remittance={remit.data} /> : null}
        <ErrorNotice error={withoutAccount(remit.error)} />
      </Card>
    </>
  )
}
