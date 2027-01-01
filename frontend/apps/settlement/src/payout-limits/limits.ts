import { formatWon } from '@jaypay/ui/format'
import { largestTransfer, type PayoutLimit } from '../api/payoutLimit'

const limitReasons = ['OVER_THE_MAXIMUM', 'LIMIT_NOT_APPROVED']

export function waitsForALimit({ wait }: PayoutLimit) {
  return wait !== null && limitReasons.includes(wait.reason)
}

export function waitsAboveOnePerson(limit: PayoutLimit) {
  return waitsForALimit(limit) && limit.wait !== null && limit.wait.amount > limit.largestByOnePerson
}

export function saidOf(own: number | null, ofDefault: number) {
  return own === null ? `${formatWon(ofDefault)}, the default` : `${formatWon(own)}, its own`
}

export type Entered = { maximum: number } | { refused: string | null }

export function readMaximum(text: string, limit: PayoutLimit): Entered {
  const digits = text.trim()
  if (digits === '') return { refused: null }
  if (!/^[1-9][0-9]*$/.test(digits)) return { refused: 'Write a whole number of won from 1, in digits only.' }
  const maximum = Number(digits)
  if (!Number.isSafeInteger(maximum) || maximum > largestTransfer) {
    return { refused: `One transfer carries at most ${formatWon(largestTransfer)}.` }
  }
  if (maximum === limit.own) return { refused: 'The merchant has this limit already.' }
  if (maximum > limit.largestByOnePerson) {
    return { refused: `This is above ${formatWon(limit.largestByOnePerson)}, the most one person may set. Two people set a higher limit.` }
  }
  if (maximum > limit.smallerTotal) {
    return { refused: `This is above ${formatWon(limit.smallerTotal)}, the smaller of the two total limits. Two people raise the total first.` }
  }
  return { maximum }
}
