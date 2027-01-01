import { Card } from '@jaypay/ui/Card'
import { useEvidence } from '@jaypay/ui/evidence'
import { EvidenceFields } from '@jaypay/ui/EvidenceFields'
import { formatDateTime, formatWon } from '@jaypay/ui/format'
import { useState } from 'react'
import { reasonCodes, type ReasonCode } from '../api/payout'
import type { PayoutLimit } from '../api/payoutLimit'
import { attemptOf, useKeptChange, useLimitChange } from './command'
import { readMaximum, saidOf, waitsAboveOnePerson, waitsForALimit } from './limits'
import { ProgressNotice } from './ProgressNotice'
import { TwoPeople } from './TwoPeople'

function Preview({ limit, after }: { limit: PayoutLimit; after: number | null }) {
  const { wait } = limit
  return (
    <>
      <dl className="facts">
        <dt>Before</dt>
        <dd>{saidOf(limit.own, limit.default)}</dd>
        <dt>After</dt>
        <dd>{saidOf(after, limit.default)}</dd>
      </dl>
      {wait !== null && waitsForALimit(limit) && (after ?? limit.default) < wait.amount ? (
        <p className="hint">
          The payout that waits had {formatWon(wait.amount)} at {formatDateTime(wait.notedAt)}, above this limit, so it keeps
          waiting.
        </p>
      ) : null}
    </>
  )
}

export function ChangeLimit({ merchantId, limit: read, current }: { merchantId: string; limit: PayoutLimit; current: boolean }) {
  const found = useKeptChange(merchantId)
  const back = found.found === 'attempt' ? found.attempt.command : null
  const [amount, setAmount] = useState(back !== null && 'maximum' in back.to ? String(back.to.maximum) : '')
  const [chosen, setChosen] = useState<'own' | 'default'>(back !== null && 'toDefault' in back.to ? 'default' : 'own')
  const evidence = useEvidence<ReasonCode>('CUSTOMER_REQUEST', back ?? undefined)
  const { progress, start, again, signInAgain, edited } = useLimitChange(found, () => {
    setAmount('')
    setChosen('own')
    evidence.clear()
  })
  const attempt = attemptOf(progress)
  const limit = attempt?.seen ?? read
  const setsNone = limit.largestByOnePerson === 0
  const byTwoOnly = attempt === null && (waitsAboveOnePerson(limit) || (setsNone && limit.own === null))
  const goesBack = limit.own !== null && (setsNone || chosen === 'default')
  const entered = readMaximum(amount, limit)
  const after = goesBack ? null : 'maximum' in entered ? entered.maximum : undefined
  const sending = progress.step === 'sending'

  const changing =
    <Value,>(set: (value: Value) => void) =>
    (value: Value) => {
      edited()
      set(value)
    }

  return (
    <Card title="Change the limit">
      {waitsAboveOnePerson(read) && read.wait !== null ? (
        <TwoPeople
          why={`The payout that waits had ${formatWon(read.wait.amount)} at ${formatDateTime(read.wait.notedAt)}, above ${formatWon(read.largestByOnePerson)}, the most one person may set.`}
        />
      ) : setsNone ? (
        <TwoPeople why="One person may set no limit yet, because no amount above zero is approved for one person." />
      ) : null}
      {byTwoOnly ? null : (
        <div className="stack">
          <fieldset disabled={sending}>
            {limit.own === null ? null : (
              <>
                {setsNone ? null : (
                  <label className="check">
                    <input
                      type="radio"
                      name="new-limit"
                      checked={!goesBack}
                      onChange={() => {
                        changing(setChosen)('own')
                      }}
                    />
                    Another limit of its own
                  </label>
                )}
                <label className="check">
                  <input
                    type="radio"
                    name="new-limit"
                    checked={goesBack}
                    onChange={() => {
                      changing(setChosen)('default')
                    }}
                  />
                  Back to the default, {formatWon(limit.default)}
                </label>
              </>
            )}
            {goesBack ? null : (
              <>
                <label>
                  New largest batch in won
                  <input
                    inputMode="numeric"
                    autoComplete="off"
                    maxLength={20}
                    value={amount}
                    onChange={(event) => {
                      changing(setAmount)(event.target.value)
                    }}
                  />
                </label>
                {'refused' in entered && entered.refused !== null ? (
                  <p className="hint" role="status">
                    {entered.refused}
                  </p>
                ) : null}
              </>
            )}
            <EvidenceFields
              subject="this change"
              codes={reasonCodes}
              evidence={{
                ...evidence,
                setReasonCode: changing(evidence.setReasonCode),
                setReason: changing(evidence.setReason),
                setReference: changing(evidence.setReference),
              }}
            />
          </fieldset>
          {after === undefined ? null : <Preview limit={limit} after={after} />}
          {attempt === null && !current ? (
            <p className="hint">Read the limit again before you send a new change.</p>
          ) : null}
          {progress.step === 'sign-in' ? (
            <button type="button" onClick={signInAgain}>
              Sign in again
            </button>
          ) : progress.step === 'open' || progress.step === 'back' ? (
            <button type="button" onClick={again}>
              {progress.step === 'open' ? 'Send the same change again' : 'Send this change'}
            </button>
          ) : (
            <button
              type="button"
              disabled={sending || !current || after === undefined || !evidence.given}
              onClick={() => {
                if (after === undefined) return
                start(
                  {
                    ...evidence.taken(),
                    merchantId,
                    expectedMaximum: limit.own,
                    to: after === null ? { toDefault: true } : { maximum: after },
                  },
                  limit,
                )
              }}
            >
              Change the limit
            </button>
          )}
        </div>
      )}
      <ProgressNotice progress={progress} />
    </Card>
  )
}
