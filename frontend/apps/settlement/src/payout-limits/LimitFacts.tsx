import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { payoutWaits, wordsOf } from '@jaypay/ui/words'
import type { PayoutLimit, PayoutLimitWait } from '../api/payoutLimit'
import { waitsForALimit } from './limits'

function whatEndsIt(limit: PayoutLimit, wait: PayoutLimitWait) {
  if (!waitsForALimit(limit)) return wait.stuck ? 'A larger limit does not end this wait.' : 'Nothing is wrong.'
  return wait.amount <= limit.applied
    ? 'The limit now covers this amount. The payout leaves after the next payout runs of a payout day, unless later sales brought it above the limit again.'
    : 'A batch is never split, so nothing is sent until the limit covers the whole amount. Later sales add to it.'
}

function Wait({ limit, wait }: { limit: PayoutLimit; wait: PayoutLimitWait }) {
  return (
    <>
      <div>{wordsOf(payoutWaits, wait.reason)}</div>
      <div>
        {formatWon(wait.amount)} when the last run looked, {formatDateTime(wait.notedAt)}
      </div>
      <div className="muted">Waits since {formatDateTime(wait.since)}</div>
      <div className="muted">{whatEndsIt(limit, wait)}</div>
    </>
  )
}

export function LimitFacts({ limit }: { limit: PayoutLimit }) {
  return (
    <dl className="facts">
      <dt>Largest batch now</dt>
      <dd>{formatWon(limit.applied)}</dd>
      <dt>Whose limit</dt>
      <dd>{limit.own === null ? 'The default of every merchant' : 'Its own'}</dd>
      <dt>Default</dt>
      <dd>{formatWon(limit.default)}</dd>
      <dt>Most one person may set</dt>
      <dd>{formatWon(limit.largestByOnePerson)}</dd>
      <dt>Smaller of the two total limits</dt>
      <dd>{formatWon(limit.smallerTotal)}</dd>
      <dt>Waits for</dt>
      <dd>{limit.wait === null ? 'Nothing' : <Wait limit={limit} wait={limit.wait} />}</dd>
    </dl>
  )
}
