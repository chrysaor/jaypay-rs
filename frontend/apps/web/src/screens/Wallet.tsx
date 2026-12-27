import { ServerError } from '@jaypay/api/client'
import { Card } from '@jaypay/ui/Card'
import { ErrorNotice } from '@jaypay/ui/ErrorNotice'
import { readForm } from '@jaypay/ui/form'
import { formatWon } from '@jaypay/ui/format'
import { topUpRefusalAdviceOf } from '@jaypay/ui/words'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { findBalance, findTopUps, requestTopUp } from '../api/money'
import { useMember } from '../session'

const askAgainAfter = 1000
const noAccountRegistered = 'BANK_ACCOUNT_NOT_REGISTERED'

type Asked = { requestId: string; amount: number }

export function Wallet() {
  const { membershipId } = useMember()
  const queryClient = useQueryClient()
  const balanceKey = ['balance', membershipId]
  const balance = useQuery({ queryKey: balanceKey, queryFn: () => findBalance(membershipId) })
  const pendingCharge = useRef<Asked | null>(null)
  const [asked, setAsked] = useState<Asked | null>(null)
  const charge = useMutation({
    mutationFn: async (amount: number) => {
      if (pendingCharge.current?.amount !== amount) pendingCharge.current = { amount, requestId: crypto.randomUUID() }
      const { requestId } = pendingCharge.current
      try {
        await requestTopUp({ requestId, targetMembershipId: membershipId, amount })
      } catch (error) {
        if (error instanceof ServerError && error.code === noAccountRegistered) {
          throw new Error('Link a bank account first. The money comes from it.', { cause: error })
        }
        throw error
      }
      return { requestId, amount }
    },
    onMutate: () => { setAsked(null); },
    onSuccess: (sent) => {
      pendingCharge.current = null
      setAsked(sent)
    },
  })
  const topUps = useQuery({
    queryKey: ['top-ups', membershipId],
    queryFn: () => findTopUps(membershipId, null),
    enabled: asked !== null,
    refetchInterval: (query) => (statusOf(asked, query.state.data) === 'PENDING' ? askAgainAfter : false),
  })
  const status = statusOf(asked, topUps.data)
  const refusalCode = listedOf(asked, topUps.data)?.refusalCode
  useEffect(() => {
    if (status === 'SUCCEEDED') void queryClient.invalidateQueries({ queryKey: ['balance', membershipId] })
  }, [status, membershipId, queryClient])
  return (
    <>
      <h1>Wallet</h1>
      <div className="grid">
        <Card title="Balance">
          {balance.data === undefined ? null : <p className="amount">{formatWon(balance.data)}</p>}
          {balance.isPending ? <p className="muted">Loading...</p> : null}
          <ErrorNotice error={balance.error} />
        </Card>
        <Card title="Add money">
          <form
            className="stack"
            onSubmit={(event) => {
              charge.mutate(readForm(event).number('amount'))
              event.currentTarget.reset()
            }}
          >
            <label>
              Amount
              <input name="amount" type="number" min="1" step="1" required />
            </label>
            <button className="primary" disabled={charge.isPending || status === 'PENDING'}>
              Add money
            </button>
          </form>
          {asked && status === 'PENDING' ? (
            <p className="notice" role="status">
              Asking your bank for {formatWon(asked.amount)}.
            </p>
          ) : null}
          {asked && status === 'SUCCEEDED' ? (
            <p className="notice notice-success" role="status">
              Added {formatWon(asked.amount)} to your wallet.
            </p>
          ) : null}
          {asked && (status === 'FAILED' || status === 'ROLLBACK_UNCONFIRMED') ? (
            <p className="notice notice-error" role="alert">
              {status === 'FAILED'
                ? `Your bank did not send ${formatWon(asked.amount)}, so nothing was added. ${topUpRefusalAdviceOf(refusalCode)}`
                : `The top-up of ${formatWon(asked.amount)} failed and its return is still being checked.`}
            </p>
          ) : null}
          {asked && status === 'CHARGE_REFUSED_BUT_MOVED' ? (
            <p className="notice notice-error" role="alert">
              {`Your bank refused the top-up of ${formatWon(asked.amount)} but may have taken the money. We are checking it, and nothing was added yet.`}
            </p>
          ) : null}
          <ErrorNotice error={charge.error ?? topUps.error} />
        </Card>
      </div>
    </>
  )
}

type Listed = Awaited<ReturnType<typeof findTopUps>> | undefined

function listedOf(asked: Asked | null, topUps: Listed) {
  return topUps?.topUps.find((topUp) => topUp.requestId === asked?.requestId)
}

function statusOf(asked: Asked | null, topUps: Listed) {
  if (!asked) return null
  return listedOf(asked, topUps)?.status ?? 'PENDING'
}
