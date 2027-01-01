import { ServerError } from '@jaypay/api/client'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { changePayoutLimit, type ChangeByOnePerson, type LimitCommand, type PayoutLimit } from '../api/payoutLimit'

type Doubt = 'MAY_HAVE_CHANGED' | 'NOTHING_CHANGED_YET'

type Attempt = { command: LimitCommand; seen: PayoutLimit; doubt: Doubt | null }

export type Progress =
  | { step: 'none' }
  | ({ step: 'sending' } & Attempt)
  | ({ step: 'open'; error: Error } & Attempt & { doubt: Doubt })
  | { step: 'left'; command: LimitCommand }
  | { step: 'refused'; error: ServerError }
  | { step: 'kept'; change: ChangeByOnePerson }

const answersWithoutTheService = [404, 408]

function answerUnknown({ status, code }: ServerError) {
  if (code === 'PAYOUT_LIMIT_NOT_CONFIRMED') return true
  return code === null && (status >= 500 || answersWithoutTheService.includes(status))
}

function afterFailure(attempt: Attempt, error: Error): Progress {
  const open = (doubt: Doubt): Progress => ({ ...attempt, step: 'open', doubt, error })
  if (!(error instanceof ServerError) || answerUnknown(error)) return open('MAY_HAVE_CHANGED')
  if (attempt.doubt === 'MAY_HAVE_CHANGED' && error.status !== 409) return open('MAY_HAVE_CHANGED')
  if (error.status === 503 || error.status === 429) return open('NOTHING_CHANGED_YET')
  return { step: 'refused', error }
}

export function attemptOf(progress: Progress): Attempt | null {
  return progress.step === 'sending' || progress.step === 'open' ? progress : null
}

export function useLimitChange(onKept: () => void) {
  const queryClient = useQueryClient()
  const [progress, setProgress] = useState<Progress>({ step: 'none' })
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
      if (progress.step === 'open') send({ command: progress.command, seen: progress.seen, doubt: progress.doubt })
    },
    edited: () => {
      if (progress.step === 'sending' || progress.step === 'left') return
      setProgress(
        progress.step === 'open' && progress.doubt === 'MAY_HAVE_CHANGED'
          ? { step: 'left', command: progress.command }
          : { step: 'none' },
      )
    },
  }
}
