import { ServerError } from '@jaypay/api/client'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useEffect, useState } from 'react'
import { useLocation } from 'react-router'
import { changePayoutLimit, type ChangeByOnePerson, type LimitCommand, type PayoutLimit } from '../api/payoutLimit'
import { beginSignIn } from '../keycloak'
import { useStaff } from '../session'
import { findKept, forgetKept, keepForTheSignIn, purgeKept, type Attempt, type Doubt, type Found } from './kept'

export type Progress =
  | { step: 'none' }
  | ({ step: 'sending' } & Attempt)
  | ({ step: 'open'; error: Error } & Attempt & { doubt: Doubt })
  | ({ step: 'sign-in' } & Attempt)
  | ({ step: 'back' } & Attempt)
  | { step: 'left'; command: LimitCommand }
  | { step: 'refused'; error: ServerError }
  | { step: 'kept'; change: ChangeByOnePerson }

const answersWithoutTheService = [404, 408]
const forTheSignIn = { max_age: '0' }

function answerUnknown({ status, code }: ServerError) {
  if (code === 'PAYOUT_LIMIT_NOT_CONFIRMED') return true
  return code === null && (status >= 500 || answersWithoutTheService.includes(status))
}

function afterFailure(attempt: Attempt, error: Error): Progress {
  const open = (doubt: Doubt): Progress => ({ ...attempt, step: 'open', doubt, error })
  if (!(error instanceof ServerError) || answerUnknown(error)) return open('MAY_HAVE_CHANGED')
  if (error.code === 'FRESH_SIGN_IN_REQUIRED') return { ...attempt, step: 'sign-in' }
  if (attempt.doubt === 'MAY_HAVE_CHANGED' && error.status !== 409) return open('MAY_HAVE_CHANGED')
  if (error.status === 503 || error.status === 429) return open('NOTHING_CHANGED_YET')
  return { step: 'refused', error }
}

function afterTheSignIn(found: Found): Progress {
  if (found.found === 'attempt') return { step: 'back', ...found.attempt }
  return found.found === 'lapsed' ? { step: 'left', command: found.command } : { step: 'none' }
}

export function attemptOf(progress: Progress): Attempt | null {
  return progress.step === 'sending' || progress.step === 'open' || progress.step === 'sign-in' || progress.step === 'back'
    ? progress
    : null
}

export function useKeptChange(merchantId: string) {
  const { username } = useStaff().staff
  const [found] = useState(() => findKept(username, merchantId))
  useEffect(() => {
    const left = purgeKept(username)
    if (left === null) return
    const timer = setTimeout(forgetKept, left)
    return () => {
      clearTimeout(timer)
    }
  }, [username])
  return found
}

export function useLimitChange(found: Found, onKept: () => void) {
  const queryClient = useQueryClient()
  const { username } = useStaff().staff
  const { pathname, search } = useLocation()
  const [progress, setProgress] = useState<Progress>(() => afterTheSignIn(found))
  const { mutate } = useMutation({
    networkMode: 'always',
    retry: false,
    mutationFn: ({ command }: Attempt) => changePayoutLimit(command),
    onSuccess: (change) => {
      setProgress({ step: 'kept', change })
      onKept()
    },
    onError: (error, attempt) => {
      setProgress(afterFailure(attempt, error))
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ['payout-limits'] })
    },
  })
  const send = (attempt: Attempt) => {
    setProgress({ step: 'sending', ...attempt })
    mutate(attempt)
  }
  return {
    progress,
    start: (command: Omit<LimitCommand, 'commandKey'>, seen: PayoutLimit) => {
      send({ command: { ...command, commandKey: crypto.randomUUID() }, seen, doubt: null })
    },
    again: () => {
      if (progress.step === 'back') forgetKept()
      if (progress.step === 'open' || progress.step === 'back') {
        send({ command: progress.command, seen: progress.seen, doubt: progress.doubt })
      }
    },
    signInAgain: () => {
      if (progress.step !== 'sign-in') return
      keepForTheSignIn(username, { command: progress.command, seen: progress.seen, doubt: progress.doubt })
      void beginSignIn(pathname + search, 'push', forTheSignIn)
    },
    edited: () => {
      if (progress.step === 'sending' || progress.step === 'left') return
      if (progress.step === 'back') forgetKept()
      const attempt = attemptOf(progress)
      setProgress(attempt?.doubt === 'MAY_HAVE_CHANGED' ? { step: 'left', command: attempt.command } : { step: 'none' })
    },
  }
}
