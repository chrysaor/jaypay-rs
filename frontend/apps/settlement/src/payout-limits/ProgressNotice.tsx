import { ServerError } from '@jaypay/api/client'
import { formatWon } from '@jaypay/ui/format'
import type { ChangeByOnePerson, LimitCommand } from '../api/payoutLimit'
import type { Progress } from './command'
import { saidOf } from './limits'

const refusals: Record<string, string> = {
  PAYOUT_LIMIT_ABOVE_ONE_PERSON: 'The limit is above the most one person may set. Two people set a higher limit.',
  PAYOUT_LIMIT_ABOVE_THE_TOTAL: 'The limit is above a total limit of the payouts. Two people raise the total first.',
  PAYOUT_LIMIT_NOT_CHANGED: 'The merchant already has this limit.',
  PAYOUT_LIMIT_CHANGED_MEANWHILE:
    'Another change came first. The page reads the limit again: look at it and decide anew. The next send is a new change.',
  COMMAND_KEY_REUSED: 'The key of this change belongs to another one. The next send is a new change.',
}

function wanted({ to }: LimitCommand) {
  return 'maximum' in to ? `to ${formatWon(to.maximum)}` : 'back to the default'
}

function whatFollows({ ownBefore, ownAfter, defaultThen }: ChangeByOnePerson) {
  return (ownAfter ?? defaultThen) > (ownBefore ?? defaultThen)
    ? 'Nothing is sent at once: a payout that waits for this limit leaves after the next payout runs of a payout day.'
    : 'A batch the ledger already let go is still sent. The next one follows this limit.'
}

export function ProgressNotice({ progress }: { progress: Progress }) {
  switch (progress.step) {
    case 'none':
    case 'sending':
      return null
    case 'kept':
      return (
        <p className="notice notice-success" role="status">
          The change is kept: from {saidOf(progress.change.ownBefore, progress.change.defaultThen)}, to{' '}
          {saidOf(progress.change.ownAfter, progress.change.defaultThen)}. {whatFollows(progress.change)}
        </p>
      )
    case 'refused':
      return (
        <p className="notice notice-error" role="alert">
          Nothing changed. {refusals[progress.error.code ?? ''] ?? progress.error.message}
        </p>
      )
    case 'left':
      return (
        <p className="notice notice-info" role="status">
          What you enter now is a new change. The change before may still have been made: look for the key{' '}
          {progress.command.commandKey} in the changes of this merchant.
        </p>
      )
    case 'open':
      return progress.doubt === 'NOTHING_CHANGED_YET' ? (
        <p className="notice notice-info" role="status">
          Nothing changed yet: the change {wanted(progress.command)} did not get its turn. What you entered is kept. Send the
          same change again.
        </p>
      ) : (
        <p className="notice notice-error" role="alert">
          No clear answer came, so the limit may have changed {wanted(progress.command)}. What you entered is kept. Send the
          same change again, it is made only once, or look for its key {progress.command.commandKey} in the changes of this
          merchant.
          {progress.error instanceof ServerError && progress.error.status === 404
            ? ' An older version can answer like this while a new one is rolled out.'
            : ''}
        </p>
      )
  }
}
